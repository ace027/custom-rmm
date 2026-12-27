"""Update, undo and restore, stopped at every single step. Docker is simulated, so this needs only Python.

The simulated app notices when a release starts on data of another release, which a real one
may only notice much later. Run: python3 -I server-kit/tests/test_undo.py
"""

import contextlib
import importlib.machinery
import importlib.util
import io
import json
import shutil
import tempfile
import unittest
from pathlib import Path
from unittest import mock

KIT = Path(__file__).resolve().parents[1]
loader = importlib.machinery.SourceFileLoader("mspctl", str(KIT / "mspctl"))
mspctl = importlib.util.module_from_spec(importlib.util.spec_from_loader("mspctl", loader))
loader.exec_module(mspctl)

APP = "rmm"
STAMP = "20270101T000000Z"
SPEC = {
    "needs_kit": 1, "compose": "compose.yaml", "port": 80, "images": ["app"], "settings": [],
    "snapshot_volumes": ["db"], "backup_volumes": [], "trial_services": ["api"],
    "database": {"service": "db", "user": "app", "name": "app"},
}  # fmt: skip


class PowerCut(BaseException):
    """Nothing may catch this, as nothing runs after a real one."""


class Server:
    """Docker, the disk and the app, as far as the kit can see them."""

    def __init__(self, root):
        self.root = root
        self.running = {}  # service -> release
        self.edge = False
        self.bad = {}  # release -> what its test run raises
        self.steps, self.cut_at = 0, None
        self.write = mspctl.write_private
        self.volume = root / "volume"
        self.volume.mkdir()
        self.save(release=0, text="empty")

    def save(self, **changes):
        (self.volume / "data").write_text(json.dumps({**self.data, **changes}))

    @property
    def data(self):
        path = self.volume / "data"
        return json.loads(path.read_text()) if path.exists() else {}

    @contextlib.contextmanager
    def step(self):
        """The power can go out just before and just after everything the kit does."""
        for after in (False, True):
            if self.steps == self.cut_at:
                raise PowerCut
            self.steps += 1
            if not after:
                yield

    def write_private(self, *args, **kwargs):
        with self.step():
            self.write(*args, **kwargs)

    def run(self, cmd, *, env=None, capture=False, stdin=None, check=True):
        with self.step():
            out = self.do([str(c) for c in cmd], int((env or {}).get("MSP_RELEASE", 0)))
        return mock.Mock(returncode=0, stdout=out or "", stderr="")

    def do(self, cmd, release):
        if cmd[:3] == ["docker", "volume", "inspect"]:
            return str(self.volume)
        if cmd[0] == "du":
            return "1 x"
        if cmd[0] == "cp":
            source, dest = cmd[-2:]
            shutil.copytree(source.removesuffix("/."), dest, dirs_exist_ok=True)
        elif "msp-edge" in " ".join(cmd) or str(self.root / "var/lib/msp/edge/compose.json") in cmd:
            self.edge = "up" in cmd or self.edge
        elif "--services" in cmd:
            return "db api web"
        elif "down" in cmd:
            self.running = {}
        elif "up" in cmd:
            services = [a for a in cmd[cmd.index("up") :] if a in ("db", "api", "web")]
            if "api" in services:
                # A release upgrades older data and cannot read newer data.
                if self.data["release"] > release:
                    raise AssertionError(f"release {release} started on data of {self.data['release']}")
                self.save(release=release)
                if release in self.bad and "web" not in services:
                    raise self.bad[release]
            self.running.update(dict.fromkeys(services, release))


