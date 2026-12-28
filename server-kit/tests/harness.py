"""What the kit's tests of a whole server share, here and in the PSA's repository.

Only the download and its signature check are replaced; the release workflows check those for real.
"""

import importlib.machinery
import importlib.util
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

loader = importlib.machinery.SourceFileLoader("mspctl", str(Path(__file__).resolve().parents[1] / "mspctl"))
mspctl = importlib.util.module_from_spec(importlib.util.spec_from_loader("mspctl", loader))
loader.exec_module(mspctl)


def sh(*cmd, check=True):
    return subprocess.run(cmd, check=check, capture_output=True, text=True).stdout


class LocalReleases:
    """Hands out releases built from a checkout instead of downloading them."""

    def __init__(self, deploy, images):
        self.deploy, self.images = deploy, images  # images: name in the release -> image to use
        self.seq, self.break_it = 0, None

    def latest(self, app, folder):
        files = {n: {"sha256": "", "size": 1} for n in ("images.tar.gz", "bundle.tar.gz")}
        return {"app": app, "seq": self.seq, "tag": f"{app}-{self.seq}", "files": files}

    def file(self, app, release, name, folder):
        dest = folder / name
        if name == "images.tar.gz":
            for image, source in self.images.items():
                sh("docker", "tag", source, f"{image}:{self.seq}")
            sh("docker", "save", "-o", str(dest), *[f"{image}:{self.seq}" for image in self.images])
            return dest
        bundle = folder / "bundle"
        shutil.copytree(self.deploy, bundle, ignore=shutil.ignore_patterns("dev", ".env*"))
        if self.break_it:
            self.break_it(bundle)
        sh("tar", "-C", str(bundle), "-czf", str(dest), ".")
        return dest


def cleanup(app):
    for project in (app, "msp-edge"):
        ids = sh("docker", "ps", "-aq", "--filter", f"label=com.docker.compose.project={project}").split()
        if ids:
            sh("docker", "rm", "-f", *ids)
        for kind in ("volume", "network"):
            names = sh("docker", kind, "ls", "-q", "--filter", f"label=com.docker.compose.project={project}").split()
            if names:
                sh("docker", kind, "rm", *names)
    sh("docker", "network", "rm", f"msp-edge-{app}", check=False)


class ServerTest(unittest.TestCase):
    app = host = deploy = images = database = None

    def setUp(self):
        running = sh("docker", "ps", "-aq", "--filter", f"label=com.docker.compose.project={self.app}")
        self.assertEqual(running, "", f"a stack named {self.app} is already here")
        self.root = Path(tempfile.mkdtemp(prefix="kit-test-"))
        self.releases = LocalReleases(self.deploy, self.images)
        self.kit = mspctl.Kit(self.root, self.releases)
        self.key = self.root / "backup.key"
        sh("age-keygen", "-o", str(self.key))
        self.alerts = []
        self.kit.alert = lambda text: self.alerts.append(text) or True
        self.kit.need_space = lambda where, size: None
        public = sh("age-keygen", "-y", str(self.key)).strip()
        # One address only: GitHub's machines sometimes have a proxy of their own on 127.0.0.2:443.
        self.kit.save_config({"apps": {}, "backup_recipient": public, "internal_certificates": True,
                              "listen": "127.0.0.1"})  # fmt: skip
        self.addCleanup(shutil.rmtree, self.root)
        self.addCleanup(cleanup, self.app)

    def sql(self, query):
        service, user, name = self.database
        db = sh("docker", "ps", "-q", "--filter", f"label=com.docker.compose.project={self.app}",
                "--filter", f"label=com.docker.compose.service={service}").strip()  # fmt: skip
        return sh("docker", "exec", db, "psql", "-U", user, "-d", name, "-Atc", query).strip()

    def curl(self, path, *args):
        return sh("curl", "-sk", "--noproxy", "*", "--resolve", f"{self.host}:443:127.0.0.1", "--max-time", "5",
                  "-w", "\n%{http_code}", *args, f"https://{self.host}{path}", check=False)  # fmt: skip

    def release(self, seq, break_it=None):
        self.releases.seq, self.releases.break_it = seq, break_it
