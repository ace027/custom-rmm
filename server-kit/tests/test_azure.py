"""azure-setup.sh against a stand-in for Azure: what is left behind when something fails.

Run: python3 server-kit/tests/test_azure.py. Nothing here reaches Azure.
"""

import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "azure-setup.sh"

# Remembers what exists in a file. FAIL names a command that fails, such as "storage account create".
AZ = r"""#!/usr/bin/env python3
import json, os, sys
path = os.environ["STATE"]
state = json.load(open(path))
args = sys.argv[1:]
name = lambda flag: args[args.index(flag) + 1]
line = " ".join(args)
state["calls"].append(line)
fail = os.environ.get("FAIL")
def answer(value=""):
    json.dump(state, open(path, "w"))
    print(value)
    sys.exit()
if fail and line.startswith(fail):
    json.dump(state, open(path, "w"))
    sys.exit("az: refused")
if line.startswith("group exists"): answer(str("group" in state).lower())
if line.startswith("group create"): state["group"] = name("--tags").split("=")[1]
if line.startswith("group show"): answer(state["group"] if "tags" in line else "westus3")
if line.startswith("vm list"): answer("Succeeded" if "vm" in state else "")
if line.startswith("vm create"): state["vm"] = [open(name("--ssh-key-values")).read()]
if line.startswith("vm user update"): state["vm"].append(open(name("--ssh-key-value")).read())
if line.startswith("vm show"): answer("192.0.2.10" if "publicIps" in line else "PRINCIPAL")
if line.startswith("network nsg list"): answer("rmm-server-nsg" if "nsg" in state else "")
if line.startswith("network nsg create"): state["nsg"] = []
if line.startswith("network nsg rule create"): state["nsg"] = sorted({*state["nsg"], name("-n")})
if line.startswith("network nsg rule delete"): state["nsg"].remove(name("-n"))
if line.startswith("network nsg rule list"): answer("ssh" if "ssh" in state["nsg"] else "")
if line.startswith("storage account show"): answer("/storage")
if line.startswith("account show"): answer("SUBSCRIPTION")
if line.startswith("role assignment list"): answer("yes" if "role" in state else "")
if line.startswith("role assignment create"): state["role"] = True
answer()
"""
CURL = """#!/bin/bash
case "$*" in *ipify*) echo -n 198.51.100.5 ;; *) echo '{"Items": []}' ;; esac
"""
# Lets in the keys that the server knows. FAIL=ssh: the installer on the server fails.
SSH = r"""#!/usr/bin/env python3
import json, os, sys
state = json.load(open(os.environ["STATE"]))
args = sys.argv[1:]
if "ssh" not in state["nsg"]:
    sys.exit("timed out")
if open(args[args.index("-i") + 1] + ".pub").read() not in state["vm"]:
    sys.exit("Permission denied (publickey).")
if "BatchMode=yes" not in args and os.environ.get("FAIL") == "ssh":
    sys.exit("the installer failed")
if "BatchMode=yes" not in args and os.environ.get("FAIL") == "window":
    os.kill(os.getppid(), 1)  # SIGHUP, as when the browser tab is closed
"""
KEYGEN = """#!/bin/bash
echo "key $RANDOM$RANDOM" | tee "${@: -1}" > "${@: -1}.pub"
"""


class Azure(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.home = Path(folder.name)
        self.state_file = self.home / "state.json"
        self.state_file.write_text('{"calls": []}')
        tools = self.home / "bin"
        tools.mkdir()
        for name, text in (("az", AZ), ("curl", CURL), ("ssh", SSH), ("ssh-keygen", KEYGEN),
                           ("sleep", "#!/bin/sh\n")):  # fmt: skip
            (tools / name).write_text(text)
            (tools / name).chmod(0o755)

    def script(self, command, answers="", fail=""):
        env = {"PATH": f"{self.home}/bin:{os.environ['PATH']}", "HOME": str(self.home), "FAIL": fail,
               "STATE": str(self.state_file)}  # fmt: skip
        done = subprocess.run(["bash", SCRIPT, command, "rmm"], env=env, input=answers, capture_output=True, text=True)
        return done.returncode, done.stdout + done.stderr

    @property
    def state(self):
        return json.loads(self.state_file.read_text())

    def test_a_whole_run(self):
        code, said = self.script("create", "create\ntunnel\n")
        self.assertEqual(code, 0, said)
        self.assertIn("SSH is closed", said)
        self.assertNotIn("NOT FINISHED", said)
        self.assertEqual(self.state["nsg"], [])

    def test_nothing_is_made_without_a_yes(self):
        code, said = self.script("create", "no\n")
        self.assertEqual(code, 1, said)
        self.assertNotIn("NOT FINISHED", said)
        self.assertFalse([c for c in self.state["calls"] if " create" in c])

    def test_a_failure_says_what_costs_money_and_a_rerun_carries_on(self):
        steps = ["vm create", "storage account create", "storage container-rm create", "role definition create",
                 "role assignment create", "network nsg rule create -g msp-rmm --nsg-name rmm-server-nsg -n ssh",
                 "ssh", "window"]  # fmt: skip
        for step in steps:
            with self.subTest(step):
                self.state_file.write_text('{"calls": []}')
                code, said = self.script("create", "create\nports\n\n", fail=step)
                self.assertNotEqual(code, 0, said)
                self.assertIn("COSTS MONEY", said)
                self.assertIn("az group delete -n msp-rmm", said)
                self.assertEqual(self.state["nsg"], ["web"])
                # A server that exists is not asked about again.
                code, said = self.script("create", "create\n\n" if step == "vm create" else "\n")
                self.assertEqual(code, 0, said)
                self.assertEqual(self.state["nsg"], ["web"])
                made = [c for c in self.state["calls"] if c.startswith(("vm create", "network nsg create"))]
                self.assertEqual(len(made), 3 if step == "vm create" else 2)

    def test_it_never_claims_that_ssh_is_closed_when_it_is_not(self):
        for fail in ("network nsg rule delete", "network nsg rule list"):
            with self.subTest(fail):
                self.state_file.write_text('{"calls": []}')
                code, said = self.script("create", "create\ntunnel\n", fail=fail)
                self.assertNotEqual(code, 0, said)
                self.assertIn("SSH MAY STILL BE OPEN", said)
                self.assertIn("az network nsg rule delete -g msp-rmm --nsg-name rmm-server-nsg -n ssh", said)
                self.assertNotIn("SSH is closed", said)
                code, said = self.script("close") if "delete" in fail else (0, "SSH is closed")
                self.assertEqual((code, "SSH is closed" in said), (0, True), said)

    def test_a_lost_key_is_replaced(self):
        self.script("create", "create\ntunnel\n")
        code, said = self.script("ssh")
        self.assertEqual((code, len(self.state["vm"])), (0, 1), said)
        (self.home / ".ssh/msp-server").unlink()
        code, said = self.script("ssh")
        self.assertEqual((code, len(self.state["vm"])), (0, 2), said)
        self.assertEqual(self.state["nsg"], [])

    def test_ssh_needs_a_server(self):
        code, said = self.script("ssh")
        self.assertEqual(code, 1)
        self.assertIn("there is no rmm-server", said)


if __name__ == "__main__":
    unittest.main()
