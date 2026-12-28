"""Runs the kit's setup of the server itself on a throwaway Ubuntu 24.04 machine. CHANGES THE MACHINE.

Only for CI: sudo python3 -I server-kit/tests/check_host_setup.py --throwaway-machine
"""

import importlib.machinery
import importlib.util
import subprocess
import sys
from pathlib import Path

if "--throwaway-machine" not in sys.argv:
    sys.exit("this changes the machine: firewall, time zone, services")

KIT = Path(__file__).resolve().parents[1]
code = Path("/usr/local/lib/msp/1")
subprocess.run(["mkdir", "-p", code.parent], check=True)
subprocess.run(["cp", "-r", KIT, code], check=True)
Path("/usr/local/lib/msp/current").symlink_to(code)
Path("/usr/local/bin/mspctl").symlink_to("/usr/local/lib/msp/current/mspctl")

# Hosted runners bring another build of Docker, which Ubuntu's own package conflicts with.
packages = subprocess.run(["dpkg-query", "-W", "docker-ce"], capture_output=True)
if packages.returncode == 0:
    subprocess.run(["apt-get", "remove", "-y", "-q", "docker-ce", "docker-ce-cli", "containerd.io",
                    "docker-buildx-plugin", "docker-compose-plugin"], check=True)  # fmt: skip

loader = importlib.machinery.SourceFileLoader("mspctl", str(code / "mspctl"))
mspctl = importlib.util.module_from_spec(importlib.util.spec_from_loader("mspctl", loader))
loader.exec_module(mspctl)
kit = mspctl.Kit()
mspctl.setup_host(mspctl.Prompts({"timezone": "America/Denver"}), kit)
mspctl.setup_host(mspctl.Prompts({}), kit)  # a second run changes nothing and asks nothing


def out(*cmd):
    return subprocess.run(cmd, capture_output=True, text=True).stdout


mspctl.firewall(open_web=False)
assert "443" not in out("ufw", "status"), "a tunnel needs no open port"
mspctl.firewall(open_web=True)
firewall = out("ufw", "status", "verbose")
assert "Status: active" in firewall and "deny (incoming)" in firewall, firewall
assert {"22/tcp", "80/tcp", "443/tcp"} <= {w.strip("()") for w in firewall.replace("OpenSSH", "22/tcp").split()}, (
    firewall
)
units = [str(u) for u in Path("/etc/systemd/system").glob("msp-*")]
assert len(units) == 8, units
subprocess.run(["systemd-analyze", "verify", *units], check=True)
assert "169.254.169.254 drop" in out("nft", "list", "chain", "ip", "msp", "containers")
timers = out("systemctl", "list-timers", "--all")
assert "msp-backup.timer" in timers and "msp-update.timer" in timers and "msp-watch.timer" in timers, timers
assert out("systemctl", "is-enabled", "msp-recover.service").strip() == "enabled"
assert out("timedatectl", "show", "-p", "Timezone", "--value").strip() == "America/Denver"
assert "04:30" in out("apt-config", "dump", "Unattended-Upgrade::Automatic-Reboot-Time")
print(out("docker", "compose", "version"), out("mspctl", "status"), out("mspctl", "--version"))
result = subprocess.run(["systemctl", "start", "msp-recover.service"])
assert result.returncode == 0, out("journalctl", "-u", "msp-recover", "-n", "20")
print("the server setup works")
