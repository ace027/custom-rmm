# Plan: scripts in signed actions (FR-4, stage 3)

Status: built 2026-12-27, off until the manifest lists `script`. How to use it: [the runbook](../../docs/runbooks/action-scripts.md). It implements the "Scripts" part of [the action builder design](2026-12-27-action-builder-design.md), and waits for the agent slot after patching and the security dashboard's collection. No migration.

## The block

`script.run`, capability `script`, arguments `script` (text) and `timeout_s` (int). It produces no snapshot.

A `script` definition may also use `service` and `files.write` blocks. No other capability may use `script.run`.

**Validator (`rmm-recipe`, shared by server, agent and `rmm-sign`)**

- A block argument can be marked literal-only. `script` is, so a parameter or snapshot there is refused.
- `script` is not empty, has no NUL, and all scripts of a definition total at most 64 KiB.
- The first line of `script` is exactly `$ErrorActionPreference = 'Stop'` (see "When a script fails"). The PSA form fills it in.
- **A parameter value may not contain a NUL**, for every action and not only scripts. In a Windows environment block a NUL ends one variable and starts the next, so a technician could otherwise set `Path` for a script that runs as SYSTEM. `validate_params` refuses it on the server and the agent, and the code that builds the block refuses it again.
- `script.run` requires `platforms` to be exactly `[windows]`, `max_autonomy` at most 1, and `min_agent_version` at least the release that adds the block.
- The literal-only flag goes into `GET catalog/blocks` (additive), so the PSA form offers a text box and no parameter picker.

## Running it (Windows)

1. Create `<state dir>/scripts/<cmd_id>/` with the same SYSTEM-only access list the key folder uses. Refuse to run if the folder already exists.
2. Write the script as UTF-8 **with** a byte order mark. PowerShell 5.1 reads a file without one in the local code page, so accented text would change after signing.
3. Start `%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe` by full path with `-NoProfile -NonInteractive -ExecutionPolicy Bypass -File`, no window and no input. A group policy that enforces signed scripts still wins; the step then fails with PowerShell's own message.
4. Start it suspended, put it in a job object that kills everything on close, then resume it. Starting first and assigning later would let a fast child escape.
5. Pass only the environment listed below. The agent's own environment is not inherited, because it can hold agent settings.
6. Read both output streams while it runs and keep only the last part, so a chatty script can neither fill memory nor block on a full pipe.
7. Stop at the smaller of `timeout_s` and what is left of the action's own budget. `StepCtx` gains that deadline.
8. Delete the folder after the last stage, rollback included.

## Environment

Nothing else is set. Values come from Windows calls, never from the agent's own variables.

| Variable | Value |
| --- | --- |
| `SystemRoot`, `windir`, `SystemDrive` | The Windows folder and its drive (`GetSystemWindowsDirectoryW`) |
| `ComSpec` | `<System32>\cmd.exe` |
| `Path` | `<System32>`, the Windows folder, `<System32>\Wbem`, `<System32>\WindowsPowerShell\v1.0`, `<System32>\OpenSSH` |
| `PATHEXT` | `.COM;.EXE;.BAT;.CMD` |
| `PSModulePath` | `<System32>\WindowsPowerShell\v1.0\Modules` |
| `ProgramData`, `ProgramFiles`, `ProgramFiles(x86)`, `CommonProgramFiles` | Known folders (`SHGetKnownFolderPath`) |
| `USERPROFILE`, `APPDATA`, `LOCALAPPDATA` | The profile of the account the agent runs as (SYSTEM) |
| `COMPUTERNAME`, `OS`, `PROCESSOR_ARCHITECTURE`, `NUMBER_OF_PROCESSORS` | Windows calls; `OS` is `Windows_NT` |
| `TEMP`, `TMP` | A `tmp` folder inside the run's private folder |
| `RMM_WORK_DIR` | A `work` folder inside the run's private folder |
| `RMM_PARAM_<NAME>` | One per supplied parameter, name in upper case. Booleans are `true` or `false`. An optional parameter that was not supplied is not set. |