class Undo(unittest.TestCase):
    def start(self, seq=1):
        """A server on which release 1 runs, with some work in it."""
        root = Path(tempfile.mkdtemp(prefix="kit-undo-"))
        self.addCleanup(shutil.rmtree, root, ignore_errors=True)
        self.server = Server(root)
        self.alerts = []
        self.enterContext(mock.patch.object(mspctl, "run", self.server.run))
        self.enterContext(mock.patch.object(mspctl, "write_private", self.server.write_private))
        self.enterContext(mock.patch.object(mspctl, "confirm"))
        self.enterContext(contextlib.redirect_stdout(io.StringIO()))
        self.kit = self.boot()
        self.kit.save_config({"apps": {APP: {"host": "rmm.example.com", "port": 80}}})
        self.install(1)
        self.server.save(text="work")
        backup = self.kit.backups / APP / f"{APP}-{STAMP}.dump.age"
        backup.parent.mkdir()
        backup.write_text("")

    def boot(self):
        kit = mspctl.Kit(self.server.root, mock.Mock())
        kit.alert = self.alerts.append
        kit.need_space = lambda where, size: None
        kit.decrypt = lambda key, source, cmd, env=None: self.server.save(release=1, text="from the backup")
        return kit

    def fetch(self, seq):
        folder = self.kit.folder(APP, seq)
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "app.json").write_text(json.dumps(SPEC))
        self.kit.fetch = lambda app: seq

    def install(self, seq):
        self.fetch(seq)
        self.kit.update([APP])

    def assert_open(self, release, text):
        state = self.kit.state(APP)
        self.assertEqual((state["current"], state["in_progress"], state["opening"]), (release, None, False))
        self.assertEqual(self.server.running, dict.fromkeys(("db", "api", "web"), release))
        self.assertTrue(self.server.edge)
        self.assertEqual(self.server.data, {"release": release, "text": text})

    # ---- undo only with the data of that release

    def test_undo(self):
        self.start()
        self.install(2)
        self.server.save(text="later work")
        self.kit.undo_last(APP)
        self.assert_open(1, "work")
        with self.assertRaises(mspctl.Problem):
            self.kit.undo_last(APP)

    def test_no_undo_after_a_failed_update(self):
        self.start()
        self.install(2)
        self.server.bad[3] = mspctl.Problem("broken")
        with self.assertRaises(mspctl.Problem):
            self.install(3)
        with self.assertRaises(mspctl.Problem):
            self.kit.undo_last(APP)
        self.assert_open(2, "work")

    def test_no_undo_after_a_restore(self):
        self.start()
        self.install(2)
        self.kit.restore(APP, STAMP, "key")
        with self.assertRaises(mspctl.Problem):
            self.kit.undo_last(APP)
        self.assert_open(2, "from the backup")

    # ---- every error is undone and reported

    def test_any_error_in_the_test_run_is_undone(self):
        for error in (OSError(28, "No space left on device"), KeyError("x"), mspctl.Problem("broken")):
            with self.subTest(error):
                self.start()
                self.server.bad[2] = error
                with self.assertRaises(mspctl.Problem):
                    self.install(2)
                self.assert_open(1, "work")
                self.assertTrue(any("was undone" in a for a in self.alerts), self.alerts)

    def test_any_error_in_a_restore_is_undone(self):
        self.start()
        self.kit.decrypt = mock.Mock(side_effect=OSError(28, "No space left on device"))
        with self.assertRaises(mspctl.Problem):
            self.kit.restore(APP, STAMP, "key")
        self.assert_open(1, "work")

    def test_any_error_is_reported(self):
        self.start()
        self.kit.fetch = mock.Mock(side_effect=OSError("disk"))
        with self.assertRaises(mspctl.Problem):
            self.kit.update([APP])
        self.kit.backup = mock.Mock(side_effect=OSError("disk"))
        self.kit.recovery_file = mock.Mock(side_effect=OSError("disk"))
        with self.assertRaises(mspctl.Problem):
            self.kit.backup_all()
        self.kit.save_state(APP, opening=True)
        self.kit.start_all = mock.Mock(side_effect=OSError("disk"))
        self.assertEqual(self.kit.recover(), [APP])
        self.assertEqual(len(self.alerts), 3, self.alerts)

    def test_a_release_that_opens_only_in_part_does_not_block_the_next(self):
        self.start()
        with mock.patch.object(self.kit, "edge", side_effect=mspctl.Problem("no")):
            with self.assertRaises(mspctl.Problem):
                self.install(2)
            self.assertEqual(self.kit.recover(), [APP])
        self.install(3)
        self.assert_open(3, "work")

    # ---- the power goes out

    def cut_everywhere(self, action, outcomes):
        """Stop `action` at each step in turn, start again, and expect one of the outcomes, open."""
        seen, cut = set(), 0
        while True:
            self.start()
            self.prepare()
            self.server.steps, self.server.cut_at = 0, cut
            finished = False
            try:
                with contextlib.suppress(mspctl.Problem):
                    action()
                finished = True
            except PowerCut:
                pass
            with self.subTest(cut=cut):
                self.recover_with_a_second_cut(cut)
                got = (self.kit.state(APP)["current"], self.server.data["text"])
                self.assertIn(got, outcomes)
                self.assert_open(*got)
                seen.add(got)
            if finished:
                break
            cut += 1
        self.assertGreater(cut, 20)
        self.assertEqual(seen, outcomes)

    def recover_with_a_second_cut(self, cut):
        """The power goes out once more while the server puts itself right, each time somewhere else."""
        self.kit = self.boot()
        self.server.steps, self.server.cut_at = 0, cut * 7 % 40
        with contextlib.suppress(PowerCut):
            self.assertEqual(self.kit.recover(), [])
        self.server.cut_at = None
        self.kit = self.boot()
        self.assertEqual(self.kit.recover(), [])

    def prepare(self):
        self.fetch(2)

    def test_power_cut_in_an_update(self):
        self.cut_everywhere(lambda: self.kit.update([APP]), {(1, "work"), (2, "work")})

    def test_power_cut_in_a_failing_update(self):
        def prepare():
            self.fetch(2)
            self.server.bad[2] = mspctl.Problem("broken")

        self.prepare = prepare
        self.cut_everywhere(lambda: self.kit.update([APP]), {(1, "work")})

    def test_power_cut_in_an_undo(self):
        def prepare():
            self.install(2)
            self.server.save(text="later work")

        self.prepare = prepare
        self.cut_everywhere(lambda: self.kit.undo_last(APP), {(2, "later work"), (1, "work")})

    def test_power_cut_in_a_restore(self):
        self.prepare = lambda: None
        restore = lambda: self.kit.restore(APP, STAMP, "key")  # noqa: E731
        self.cut_everywhere(restore, {(1, "work"), (1, "from the backup")})


if __name__ == "__main__":
    unittest.main()
