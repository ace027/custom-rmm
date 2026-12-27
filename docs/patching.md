# Patching

Agents report which Windows and winget updates each device is missing. People decide which of them may be installed, and when; the server then starts the installation inside the maintenance window. **Installing needs an agent that supports it and a signed action**, see [turning it on](#turning-it-on). Design: [patching design](../.planning/explorations/2026-12-27-patching-design.md).

## Missing updates

| Route | Returns |
| --- | --- |
| `GET /api/v1/devices/{device_id}/updates` | Scan state per source and the missing updates |
| `GET /api/v1/clients/{client_id}/updates?site_id=` | Updates missing at a client, with the number of devices missing each |
| `GET /api/v1/patch-status?client_id=&site_id=` | One row per active Windows device: counts, scan times, pending restart |
| `POST /api/v1/devices/{device_id}/update-scan` | 202; asks the agent for a fresh scan. Admin or Technician, at most one per device per minute |

The reads accept Admin, Technician and Integration tokens, within their client scope.

- **No scan is not the same as no updates.** A source without a scan time was never scanned, so do not show that device as up to date.
- A failed scan keeps the last known updates and sets `error`.
- An update is named by `source` and `key`. The key is the update id for `windows` and `<package id>@<version>` for `winget`.
- The webhook `device.updates_changed` fires when the set of missing updates or the pending restart changes. It carries the device; read the routes above for the details.

Scans need an agent that supports them. Older agents never send one and refuse the scan command.

The agent scans three minutes after it starts, then once a day, on request and after every installation. It asks the update service Windows itself is set to use: Windows Update, Microsoft Update or a WSUS server. A failed scan is repeated after two hours. App updates come from winget, and only when the server asks for them (`winget_enabled`). They need a device that has winget, and only apps installed for all users count.

Microsoft [does not support](https://learn.microsoft.com/windows/package-manager/winget/troubleshooting#system-context) the winget program under the SYSTEM account the agent uses. It generally works when started from its own folder, which is what the agent does. If it needs the Visual C++ runtime and that is missing, the scan says so. Two routes come closer to being supported, and neither fits yet:

- Microsoft says its PowerShell module `Microsoft.WinGet.Client` can be used in the system context for apps installed for all users. Every PC would need the module, installed from the PowerShell Gallery. A Microsoft maintainer [said in 2023](https://github.com/microsoft/winget-cli/issues/3049) that this needs PowerShell 7.
- The module is built on winget's in-process COM library, which Microsoft publishes as [Microsoft.WindowsPackageManager.InProcCom](https://www.nuget.org/packages/Microsoft.WindowsPackageManager.InProcCom) under the MIT licence. The agent could ship it: a package of about 99 MB to keep up to date. In the same thread the maintainer called direct use "not an officially supported workaround", but expected no breaking change soon. It would also replace reading winget's table.

If the try on a test PC shows that the program is unreliable, the library is the next step.

winget and the installers it starts run as SYSTEM, so they get a `Path` with only Windows' own folders and a temp folder that only SYSTEM can use, `winget-temp` in the agent's state folder. Leftovers older than a day are removed the next time winget runs.

winget has no other output than a table meant for people. A row the agent cannot read, such as one whose id winget cuts off, is left out, and the scan is marked `truncated`. So is a list that does not end with winget's own count. A table that makes no sense at all counts as a failed scan.

Hidden updates are not listed, and neither are updates that only wait for a restart.

## Approvals and schedules

An update may be installed on a device only when it is approved **and** the client has an enabled schedule. A client starts with neither.

| Route | Does |
| --- | --- |
| `PUT /api/v1/clients/{client_id}/update-decisions` | Approves, declines or defers up to 200 updates, or forgets the decision (`none`). Admin, or a Technician of the client |
| `GET /api/v1/clients/{client_id}/patch-policies` | Lists the schedules, with the open or next window |
| `PUT /api/v1/clients/{client_id}/patch-policies` | Creates or replaces a schedule. Admin only |
| `DELETE /api/v1/clients/{client_id}/patch-policies?site_id=` | Removes a schedule. Admin only |

Each missing update of a device has a `state`: `pending`, `approved`, `approved_by_rule`, `declined` or `deferred`.

- A person's decision wins over a rule. A deferral that has run out no longer counts.
- Rules are part of a schedule, are empty by default and approve nothing while the schedule is off. `auto_classifications` approves Windows updates `auto_after_days` after their release. `auto_apps` approves every new version of a winget package at once.
- Approving a winget update approves that version only.
- A site can have its own schedule. It replaces the client's schedule and rules for that site; a site schedule with `enabled` false excludes the site. Decisions always cover the whole client.
- When the clocks change during a window, it ends after its full length or at its usual local time, whichever comes first. A window that would start in the skipped hour runs shortened, or not at all if it is an hour or shorter.
- App updates through winget are off until `winget_enabled` is set on the schedule, apart from the schedule itself. **This is unproven:** Microsoft does not support winget under the SYSTEM account the agent runs as. While it is off, devices are not asked for app updates and approved ones are not installed. While it is on, each online device is asked once a day.
- Restarts are off (`restart: never`) unless the schedule says `if_needed`.
- Changes are audited as `patch.decision`, `patch.policy` and `patch.policy_remove`.

## Installing

Once a minute the API looks for devices that are due and sends each the signed action `patching.install` (`catalog/patching.install.json`). A device is due when all of this holds:

- it is active and online, runs Windows, and its client is active
- its schedule is enabled and confirmed (see below), and the window is open with at least 20 minutes left
- it misses an approved update (app updates count only with `winget_enabled`), or it waits for a restart and the schedule allows one
- it has no run in this window yet. A run the device never started is tried again, three times at most

The action only starts the installation. The agent reports the outcome of each update when it is done, on `telemetry.<client>.<agent>.patchrun`. What the agent does by itself:

- It installs one update at a time and starts none in the last 10 minutes of the window. An update that has started is never interrupted, so a slow one can outlast the window.
- It accepts the licence of an approved update, and refuses updates that ask questions while they install.
- It restarts only if the schedule allows it and a five-minute warning still fits in the window. Programs that are open then are closed. Otherwise the restart stays pending.
- If the agent stops half way, it reports what was done at the next start and does not carry on. The rest is planned again for the next window.
- It updates apps with winget one approved version at a time, silently, and gives an installer two hours.
- It does not change Windows' own update settings. Windows may still install updates by itself, depending on how it is set up.

Without a report six hours after the window, the run counts as failed. Removing an approval or a schedule does not stop a run that has started.

| Route | Returns |
| --- | --- |
| `GET /api/v1/clients/{client_id}/patch-runs?device_id=` | Installation runs, newest first |
| `GET /api/v1/patch-runs/{run_id}` | One run with the outcome of each update |

- Run `status`: `queued`, `running`, `succeeded`, `partial` (not everything was installed), `failed`, or `expired` (the device never started it).
- The webhook `patch_run.finished` fires when a run succeeds, partly succeeds or fails.
- Runs are audited as `patch.run` and `patch.run_finished`.
- `patching.install` cannot be run by hand or in bulk (422), because that would get around approvals and windows.

## Turning it on

`install_ready` in the schedule list says whether this server can install updates, and `install_blocked` why not. It takes:

1. agents of version 0.2.0 or later that support it
2. a manifest signed with the root key that lists `patch` in `capability_ceiling`
3. `catalog/patching.install.json` signed with the catalog key and uploaded to `PUT /api/v1/catalog`

Even then no schedule starts by itself. An admin has to confirm each one, so that a schedule saved while nothing could be installed does not begin by surprise:

- A schedule shows `needs_confirmation: true` while it is enabled and not confirmed. It installs nothing.
- To confirm it, `PUT` the schedule with `confirm_install: true`. This is refused (422) while `install_ready` is false, and for a schedule that is not enabled.
- Later changes keep the confirmation. Switching the schedule off or removing it ends it.
- A site's schedule needs its own confirmation. Until then the site's devices install nothing, even if the client's schedule is confirmed.

## Try it on one test PC first

No automated test installs a real update on a real PC. Do this once on a Windows test machine you can afford to reinstall, before any client gets a schedule:

1. Make a client that holds only the test PC, and install agent 0.2.0 or later on it.
2. Wait ten minutes and open the PC's updates. The list should match **Settings > Windows Update > Check for updates**.
3. Add a schedule for that client with an open window of at least an hour and restarts set to never. Approve one small update and wait two minutes. Nothing may install, because the schedule is not confirmed.
4. Confirm the schedule. Within a few minutes a run should start, end as `succeeded`, and the update should appear in **Update history** on the PC.
5. A device installs once per window, so move the start time of the schedule to a few minutes ago; that makes a new window. Approve an update that needs a restart, such as the monthly cumulative update. It should install and leave the PC waiting for a restart, not restart it.
6. Move the start time again and set restarts to `if_needed`. The PC should show a five-minute warning, restart once, and report no pending restart afterwards.
7. For winget, set `winget_enabled` on the schedule. Install an older version of a common app for all users, for example `winget install 7zip.7zip --version 23.01 --scope machine`. Request a scan, approve the new version, move the start time and check that the app is updated.
8. Disable the schedule, move its start time and approve another update. Check that nothing installs. Enable it again and check that it asks for a new confirmation.

If a step goes wrong, disable the schedule and keep the run's error text and the agent's log.
