# Runbook: release and rollback of the agent

Purpose: publish a new agent build to all endpoints, watch it roll out, and recover from a bad build. Updates are pulled by the agent, verified twice (agent and watchdog) against the compiled-in root keys, installed by the watchdog into the inactive A/B slot and kept only if the new agent reports healthy.

**Use the script:** `scripts\release-guide.cmd` on a Windows PC does everything up to and including "Draft, sign, publish" below, and stops where you are needed. See [sign-one-click-fixes.md](sign-one-click-fixes.md#with-the-script). The steps by hand are for when it cannot be used.

How it works, in short:

1. The agent asks the server for the latest `release` (on connect and every 15 minutes), verifies it with the `release` role, and skips it when the version is not newer than its own, when the watchdog marked the artifact bad, or when a release is already staged.
2. Otherwise it downloads `GET /v1/artifacts/<sha256>` into `<root>/pending/`, compares size and SHA-256 with the signed values, writes `manifest.env`, `release.env`, `artifact` and last an empty `READY`.
3. `rmm-watchdog` verifies the staged release itself (manifest chain to the root keys, release role, time window, sequence above its floor, newer version, platform artifact, size, hash, not in `bad_hashes`), copies the artifact into the inactive slot, records a trial in `state.json` and starts it.
4. The new agent writes `health.json` (`version`, `pid`, `ts`) after each heartbeat. When it names the trial's version and pid within the health timeout (default 3 minutes, at most 5 minutes), the watchdog promotes the slot. Otherwise it returns to the previous slot and adds the artifact hash to `bad_hashes`.

## Before you start

- You need the `release` YubiKey (`yubikey-setup.md`), the `rmm-sign` binary from a reviewed commit, an Admin token for the API and the version number. Versions are semantic versions and must be strictly higher than the running one; the sequence number must be strictly higher than every earlier release.
- The first release that includes the platform check for actions must be version `0.2.0` or later. New catalog actions ask for at least that version, so an agent numbered lower refuses them.
- Deploy the server before you publish agent `0.2.0` or later. An older server cannot decode the new `platform` reject reason, so it drops those results.
- `0.3.0` is the first release that runs scripts in actions. Do not use that number for a build without them.
- The manifest installed on the server must grant the `release` role to your key (`root-ceremony.md`).

## Check the installer on Windows 10 and 11

Do this once before agent `0.3.0`, and again whenever the installer changes. CI only covers Windows Server. Use one throwaway VM of each, with a snapshot to go back to. `msi-validation.md` (steps 1 to 3) says how to build the MSI, reach the dev server and get a token.

Run the commands in PowerShell as administrator. On each VM:

1. [ ] **Install:** `msiexec /i rmm-agent-<v>-x64.msi SERVER_URL=https://rmm.local ENROLL_TOKEN=rmmenr_...`. It finishes without an error and the device shows up in the console.
2. [ ] **Service:** `Get-Service RMMWatchdog` says `Running`.
3. [ ] **Folder:** `(Get-Acl C:\ProgramData\RMM).Owner` says `BUILTIN\Administrators`, and `icacls C:\ProgramData\RMM` lists only `SYSTEM` and `Administrators`.
4. [ ] **Standard user:** signed in as a user who is not an administrator, opening `C:\ProgramData\RMM` is refused.
5. [ ] **Upgrade:** go back to the snapshot, install the previous MSI with a new token, then double-click the new MSI. The console still shows one device, online, and steps 2 to 4 still pass.
6. [ ] **Repair:** `msiexec /fa rmm-agent-<v>-x64.msi`. No black window appears, and the device stays online.
7. [ ] **Nothing moved:** `Get-ChildItem C:\ProgramData -Filter RMM-untrusted-*` finds nothing.
8. [ ] **Uninstall:** `msiexec /x rmm-agent-<v>-x64.msi`. `C:\ProgramData\RMM` and the service are gone.

The release guide makes a folder that runs all of this by itself (`scripts/installer-check.ps1`). Only the black window in step 6 needs your eyes.

If a step fails, stop and don't publish. Write the result in the table in `msi-validation.md`.

## Build

Build on the Windows runner with the production root keys compiled in; the version is baked in at build time:

```powershell
$env:RMM_ROOT_PUBKEYS = "<hex root key[,hex root key]>"
$env:RMM_AGENT_VERSION = "1.4.0"
cargo build --release --locked -p rmm-agent
```

The result is `target\release\rmm-agent.exe` for `windows-x86_64`. Check `rmm-agent.exe --version` prints `rmm-agent 1.4.0`, and run `scripts/check-agent-no-sign.sh` on the build machine's commit. The build must stay under 256 MiB.

## Upload

```sh
curl -sS --data-binary @rmm-agent.exe -H "Authorization: Bearer $ADMIN" \
  -H 'Content-Type: application/octet-stream' \
  https://rmm.example.com/api/v1/admin/artifacts
# {"sha256_hex":"<64 hex>","size":12345678}
```

The server computes the hash and stores the file under it; note both values. A repeated upload of the same bytes is harmless.

## Draft, sign, publish

Write `release.json`; `sha256` is the hex value returned by the upload, `size` the byte count, `name` a plain file name, `seq` higher than any earlier release, `expires_at` at most 400 days after `issued_at`:

```json
{
  "seq": 12,
  "version": "1.4.0",
  "issued_at": 1800000000,
  "expires_at": 1807776000,
  "artifacts": [
    {"platform": "windows-x86_64", "sha256": "<64 hex>", "size": 12345678, "name": "rmm-agent.exe"}
  ]
}
```

Sign with the YubiKey (release role) and review what is shown before confirming:

```sh
rmm-sign sign --type release --in release.json --backend card --expect-key-id <key_id> --out release.env
rmm-sign verify --roots <root pubkey> --root-threshold 1 --manifest manifest.env release.env
curl -sS -X PUT --data-binary @release.env -H "Authorization: Bearer $ADMIN" \
  -H 'Content-Type: application/octet-stream' https://rmm.example.com/api/v1/trust/release
```

HTTP 204 means the server verified and stored it. 422 means verification failed (wrong role, expired, sequence not above the stored release, or the stored manifest does not know your key). Releases are not pushed: agents pick it up within 15 minutes or at their next reconnect.

## Watch the rollout

Agents report their version in every heartbeat and the server keeps it. Two read-only Admin endpoints show it. Keep the token in an environment variable (`ADMIN`), never inline in a command or script.

Progress against the newest stored release:

```sh
curl -sS -H "Authorization: Bearer $ADMIN" https://rmm.example.com/api/v1/admin/rollout
# {"latest_release":{"version":"1.4.0","seq":12},"total_active":240,"on_latest":180,"behind":60,
#  "versions":[{"version":"1.3.2","count":60},{"version":"1.4.0","count":180}]}
```

- `latest_release` is the newest release stored on the server (`null` when there is none; then `on_latest` is 0 and `behind` equals `total_active`).
- `total_active`, `on_latest`, `behind` and `versions` count active agents only. `behind` counts agents on a lower version, and agents whose stored version is not a semantic version. An agent on a higher version than the release counts as neither.
- Offline agents stay in `behind` until they reconnect and update; the rollout is done when `behind` reaches 0 apart from machines you know are off.

Who is on which version, with filters `client_id`, `version`, `status`, and paging `limit` (1 to 500, default 100) and `offset`:

```sh
curl -sS -H "Authorization: Bearer $ADMIN" \
  'https://rmm.example.com/api/v1/admin/agents?version=1.3.2&status=active&limit=100'
# {"agents":[{"agent_id":"...","client_id":"...","device_id":"...","hostname":"PC-017","status":"active",
#   "version":"1.3.2","version_reported_at":"2027-01-10T08:00:00+00:00","last_seen":"2027-01-10T08:00:30+00:00"}],"total":60}
```

`version_reported_at` is when the version was last reported; an old value with an old `last_seen` means the machine is offline, not that the update failed. Each version change is also recorded as an `agent.version_changed` device event.

On an endpoint, `rmm-watchdog status --root "%ProgramData%\RMM"` prints `state.json`: `active_version`, `trial` (set while a new build is being proven), `bad_hashes`, `release_seq_floor`. The watchdog logs one JSON line per transition (`release_staged`, `release_installed`, `trial_promoted`, `trial_rolled_back`, `release_rejected` with a `reason`).

### Stages

A release reaches PCs in three stages: up to 5 percent of the active agents (at least one), up to 25 percent, then all. The first PCs that ask get it. A stage lasts at least 24 hours, and the next one starts only when at least half of the PCs that were offered the release run it.

The rollout pauses by itself when more than 10 percent of those PCs still report the old version two hours later. `stage` in `/api/v1/admin/rollout` shows the stage, how many PCs updated or failed, and `paused_reason`. A PC that was switched off in the middle of its update counts as failed too, so look at it before you go on.

Staff get a message at the server's `alert_url` within 15 minutes of such a pause, and `sudo mspctl status` shows it. Without an `alert_url` only the status and the server's log say so.

A PC that has to wait for its stage still gets the last release that reached everyone, if it runs something older. The server offers no release that has expired or is on the revocation list.

```sh
curl -sS -X POST -H "Authorization: Bearer $ADMIN" -H 'Content-Type: application/json' \
  -d '{"action":"resume"}' https://rmm.example.com/api/v1/admin/rollout
```

- `resume` goes on and stops counting the PCs that failed so far.
- `pause` stops new installs. PCs that already have the release keep it.
- `everyone` skips the remaining stages, for example for an urgent security fix.

A newer release starts again at the first stage. Installing with the MSI does not wait for a stage.

## Roll back

Downgrades are rejected by design, on the agent and in the watchdog, so a release cannot be replaced by an older version number. To go back to the previous build, publish it again as a newer release: rebuild (or reuse the previous artifact bytes) with a higher version, for example `1.4.1`, a higher `seq`, and the previous build's hash. Agents install it like any other update.

A build that starts but never reports healthy (crash, hang, no heartbeat within the health timeout) needs no action on the endpoint: the watchdog goes back to the previous slot by itself and records the hash in `bad_hashes`. The server keeps offering the release, the agent finds the hash in `bad_hashes` (`KnownBad`) and does nothing. Publish a fixed build with a higher version.

## Revoke a release

A release that must never install (even though it is correctly signed and the server still offers it) is revoked by publishing a new signed revocation list that names its artifact SHA-256 (or the release envelope's content id) in `revoked_hashes`. Sign it with the `artifact-revoke` role (the catalog key in the dev stack) and give it a `seq` above the current list; the validity window is at most 60 days. Keep every hash that is still revoked in the new list, because it replaces the old one.

```sh
cat > revocations.json <<'JSON'
{"seq": 1800000000001, "issued_at": 1800000000, "expires_at": 1803000000, "revoked_hashes": ["<64 hex artifact sha256>"]}
JSON
rmm-sign sign --type revocations --in revocations.json --backend <artifact-revoke key backend> --out revocations.env
curl -sS -X PUT --data-binary @revocations.env -H "Authorization: Bearer $ADMIN" \
  -H 'Content-Type: application/octet-stream' https://rmm.example.com/api/v1/trust/revocations
```

What happens next:

- Agents fetch the list on their next refresh (within 15 minutes or at reconnect). An offered release on the list is logged (`offered release is revoked`) and never downloaded or staged.
- Every staged release carries the agent's stored revocation list as `revocations.env`. The watchdog verifies it again, raises `revocations_seq_floor` and rejects a release on the list with `release_rejected` reason `revoked`. A missing, invalid, expired or older list is rejected with `bad_revocations`; an agent without a stored list stages nothing (`no_revocations`).
- A staged manifest older than the highest one the watchdog has accepted is rejected with `stale_manifest` (`manifest_seq_floor`).
- A build that is already installed is not removed by revoking it. Publish a fixed build with a higher version.

### `state_corrupt` freeze

If `state.json` and `state.json.bak` are both unreadable, the watchdog cannot know its sequence floors and known-bad hashes. It keeps running the bootstrap agent, logs `state_corrupt` with `frozen: true` and rejects every staged release with `state_corrupt` (updates are frozen) instead of resetting the floors. To clear it: stop the watchdog, inspect both files, restore a good copy of `state.json` (or, if none exists, delete both files so the watchdog starts as a fresh install, accepting that the floors and `bad_hashes` start at zero), then start the watchdog again.

## What `bad_hashes` means

`bad_hashes` in `state.json` lists SHA-256 values of artifacts that failed a trial on this endpoint. The watchdog never installs them again and the agent does not download them. It is per endpoint and persistent. The same bytes are never retried; a fixed build has a different hash. Do not edit the file by hand; reinstalling the agent resets it.

## Troubleshooting

| Symptom | Likely cause |
| --- | --- |
| Agent log `update failed ... hash_mismatch` | The stored artifact differs from the signed hash: upload again and publish a new release. |
| `release_rejected` `bad_manifest` / `bad_release` | The staged manifest does not chain to the compiled root keys, or the release was not signed with the `release` role. |
| `release_rejected` `replayed_seq` | `seq` is not above the one installed last. |
| `release_rejected` `stale_manifest` | The staged manifest has a lower `seq` than one the watchdog already accepted. |
| `release_rejected` `bad_revocations` / `revoked` | The staged revocation list is missing, invalid, expired or older than the accepted one; or the release is on it. |
| `release_rejected` `state_corrupt` | `state.json` and its backup are unreadable; see the freeze above. |
| `release_rejected` `downgrade` | The version is not higher than the active one. |
| `trial_rolled_back` | The new build did not report healthy in time; read the agent's own log first. |
| Agent log `no watchdog root: updates are disabled` | The agent runs without `rmm-watchdog` (set `RMM_WATCHDOG_ROOT` if the root is elsewhere). |
