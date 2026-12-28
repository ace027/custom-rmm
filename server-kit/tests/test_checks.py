"""The parts of the server kit that decide what to trust. Needs nothing but Python.

Run: python3 -I server-kit/tests/test_checks.py
"""

import hashlib
import importlib.machinery
import importlib.util
import json
import re
import tarfile
import tempfile
import unittest
import uuid
from pathlib import Path
from unittest import mock

KIT = Path(__file__).resolve().parents[1]
loader = importlib.machinery.SourceFileLoader("mspctl", str(KIT / "mspctl"))
mspctl = importlib.util.module_from_spec(importlib.util.spec_from_loader("mspctl", loader))
loader.exec_module(mspctl)

mloader = importlib.machinery.SourceFileLoader("microsoft_setup", str(KIT / "microsoft-setup.py"))
microsoft = importlib.util.module_from_spec(importlib.util.spec_from_loader("microsoft_setup", mloader))
mloader.exec_module(microsoft)

GOOD = {
    "app": "rmm",
    "seq": 20270101120000,
    "tag": "rmm-20270101120000",
    "files": {"bundle.tar.gz": {"sha256": hashlib.sha256(b"bundle").hexdigest(), "size": 6}},
}


class Checks(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.dir = Path(folder.name)

    def test_release_description(self):
        self.assertEqual(mspctl.parse_release("rmm", json.dumps(GOOD)), GOOD)
        size = {"sha256": "0" * 64, "size": 1}
        for change in (
            {"app": "psa"},
            {"seq": "9"},
            {"seq": True},
            {"seq": -1},
            {"tag": "../../other"},
            {"files": {"../x": size}},
            {"files": {"a/b": size}},
            {"files": {"x": {**size, "sha256": "short"}}},
            {"files": {"x": {**size, "size": 10**12}}},
        ):
            with self.subTest(change), self.assertRaises(mspctl.Problem):
                mspctl.parse_release("rmm", json.dumps({**GOOD, **change}))

    def test_a_changed_file_is_refused(self):
        def fake(content):
            return lambda url, dest, limit: Path(dest).write_bytes(content)

        source = mspctl.GitHubReleases()
        with mock.patch.object(mspctl, "download", fake(b"bundle")):
            source.file("rmm", GOOD, "bundle.tar.gz", self.dir)
        with mock.patch.object(mspctl, "download", fake(b"bundlE")), self.assertRaises(mspctl.Problem):
            source.file("rmm", GOOD, "bundle.tar.gz", self.dir)

    def test_an_unsigned_release_is_refused(self):
        source = mspctl.GitHubReleases()

        def fake(url, dest, limit):
            Path(dest).write_text(json.dumps(GOOD))

        done = mock.Mock(returncode=1, stderr="no match")
        with mock.patch.object(mspctl, "download", fake), mock.patch.object(mspctl, "run", return_value=done) as run:
            with self.assertRaises(mspctl.Problem):
                source.latest("rmm", self.dir)
        self.assertIn(
            "https://github.com/ace027/custom-rmm/.github/workflows/release.yml@refs/heads/main", run.call_args[0][0]
        )

    def test_older_and_undone_releases_are_not_offered(self):
        source = mock.Mock()
        kit = mspctl.Kit(self.dir, source)
        kit.save_state("rmm", current=5, failed=[7])
        for seq in (4, 5, 7):
            source.latest.return_value = {**GOOD, "seq": seq}
            self.assertIsNone(kit.fetch("rmm"))
        source.file.assert_not_called()

    def installed_kit(self, seq):
        kit = mspctl.Kit(self.dir, mock.Mock())
        (kit.code / str(seq)).mkdir(parents=True)
        (kit.code / "current").symlink_to(kit.code / str(seq))
        return kit

    def test_kit_update(self):
        kit = self.installed_kit(7)
        files = {"kit.tar.gz": {"sha256": "0" * 64, "size": 1}}
        for seq in (5, 7):
            kit.releases.latest.return_value = {**GOOD, "seq": seq, "files": files}
            self.assertFalse(kit.update_kit())
        kit.releases.file.assert_not_called()

        archive = self.dir / "kit.tar.gz"
        with tarfile.open(archive, "w:gz") as tar:
            tar.add(KIT / "mspctl", arcname="mspctl")
        kit.releases.latest.return_value = {**GOOD, "seq": 8, "files": files}
        kit.releases.file.return_value = archive
        self.assertTrue(kit.update_kit())
        self.assertEqual(kit.version, 8)
        self.assertFalse(kit.update_kit())

    def test_first_install_matches_the_kit(self):
        kit = self.installed_kit(7)
        kit.releases.latest.return_value = {**GOOD, "seq": 5}
        with self.assertRaises(mspctl.Problem):
            kit.fetch("rmm")
        kit.releases.file.assert_not_called()

    def test_downloads_stay_on_https(self):
        with self.assertRaises(mspctl.Problem):
            mspctl.download("http://example.com/x", self.dir / "x", 10)
        with self.assertRaises(mspctl.Problem):
            mspctl._HttpsOnly().redirect_request(None, None, 302, "", {}, "http://example.com/x")

    def test_an_archive_cannot_write_outside_its_folder(self):
        archive = self.dir / "a.tar"
        (self.dir / "x").write_text("x")
        with tarfile.open(archive, "w") as tar:
            tar.add(self.dir / "x", arcname="../escaped")
        with self.assertRaises(tarfile.TarError):
            mspctl.unpack(archive, self.dir / "out/1")
        self.assertFalse((self.dir / "out/1").exists())

    def test_settings_cannot_add_lines(self):
        kit = mspctl.Kit(self.dir, mock.Mock())
        kit.write_env("rmm", {"A": "x$y #z"})
        self.assertEqual(kit.read_env("rmm"), {"A": "x$y #z"})
        for bad in ("a\nB=1", "a'b"):
            with self.assertRaises(mspctl.Problem):
                kit.write_env("rmm", {"A": bad})

    def test_public_key_matches_rfc_8032(self):
        seed = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60"
        public = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
        self.assertEqual(mspctl.ed25519_public(seed)[0], public)

    def tunnel_on(self, records, answers):
        """Runs tunnel_on against a pretend Cloudflare. Returns the kit and the calls that change something."""
        kit = mspctl.Kit(self.dir, mock.Mock())
        kit.save_config({"apps": {"rmm": {"host": "rmm.it.example.com", "port": 8080}}, "access": "ports"})
        kit.edge = mock.Mock()
        changes = []

        def call(self, method, path, body=None):
            if method != "GET":
                changes.append((method, path, body))
                return {"id": "T1"}
            if path.startswith("/zones?"):
                return [{"id": "Z1", "account": {"id": "A1"}}] if path.endswith("=example.com") else []
            return records if "dns_records" in path else "secret-tunnel-token"

        with (
            mock.patch.object(mspctl.Cloudflare, "call", call),
            mock.patch.object(mspctl, "write_private", lambda path, text, **kw: Path(path).write_text(text)),
            mock.patch.object(mspctl, "firewall") as firewall,
        ):
            try:
                kit.tunnel_on(mspctl.Prompts({"cloudflare_token": "cf-secret", **answers}))
                firewall.assert_called_once_with(open_web=False)
            except mspctl.Problem as err:
                changes.append(err)
        return kit, changes

    def test_tunnel(self):
        kit, changes = self.tunnel_on([], {})
        self.assertEqual([c[:2] for c in changes], [
            ("POST", "/accounts/A1/cfd_tunnel"),
            ("PUT", "/accounts/A1/cfd_tunnel/T1/configurations"),
            ("POST", "/zones/Z1/dns_records"),
        ])  # fmt: skip
        self.assertEqual(changes[1][2]["config"]["ingress"][-1], {"service": "http_status:404"})
        self.assertEqual(changes[2][2]["content"], "T1.cfargotunnel.com")
        self.assertEqual(kit.config["tunnel"]["hosts"], ["rmm.it.example.com"])
        self.assertNotIn("cf-secret", "".join(p.read_text() for p in self.dir.rglob("*") if p.is_file()))
        self.assertIn("http://rmm.it.example.com {", kit.caddyfile())

    def test_tunnel_does_not_take_an_address_that_is_in_use(self):
        used = [{"id": "R1", "type": "A", "content": "192.0.2.1"}]
        kit, changes = self.tunnel_on(used, {})
        self.assertEqual(len(changes), 1)
        self.assertIsInstance(changes[0], mspctl.Problem)
        self.assertNotIn("tunnel", kit.config)
        _, changes = self.tunnel_on(used, {"replace_dns": True})
        self.assertEqual(changes[-1][:2], ("PUT", "/zones/Z1/dns_records/R1"))

    def test_no_port_opens_while_waiting_for_the_tunnel(self):
        kit = mspctl.Kit(self.dir, mock.Mock())
        kit.save_config({"apps": {"rmm": {"host": "rmm.example.com", "port": 8080}}, "access": "tunnel"})
        with mock.patch.object(mspctl, "run") as run:
            kit.edge()
        run.assert_not_called()

    def microsoft_setup(self, apps, new_secrets=False):
        """Runs the script against a pretend Microsoft Graph that keeps its apps in `apps`."""
        principals, roles = {}, []

        def graph(method, path, body=None):
            kind, _, rest = path[1:].partition("/")
            if path == "/me":
                return {"id": "me", "userPrincipalName": "admin@example.com"}
            if path.startswith("/applications?"):
                return {"value": [a for a in apps.values() if f"'{a['displayName']}'" in path]}
            if path.startswith("/servicePrincipals?"):
                return {"value": [p for p in principals.values() if f"'{p['appId']}'" in path]}
            if path.endswith("addPassword"):
                apps[rest.split("/")[0]]["passwordCredentials"] = [1]
                return {"secretText": f"secret-{len(roles)}"}
            if "appRoleAssignedTo" in path:
                if method == "POST":
                    roles.append((body["principalId"], body["appRoleId"]))
                return {"value": []}
            store = apps if kind == "applications" else principals
            if method == "PATCH":
                store[rest].update(body)
                return {}
            new = {"id": f"{kind}-{len(store)}", **body}
            new.setdefault("appId", str(uuid.UUID(int=len(store) + 1)))
            store[new["id"]] = new
            return new

        account = mock.Mock(stdout=json.dumps({"tenantId": str(uuid.UUID(int=99))}))
        with mock.patch.object(microsoft, "graph", graph), mock.patch.object(microsoft.subprocess, "run") as run:
            run.return_value = account
            return *microsoft.setup("psa.example.com", "rmm.example.com", new_secrets), roles

    def test_a_message_goes_out_once_and_again_after_a_failure(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        kit = mspctl.Kit(Path(folder.name))
        (kit.lib / "rmm").mkdir(parents=True)
        kit.etc.mkdir(parents=True, exist_ok=True)
        kit.save_config({"apps": {"rmm": {"host": "rmm.example.com"}}})
        kit.save_state("rmm", current=1)
        kit.spec = lambda app, seq: {"database": {"watch": "select"}}
        kit.sql = lambda app, seq, sql: said
        with mock.patch.object(kit, "alert", return_value=False) as alert:
            said = "paused\n"
            kit.watch()
            self.assertEqual(kit.watched("rmm"), [])  # not delivered, so it is tried again
            alert.return_value = True
            kit.watch()
            kit.watch()
            alert.assert_called_with("rmm: paused")
            self.assertEqual(alert.call_count, 2)
            said = ""
            kit.watch()
            said = "paused\n"
            kit.watch()
            self.assertEqual(alert.call_count, 3)
            kit.save_state("rmm", in_progress=2)  # an update runs: leave the app alone
            kit.sql = mock.Mock(side_effect=AssertionError)
            kit.watch()

    def test_old_microsoft_secrets(self):
        secrets = [{"keyId": str(year), "startDateTime": f"{year}-01-01T00:00:00Z"} for year in (2027, 2025, 2026)]
        removed = []

        def graph(method, path, body=None):
            if method == "POST":
                removed.append((path, body["keyId"]))
            return {"value": [{"id": "x", "tags": tags, "passwordCredentials": secrets}]}

        with mock.patch.object(microsoft, "graph", graph):
            tags = [microsoft.TAG]
            microsoft.remove_old_secrets()
            self.assertEqual(removed, [("/applications/x/removePassword", year) for year in ("2025", "2026")] * 2)
            tags = []  # an app made by hand
            with self.assertRaises(microsoft.Problem):
                microsoft.remove_old_secrets()
        self.assertEqual(len(removed), 4)

    def test_microsoft_apps(self):
        apps = {}
        rmm, psa, connection, roles = self.microsoft_setup(apps)
        self.assertEqual(len(apps), 3)
        self.assertTrue(psa["ENTRA_CLIENT_SECRET"].startswith("secret"))
        ids = {microsoft.ID["RMM.Admin"], microsoft.ID["RMM.Integration"]}
        self.assertEqual({role for _, role in roles}, ids)
        self.assertIn(psa["ENTRA_CLIENT_ID"], rmm["RMM_INTEGRATION_APP_IDS"])
        self.assertEqual(connection["App ID URI"], f"api://{rmm['RMM_ENTRA_AUDIENCE']}")

        # The server accepts the line, and only its own.
        kit = mspctl.Kit(self.dir, mock.Mock())
        kit.spec = lambda app, seq: json.loads((KIT.parent / "deploy/app.json").read_text())
        kit.paste("rmm", 1, microsoft.line(rmm))
        self.assertEqual(kit.read_env("rmm"), rmm)
        for bad in (microsoft.line(psa), "nonsense", microsoft.line({"RMM_ENTRA_AUDIENCE": "x"})):
            with self.assertRaises(mspctl.Problem):
                kit.paste("rmm", 1, bad)

        # Again: the same apps, and the secrets in use stay unless new ones are asked for.
        again, psa, _, _ = self.microsoft_setup(apps)
        self.assertEqual((again, len(apps)), (rmm, 3))
        self.assertNotIn("ENTRA_CLIENT_SECRET", psa)
        self.assertIn("ENTRA_CLIENT_SECRET", self.microsoft_setup(apps, new_secrets=True)[1])

    def test_microsoft_apps_made_by_hand_are_left_alone(self):
        by_hand = {"x": {"id": "x", "appId": "x", "displayName": "RMM API (production)"}}
        before = json.dumps(by_hand)
        with self.assertRaises(microsoft.Problem):
            self.microsoft_setup(by_hand)
        self.assertEqual(json.dumps(by_hand), before)

    def test_the_installer_checks_the_same_way(self):
        text = (KIT / "install.sh").read_text()
        self.assertIn(mspctl.COSIGN, text)
        self.assertIn(mspctl.ISSUER, text)

    def test_app_settings(self):
        app = json.loads((KIT.parent / "deploy/app.json").read_text())
        compose = (KIT.parent / "deploy" / app["compose"]).read_text()
        named = set()
        for s in app["settings"]:
            named |= set(s.get("outputs", {}).values()) or {s["name"]}
        needed = set(re.findall(r"\$\{(\w+):\?", compose)) - {"MSP_RELEASE"}
        self.assertEqual(needed - named, set(), "compose needs settings that app.json does not make or ask for")
        self.assertNotRegex(re.sub(r"rmm-server:\S+", "", compose), r"image: (?!\S+@sha256:)\S")


if __name__ == "__main__":
    unittest.main()
