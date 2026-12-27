# One-click fixes

What each signed fix in `catalog/` does to a device. How to sign them: [checklist](runbooks/sign-one-click-fixes.md). A technician runs one from the device page or a ticket in the PSA. The agent runs only what was signed, with the choices listed here.

No fix changes a user's documents, and only one deletes any: emptying the recycle bin, which is a separate fix and optional to sign.

| Fix | Needs | Who can run it |
| --- | --- | --- |
| Restart a stuck Windows service | Agent 0.2.0 | Anyone who may run actions |
| Clear the DNS cache, renew the IP address | Agent 0.3.0, scripts turned on | Only people who may open a SYSTEM shell |
| Close a hung app | Same | Same |
| Sync Intune and Group Policy | Same | Same |
| Reset Windows Update | Same | Same |
| Clean up the disk | Agent 0.3.0 | Anyone who may run actions |
| Empty old items from the recycle bin | Agent 0.3.0 | Anyone who may run actions |

The four that need scripts turned on run a script ([action-scripts.md](runbooks/action-scripts.md)). Edit it in `catalog/scripts/`, then run `cargo run -p xtask -- catalog`, which copies it into the definition.

**See it before it runs:** closing an app, resetting Windows Update and both cleanups have a `mode`. `show only` tells what would be closed, moved or deleted on that device, with sizes, and changes nothing.

## Restart a stuck Windows service (`service.restart`)

Stops the chosen service, starts it again and checks that it runs. It deletes nothing and does not change the startup type. If something fails, it tries once more to start the service.

| Choice | Service | What people notice |
| --- | --- | --- |
| `Audiosrv` | Windows Audio | Sound stops for a few seconds, also in a call |
| `BITS` | Background downloads | Downloads pause, then continue |
| `FontCache` | Font cache | Nothing |
| `IntuneManagementExtension` | Intune apps and scripts | An app install in progress may start over |
| `Spooler` | Print spooler | Printing pauses; waiting jobs are kept (use the print queue fix to clear them) |
| `stisvc` | Scanners and cameras | A scan in progress stops |
| `W32Time` | Clock sync | Nothing |
| `WSearch` | Windows Search | Search results are incomplete for a moment |

- A service outside this list cannot be chosen. Changing the list means signing a new version. Left out on purpose: services that cut the connection to the device (network, Wi-Fi, remote desktop), security tools, sign-in, Windows Update (it could interrupt an install) and services that other running services depend on.
- A service that was stopped is started. One that is missing, or disabled, makes the fix fail.
- A service that ignores the stop request for 60 seconds is left as it is, and the fix fails. It does not end the service's process. Use live tools for that.

## Clear the DNS cache, and renew the IP address if ticked (`network.refresh`)

- Always: `ipconfig /flushdns`. The next lookups are a little slower.
- With `renew_ip`: asks the DHCP server to renew the address of each connected adapter that uses DHCP. The address is never released first, so the device keeps it if the renewal fails. If the server hands out a different address, open connections drop for a moment. Fixed addresses are not touched.

## Close a hung app (`apps.close-hung`)

Ends every process of one app: Outlook (`OUTLOOK`, new Outlook `olk`), Word, Excel, PowerPoint, OneNote, Teams, Edge, Chrome, Firefox or Acrobat. **Unsaved work in that app is lost.** Ask the person first.

- `mode`: `show only` lists the processes, `close` ends them.
- `process_id`: only this process, for example one of two Excel processes.
- `session_id`: only this person's session. If several people have the app open, as on a terminal server, the fix refuses to close it without this.
- It cannot tell whether an app really hangs, because the agent does not see the person's windows. The technician decides.
- A process that cannot be ended does not stop the rest. The fix lists what is still running and reports a failure.
- It never ends processes of services, and it cannot end any other program.

## Sync Intune and Group Policy (`device.policy-sync`)

- Enrolled in Intune: starts Windows' own sync task. It finishes in the background. Microsoft does not document this task, so check it on one enrolled PC before relying on it.
- Always: `gpupdate /target:computer`, which applies changed computer policies. Policies of the signed-in person are not refreshed.
- It never restarts the device or signs anyone out. A policy that needs a restart waits for the next one.

## Reset Windows Update (`windows-update.reset`)

- `mode`: `show only` tells what it would do, `reset` does it.
- Stops BITS and Windows Update, renames `C:\Windows\SoftwareDistribution` to `SoftwareDistribution.rmm-old`, and starts Windows Update, which makes a new folder. This is [Microsoft's own procedure](https://learn.microsoft.com/troubleshoot/windows-client/installing-updates-features-roles/troubleshoot-windows-update-error-0x80070005) without its `catroot2` step, because that folder is often locked.
- Installed updates stay installed. Downloaded ones are fetched again, and the update history in Settings becomes empty.
- The old folder stays on the disk, so no space is freed. The copy from an earlier reset is deleted.
- If a step fails, the old folder is put back. If another program holds files in the new folder, that can fail too: the fix then says where the old folder is and still starts the services again.
- It refuses while an update is being installed, while a restart is pending, and when the Windows Update service is disabled. It does not notice updates that are only being downloaded, so do not run it during the device's patching window.
- It does not check for updates afterwards.

## Clean up the disk (`maintenance.disk-cleanup`)

Deletes files that were neither created nor changed in the last `older_than_days` days (7 to 365). This cannot be undone.

| Place | What goes |
| --- | --- |
| `C:\Windows\Temp` | Old files |
| `AppData\Local\Temp` of every user | Old files |
| Chrome, Edge and Firefox caches of every user | Old cached pages and scripts. Not passwords, cookies, history or downloads |
| `SoftwareDistribution\Download`, and the folder a Windows Update reset left | Files older than 30 days, whatever was asked for |

- Never: documents, desktop, downloads, mail, files in use, read-only files, folders, and links or what they lead to. An app that keeps something important in a temporary folder can lose it after that time.
- It works through the places for at most 15 minutes, then stops and says so. Run it again for the rest. Only one cleaning runs at a time.

## Empty old items from the recycle bin (`maintenance.recycle-bin`)

Permanently deletes files that people have thrown away: what anyone on the device put in the recycle bin of the system drive `deleted_days_ago` days ago or earlier (30 to 365). This cannot be undone. Newer items stay.
