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
from pathlib import Path
from unittest import mock

KIT = Path(__file__).resolve().parents[1]
loader = importlib.machinery.SourceFileLoader("mspctl", str(KIT / "mspctl"))
mspctl = importlib.util.module_from_spec(importlib.util.spec_from_loader("mspctl", loader))
loader.exec_module(mspctl)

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
