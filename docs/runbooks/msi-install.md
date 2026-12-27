# MSI install, repair and uninstall

The installer is a per-machine, x64, unsigned MSI built from `installer/wix/Package.wxs`.

The binaries link the C runtime statically (`.cargo/config.toml`), so the target machine needs no VC++ Redistributable. CI enforces this with `scripts/check-windows-crt.sh`.

## Prerequisites (build machine, Windows)

- Rust toolchain and the repo checkout
- WiX 5 as a dotnet tool:
  `dotnet tool install --global wix --version 5.0.2`
  `wix extension add --global WixToolset.Util.wixext/5.0.2`
- `RMM_ROOT_PUBKEYS` set to the root public keys compiled into the release binaries

## Build

```
cargo run -p xtask -- msi [--out DIR] [--no-build]
```

This builds release `rmm-agent`, `rmm-watchdog`, `rmm-session` and `rmm-secure-root`, stages them and
writes `<out>/rmm-agent-<version>-x64.msi` (default `target/msi`). `--no-build`
reuses `target/release`. On other platforms `--dry-run` prints the commands.

## Silent install and enrollment

```
msiexec /i rmm-agent-<v>-x64.msi /qn SERVER_URL=https://rmm.example.com ENROLL_TOKEN=rmmenr_... /l*v install.log
```

`ENROLL_TOKEN` is a hidden property: it is masked in `install.log` and never stored.
Enrollment runs once, before the service starts, via
`rmm-agent enroll --if-not-enrolled`. If it fails (bad token, server unreachable) the
install fails and rolls back, so deployment tooling sees a non-zero exit code
(1603). `SERVER_URL` is required whenever `ENROLL_TOKEN` is set.

Without `ENROLL_TOKEN` the service is installed but the machine is not enrolled;
enroll later with `rmm-agent enroll` from `%ProgramData%\RMM\bootstrap`.

## The data folder

Any signed-in user can create folders in `%ProgramData%`, so the installer makes
`%ProgramData%\RMM` safe before it writes to it (`rmm-secure-root`, which is only inside the MSI), and the
watchdog does so again at every start. Administrators own the folder and only SYSTEM and
Administrators have access.

- **First install:** a folder that is already there is not used. This includes one left by a
  hand-run agent, so enroll again.
- **Upgrade and repair:** everything is kept. If another account owned the folder, now or at
  an agent start since the last install, only the identity, keys, trust documents and queued data
  are kept, and the agent starts again from the installer's copy. Quarantined files stay in the
  folder that was moved away.
- Things another account put inside, and links, are moved out.

Nothing is deleted. What was not trusted is in `%ProgramData%\RMM-untrusted-<time>`; look at
it, then delete it. Uninstall leaves it there. Finding one on a PC is worth a closer look,
because a normal install never makes one.

If the installer stops at `SecureRootFresh` or `SecureRootInstalled` in the log, a program has
something in the folder open, or `%ProgramData%\RMM` is a link. Restart the PC, or remove the
link, and try again.

## Repair

```
msiexec /fa rmm-agent-<v>-x64.msi /qn /l*v repair.log
```

Restores the MSI-owned files only. Updater-owned directories, state and the agent
identity under `%ProgramData%\RMM` are not touched, and enrollment is not repeated.

## Upgrade

Installing a newer MSI performs a major upgrade. The `%ProgramData%\RMM` tree is kept. If the
upgrade fails, the old version is put back.

## Uninstall

```
msiexec /x rmm-agent-<v>-x64.msi /qn /l*v uninstall.log
```

| Item | Result |
|---|---|
| Service `RMMWatchdog` | stopped and removed |
| `%ProgramFiles%\RMM` (watchdog, session helper), logon Run value | removed |
| `%ProgramData%\RMM\bootstrap` | removed |
| Rest of `%ProgramData%\RMM` (updater files, state, identity) | removed on full uninstall only; kept on upgrade |

The server-side device record is not deleted; revoke it in the console.
