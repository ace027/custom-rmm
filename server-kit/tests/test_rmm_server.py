"""The server kit with the real RMM server: install, update, a broken update, backup and restore.

Needs root, Docker, age, ports 80 and 443, and an image in KIT_TEST_IMAGE (default rmm-server:test).
Run: sudo python3 -I server-kit/tests/test_rmm_server.py
"""

import contextlib
import io
import json
import os
import sys
import unittest
from pathlib import Path
from unittest import mock

REPO = Path(__file__).resolve().parents[2]
HOST = "rmm.kit-test.example.com"
ANSWERS = {
    "rmm_host": HOST,
    "RMM_ENTRA_TENANT_ID": "00000000-0000-0000-0000-000000000001",
    "RMM_ENTRA_AUDIENCE": "00000000-0000-0000-0000-000000000002",
    "RMM_WEBHOOK_HOST_ALLOWLIST": "psa.kit-test.example.com",
}
ROOT_KEY = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"  # RFC 8032 test key

sys.path.insert(0, str(Path(__file__).resolve().parent))
from harness import ServerTest, mspctl, sh  # noqa: E402


class RmmServer(ServerTest):
    app, host = "rmm", HOST
    deploy = REPO / "deploy"
    images = {"rmm-server": os.environ.get("KIT_TEST_IMAGE", "rmm-server:test")}
    database = ("timescale", "rmm", "rmm")

    def test_life_of_a_server(self):
        kit = self.kit
        out = io.StringIO()

        # The first setup stops before starting anything: the offline key is not there yet.
        self.release(1)
        with contextlib.redirect_stdout(out):
            mspctl.setup_app(kit, "rmm", mspctl.Prompts(dict(ANSWERS)))
        self.assertIsNone(kit.state("rmm")["current"])
        self.assertRegex(out.getvalue(), r"key_id +[0-9a-f]{64}")
        self.assertIn("Public key of the offline root key", out.getvalue())
        settings = kit.read_env("rmm")
        seed = (kit.etc / "rmm/command.seed").read_text().strip()
        for secret in (seed, settings["RMM_PG_PASSWORD"], settings["RMM_AUTHD_ISSUER_SEED"]):
            self.assertNotIn(secret, out.getvalue())
        self.assertEqual((kit.etc / "rmm.env").stat().st_mode & 0o777, 0o600)

        # The second one finishes, and keeps every secret.
        mspctl.setup_app(kit, "rmm", mspctl.Prompts({**ANSWERS, "RMM_ROOT_PUBKEYS": ROOT_KEY}))
        self.assertEqual(kit.state("rmm")["current"], 1)
        self.assertEqual({**kit.read_env("rmm"), "RMM_ROOT_PUBKEYS": ""}, settings)
        # Caddy makes its first certificate just after it starts.
        first = self.curl("/healthz", "--retry", "10", "--retry-delay", "1", "--retry-all-errors")
        self.assertIn('"status":"ok"', first)
        stamp = kit.state("rmm")["last_backup"]

        # A caller cannot choose the address that the limits count.
        self.curl("/healthz", "-H", "X-Forwarded-For: 198.51.100.7")
        logs = sh("docker", "compose", "-p", "rmm", "logs", "--no-color", "nginx")
        self.assertIn("/healthz", logs)
        self.assertNotIn("198.51.100.7", logs)

        # A rollout that paused itself is reported once, and again only after it went on.
        kit.watch()
        self.assertEqual(self.alerts, [])
        self.sql("insert into msp.trust_artifact (kind, seq, content_id, envelope, uploaded_by) "
                 "values ('release', 1, '\\x00', '\\x00', 'test')")  # fmt: skip
        self.sql("insert into msp.agent_rollout (release_seq, paused_reason) values (1, '1 of 1 PCs did not update')")
        kit.watch()
        kit.watch()
        self.assertEqual(len(self.alerts), 1, self.alerts)
        self.assertIn("agent release 1 paused itself: 1 of 1 PCs did not update", self.alerts[0])
        self.sql("update msp.agent_rollout set paused_reason = null")
        kit.watch()
        self.assertEqual(kit.watched("rmm"), [])

        # An update keeps the data and the previous release.
        self.sql("create table public.kit_test as select 1 as n")
        self.release(2)
        kit.update(["rmm"])
        self.assertEqual((kit.state("rmm")["current"], kit.state("rmm")["previous"]), (2, 1))
        self.assertEqual(self.sql("select n from public.kit_test"), "1")

        # A release that damages the database and then does not start is undone, with its data.
        def broken(bundle):
            path = bundle / "app.json"
            app = json.loads(path.read_text())
            app["database"]["after_start"].append("DROP TABLE public.kit_test")
            path.write_text(json.dumps(app))
            compose = bundle / "compose.prod.yaml"
            text = compose.read_text().replace("RMM_API_LISTEN: 0.0.0.0", "RMM_API_LISTEN: broken")
            compose.write_text(text.replace("retries: 20", "retries: 5"))  # fail sooner

        self.release(3, broken)
        with self.assertRaises(mspctl.Problem):
            kit.update(["rmm"])
        state = kit.state("rmm")
        self.assertEqual((state["current"], state["failed"], state["in_progress"]), (2, [3], None))
        self.assertEqual(self.sql("select n from public.kit_test"), "1")
        self.assertIn('"status":"ok"', self.curl("/healthz"))
        self.assertTrue(any("was undone" in a for a in self.alerts), self.alerts)
        self.assertIsNone(kit.fetch("rmm"))  # not tried again

        # Power goes out in the middle of an update.
        self.release(4)
        seq = kit.fetch("rmm")
        with mock.patch.object(kit, "start_trial", side_effect=SystemExit), self.assertRaises(SystemExit):
            kit.apply("rmm", seq)
        self.assertIn("Down for a moment", self.curl("/healthz"))
        self.assertIn("\n503", self.curl("/healthz"))
        kit.recover()
        self.assertEqual(kit.state("rmm")["current"], 2)
        self.assertEqual(self.sql("select n from public.kit_test"), "1")

        # The first backup is from before the table. It opens only with the key.
        backup = kit.backups / f"rmm/rmm-{stamp}.dump.age"
        self.assertTrue(backup.read_bytes().startswith(b"age-encryption.org/v1"))
        with mock.patch("builtins.input", return_value="rmm"):
            kit.restore("rmm", stamp, self.key)
            self.assertEqual(self.sql("select to_regclass('public.kit_test') is null"), "t")
            self.assertIn('"status":"ok"', self.curl("/healthz"))

            # A restore that fails puts the data from before it back.
            self.sql("create table public.kit_test as select 2 as n")
            with mock.patch.object(kit, "start_trial", side_effect=mspctl.Problem("test")):
                with self.assertRaises(mspctl.Problem):
                    kit.restore("rmm", stamp, self.key)
            self.assertEqual(self.sql("select n from public.kit_test"), "2")

            # An administrator goes back one release.
            self.release(5)
            kit.update(["rmm"])
            self.sql("update public.kit_test set n = 3")
            kit.undo_last("rmm")
        self.assertEqual(kit.state("rmm")["current"], 2)
        self.assertEqual(self.sql("select n from public.kit_test"), "2")
        self.assertIsNone(kit.fetch("rmm"))

        # The recovery file holds the settings, and only the key opens it.
        recovery = kit.recovery_file()
        self.assertEqual(recovery, kit.recovery_file())
        plain = self.root / "recovery.tar"
        sh("age", "-d", "-i", str(self.key), "-o", str(plain), str(recovery))
        self.assertIn("msp/rmm/command.seed", sh("tar", "-tf", str(plain)))

        # Through a tunnel there is no open port, and the limits count the address from Cloudflare.
        on = {"access": "tunnel", "tunnel": {"hosts": [HOST]}}
        kit.tunnel_token.write_text("not-a-token")
        with self.assertRaises(mspctl.Problem):  # the tunnel itself cannot connect here
            kit.save_config({**kit.config, **on})
            kit.edge()
        self.assertEqual(self.curl("/healthz").strip(), "000")
        answer = sh("docker", "run", "--rm", "--network", "msp-edge_default", mspctl.CADDY, "wget", "-qO-",
                    "--header", f"Host: {HOST}", "--header", "Cf-Connecting-Ip: 203.0.113.77",
                    "--header", "X-Forwarded-For: 198.51.100.7", "http://caddy/healthz")  # fmt: skip
        self.assertIn('"status":"ok"', answer)
        logs = sh("docker", "compose", "-p", "rmm", "logs", "--no-color", "nginx")
        self.assertIn("203.0.113.77", logs)
        self.assertNotIn("198.51.100.7", logs)


if __name__ == "__main__":
    unittest.main(verbosity=2)
