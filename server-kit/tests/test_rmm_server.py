"""The server kit with the real RMM server: install, update, a broken update, backup and restore.

Needs root, Docker, age, ports 80 and 443, and an image in KIT_TEST_IMAGE (default rmm-server:test).
Replaces only the download and its signature check; the release workflow checks those for real.
Run: sudo python3 -I server-kit/tests/test_rmm_server.py
"""

import contextlib
import importlib.machinery
import importlib.util
import io
import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

REPO = Path(__file__).resolve().parents[2]
IMAGE = os.environ.get("KIT_TEST_IMAGE", "rmm-server:test")
HOST = "rmm.kit-test.example.com"
ANSWERS = {
    "rmm_host": HOST,
    "RMM_ENTRA_TENANT_ID": "00000000-0000-0000-0000-000000000001",
    "RMM_ENTRA_AUDIENCE": "00000000-0000-0000-0000-000000000002",
    "RMM_WEBHOOK_HOST_ALLOWLIST": "psa.kit-test.example.com",
}
ROOT_KEY = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"  # RFC 8032 test key

loader = importlib.machinery.SourceFileLoader("mspctl", str(REPO / "server-kit/mspctl"))
spec = importlib.util.spec_from_loader("mspctl", loader)
mspctl = importlib.util.module_from_spec(spec)
loader.exec_module(mspctl)


def sh(*cmd, check=True):
    return subprocess.run(cmd, check=check, capture_output=True, text=True).stdout


class LocalReleases:
    """Hands out releases built from this checkout instead of downloading them."""

    seq = 0

    def __init__(self):
        self.break_it = None

    def latest(self, app, folder):
        return {"app": app, "seq": self.seq, "tag": f"rmm-{self.seq}",
                "files": {n: {"sha256": "", "size": 1} for n in ("images.tar.gz", "bundle.tar.gz")}}  # fmt: skip

    def file(self, app, release, name, folder):
        dest = folder / name
        if name == "images.tar.gz":
            sh("docker", "tag", IMAGE, f"rmm-server:{self.seq}")
            sh("docker", "save", "-o", str(dest), f"rmm-server:{self.seq}")
            return dest
        bundle = folder / "bundle"
        shutil.copytree(REPO / "deploy", bundle, ignore=shutil.ignore_patterns("dev", ".env*"))
        if self.break_it:
            self.break_it(bundle)
        sh("tar", "-C", str(bundle), "-czf", str(dest), ".")
        return dest


def cleanup():
    for project in ("rmm", "msp-edge"):
        ids = sh("docker", "ps", "-aq", "--filter", f"label=com.docker.compose.project={project}").split()
        if ids:
            sh("docker", "rm", "-f", *ids)
    volumes = [v for v in sh("docker", "volume", "ls", "-q").split() if v.startswith(("rmm_", "msp-edge_"))]
    if volumes:
        sh("docker", "volume", "rm", *volumes)
    for network in ("rmm_backend", "rmm_egress", "msp-edge-rmm"):
        subprocess.run(["docker", "network", "rm", network], capture_output=True)


class RmmServer(unittest.TestCase):
    def setUp(self):
        self.assertEqual(sh("docker", "ps", "-q", "--filter", "label=com.docker.compose.project=rmm"), "",
                         "an RMM stack is already running here")  # fmt: skip
        self.root = Path(tempfile.mkdtemp(prefix="kit-test-"))
        self.releases = LocalReleases()
        self.kit = mspctl.Kit(self.root, self.releases)
        self.key = self.root / "backup.key"
        sh("age-keygen", "-o", str(self.key))
        self.alerts = []
        self.kit.alert = self.alerts.append
        self.kit.need_space = lambda where, size: None
        public = sh("age-keygen", "-y", str(self.key)).strip()
        self.kit.save_config({"apps": {}, "backup_recipient": public, "internal_certificates": True})
        self.addCleanup(shutil.rmtree, self.root)
        self.addCleanup(cleanup)

    def sql(self, query):
        db = sh("docker", "ps", "-q", "--filter", "label=com.docker.compose.project=rmm",
                "--filter", "label=com.docker.compose.service=timescale").strip()  # fmt: skip
        return sh("docker", "exec", db, "psql", "-U", "rmm", "-d", "rmm", "-Atc", query).strip()

    def curl(self, *args):
        return sh("curl", "-sk", "--noproxy", "*", "--resolve", f"{HOST}:443:127.0.0.1", "--max-time", "5",
                  "-w", "\n%{http_code}", *args, f"https://{HOST}/healthz", check=False)  # fmt: skip

    def release(self, seq, break_it=None):
        self.releases.seq, self.releases.break_it = seq, break_it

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
        self.assertIn('"status":"ok"', self.curl())
        stamp = kit.state("rmm")["last_backup"]

        # A caller cannot choose the address that the limits count.
        self.curl("-H", "X-Forwarded-For: 198.51.100.7")
        logs = sh("docker", "compose", "-p", "rmm", "logs", "--no-color", "nginx")
        self.assertIn("/healthz", logs)
        self.assertNotIn("198.51.100.7", logs)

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
        self.assertIn('"status":"ok"', self.curl())
        self.assertTrue(any("was undone" in a for a in self.alerts), self.alerts)
        self.assertIsNone(kit.fetch("rmm"))  # not tried again

        # Power goes out in the middle of an update.
        self.release(4)
        seq = kit.fetch("rmm")
        with mock.patch.object(kit, "start_trial", side_effect=SystemExit), self.assertRaises(SystemExit):
            kit.apply("rmm", seq)
        self.assertIn("Down for a moment", self.curl())
        self.assertIn("\n503", self.curl())
        kit.recover()
        self.assertEqual(kit.state("rmm")["current"], 2)
        self.assertEqual(self.sql("select n from public.kit_test"), "1")

        # The first backup is from before the table. It opens only with the key.
        backup = kit.backups / f"rmm/rmm-{stamp}.dump.age"
        self.assertTrue(backup.read_bytes().startswith(b"age-encryption.org/v1"))
        with mock.patch("builtins.input", return_value="rmm"):
            kit.restore("rmm", stamp, self.key)
            self.assertEqual(self.sql("select to_regclass('public.kit_test') is null"), "t")
            self.assertIn('"status":"ok"', self.curl())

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


if __name__ == "__main__":
    unittest.main(verbosity=2)