Windows PowerShell [adds two folders of its own to `PSModulePath`](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_psmodulepath?view=powershell-5.1) when it starts: the account's `Documents\WindowsPowerShell\Modules` and `%ProgramFiles%\WindowsPowerShell\Modules`. We cannot limit it to the system folder without breaking module loading. For SYSTEM, only administrators can write to either by default, so an ordinary user still cannot plant a module. A test pins the final list to these three.

## When a script fails

The step succeeds only if the exit code is 0. With `-File`, PowerShell [returns 1 when an error ends the script, N for `exit N`, and otherwise 0](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_powershell_exe?view=powershell-5.1#-file----filepath-args). By default a failed command, such as `Stop-Service` on a missing service, does not end the script. It would finish with 0, the step would count as a success, and rollback would not run.

So the validator requires the first line above. The line is part of the signed text, so the signer sees it and the agent adds nothing hidden. Two consequences:

- `param(...)` and `using` must come first in a script, so neither can be used. Parameters arrive as environment variables instead.
- **It does not cover programs the script starts.** After each one the author must check `$LASTEXITCODE` and `exit` with an error. The form and the signing runbook say so.

**To confirm on Windows CI:** with this setting, redirecting a program's error output (`2>&1` or `2>$null`) may end the script even when the program succeeded. If so, the form's hint and the signing runbook warn about it.

The author can still switch the setting back or catch an error later in the script. That is their choice and the signer sees it.

A timeout or a failure to start is also a failed step.

**What a timeout does not stop.** The job object ends every process the script started. Work it handed to a Windows service keeps running: a scheduled task, a process started through WMI, an MSI install. The timeout limits the script, not everything it set in motion.

**If the agent stops in the middle of a script.** Today the restarted agent refuses the unfinished command as a `replay`, so the run would read as rejected although the script may have changed the device. Instead:

- A private folder left for a pending command proves that it had started. The agent reports that run as `failed`, with the detail "the agent stopped while this action was running; it was not rolled back and the device may be partly changed".
- It does not run the script or the rollback again, because it cannot know how far the script got.
- It deletes the folder, with the saved state, only after that result is queued.

## Who can run scripts

**Rule: only someone who can open a SYSTEM shell on a device can run a script action on it.** An admin signs the text, but the person who runs it picks the device and the parameters. In the PSA this means admins and technicians, not managers. The rule covers single runs, bulk previews and bulk runs.

| Where | Check for a definition with capability `script` |
| --- | --- |
| RMM API | The same checks as a shell grant: a registered hardware key, and the device's client assigned to the caller. Also, the caller is in the stored signed technician list with that client in scope, which for shells the agent checks. Admins need this too. Otherwise 403. |
| PSA, both ways to run an action: the proxy (`agents/{id}/actions` and both `bulk-actions` routes) and a ticket (`POST /tickets/{id}/rmm-runs`, `rmm_runs.start`) | `rmm:shell_system`, on top of `rmm:act`. One shared function reads the action's capability from the RMM catalog; the ticket route already loads it. For someone without `rmm:shell_system` it answers 403 for a script, and also refuses if the lookup fails or the id is unknown. |
| PSA pages | Script actions are not offered to people without that permission. |

- The RMM check is one function shared with the shell grant, so the two cannot drift apart. Bulk runs check once for the client and again for each device when its command is sent.
- **Both sides are needed.** Managers can hold `RMM.Technician`, so the RMM cannot tell them from technicians by role. Only the PSA knows the difference, and only the RMM sees calls that do not come through the PSA.
- **Any later way to run an action** (schedules, automation rules) must call the same PSA function and the same RMM function. The RMM cannot catch a path the PSA forgets, because it cannot tell a manager from a technician.
- **PSA first.** The PSA check must be live before the manifest that turns scripts on is signed.
- **A limit compared with shells:** a shell needs a hardware-key touch that the agent verifies. An action does not, so the agent cannot check who asked. Someone who takes over the RMM server could run an already signed script with parameters of their choice. They could not change its text.

**Parameters are the untrusted part.** `rmm-sign review` lists the `RMM_PARAM_` names a script reads and warns when it contains `Invoke-Expression`, `iex`, `-Command`, `-EncodedCommand`, `[scriptblock]::Create` or `Add-Type`. The warning can miss other spellings, so the signing runbook tells the signer to refuse any script that executes a parameter.

## Problems found while reading the code

- **Output can lose the whole result.** The server drops a result whose detail contains a NUL, and PowerShell can print one. The agent must replace control characters other than line breaks and tabs before signing.
- **The end of the output is what gets cut.** The executor joins all steps of a stage and keeps the first 4,096 bytes. A script's error is at the end. Each script gets an equal share of the stage limit and keeps its tail, with a note of how much was cut.
- **Retries repeat a script.** Up to 3 retries are allowed on any step. Keep that, because the author signs the number, but show it next to the script in `rmm-sign review`.
- **Windows PowerShell writes output in the console code page.** Set the output encoding to UTF-8 without touching the signed text, or decode by the code page. Decide by testing on Windows CI.

## Where it goes

| Part | Change |
| --- | --- |
| `rmm-recipe` | Block, literal-only flag, limits, capability rule, first-line rule, no NUL in parameters |
| `rmm-platform` | A `run_script` function with the job object; a fake for tests; "not supported" on Linux and macOS |
| `rmm-agent-core` | The block, the deadline, output cleaning, folder cleanup, the result after a restart |
| `rmm-api` | Block list fields; who can run a script, for single and bulk runs |
| `rmm-sign` | Already prints scripts as numbered lines; adds the parameter list and the warning |
| PSA | One permission check used by the proxy and the ticket route, and script actions hidden from people without it (separate PR) |
| Docs | Signing runbook, stopping scripts, release order (server first), and the `script.run` line in `PROJECT.md` that lists it as out of scope |

## Tests

- Validator: parameter or snapshot as script text, size, platform, autonomy, wrong capability.
- Agent without `script` in its manifest refuses it.
- A NUL in a parameter value is refused by the validator, and again when the environment block is built.
- RMM API: a caller with no hardware key, one without the client, and one missing from the signed technician list each get 403, for single, preview and bulk. Other actions are unaffected.
- PSA: a manager gets 403 for a script action **through the proxy, in bulk and from a ticket**, and can still run other actions each way; an unknown content id or a failed lookup is refused.
- A restart in the middle of a script reports `failed`, runs nothing again, and leaves no folder behind.
- Any OS, with the fake: output tail, control characters, deadline, rollback reads a file an earlier step saved, folder removed afterwards.
- Windows CI: **a failed command in the middle of a script fails the step and starts rollback**; a script that does not parse fails; the script sees exactly the listed environment and the three module folders; exit codes, accented text both ways, a parameter holding `"; Remove-Item` stays data, a grandchild process dies on timeout, a non-admin cannot read or write the folder.

## Turning it on

Scripts stay off until Dyllan signs a new trust manifest that lists `script`, using the offline root key. Building and releasing the code does not turn them on.

## Stopping scripts

For the runbook. None of these stops a script that is already running.

- **One action, or all of them today:** publish a signed revocation list that names the content id of every script action to stop, with the everyday `artifact-revoke` YubiKey (`release.md`). The server refuses them at once. Agents pick the list up within 15 minutes or when they reconnect, and a command that has not reached its device expires after 10 minutes.
- **Scripts as a whole:** sign a manifest with a higher sequence number and without `script`, using the offline root key. This also covers any script signed later. It takes longer, so revoke first.
