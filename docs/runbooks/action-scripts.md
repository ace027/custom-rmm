# Runbook: scripts in catalog actions

An action can run PowerShell on Windows devices with the `script.run` block. The script text is part of the signed action, so nobody can change it after signing. Write, sign and publish it as in [action-signing.md](action-signing.md).

Scripts are off until the trust manifest lists the `script` capability (see "Turn scripts on").

## Rules

The server, the agent and `rmm-sign` all check these:

- The action's `capability` is `script`. It may also use service and file quarantine blocks.
- `platforms` is exactly `["windows"]`, `min_agent_version` is at least `0.3.0`, and `max_autonomy` is at most 1.
- The first line of every script is `$ErrorActionPreference = 'Stop'`.
- All scripts of one action together are at most 64 KiB.
- A parameter can never be part of the script text.

## Write a script

It runs in Windows PowerShell 5.1 as SYSTEM, without a window, input or a profile.

- **Success is exit code 0.** Anything else, or running out of time, fails the step and starts the rollback. The first line makes a failed PowerShell command end the script with code 1.
- **Check every program you start.** The first line does not cover them:

  ```powershell
  dism.exe /Online /Cleanup-Image /RestoreHealth
  if ($LASTEXITCODE -ne 0) { exit 1 }
  ```

- **Wait for what you start.** When the script ends, also normally, every program it left running is ended too. With `Start-Process`, an installer would be cut off while the step reports success. Wait for it and check its exit code:

  ```powershell
  $p = Start-Process "$env:RMM_WORK_DIR\setup.exe" -ArgumentList '/quiet' -Wait -PassThru
  if ($p.ExitCode -ne 0) { exit 1 }
  ```

- **Leave `retries` at 0 unless the script is safe to repeat.** A retry runs the whole script again, also after a timeout, in the same work folder.
- **Do not redirect a program's error output** (`2>&1`, `2>$null`). With this first line, Windows PowerShell ends the script when the program writes to it, even if the program succeeds.
- `param(...)` and `using` do not work, because they would have to come first.
- **Parameters are variables:** `days_old` arrives as `$env:RMM_PARAM_DAYS_OLD`, always as text. An optional parameter that was not filled in is not set.
- **Never run a parameter as code**, for example with `Invoke-Expression` or `powershell -Command`. The person who runs the action types it.
- **For a rollback, save the old state** in `$env:RMM_WORK_DIR`. Later scripts of the same run, rollback included, find it there. The folder is deleted afterwards.
- The result keeps the end of the output, 4,096 bytes shared by the steps of a stage. Print what matters last, and no secrets.

The script sees only these variables, besides its parameters: `SystemRoot`, `windir`, `SystemDrive`, `ComSpec`, `Path` (Windows folders only), `PATHEXT`, `PSModulePath`, `ProgramData`, `ProgramFiles`, `ProgramFiles(x86)`, `CommonProgramFiles`, `USERPROFILE`, `APPDATA`, `LOCALAPPDATA`, `COMPUTERNAME`, `OS`, `PROCESSOR_ARCHITECTURE`, `NUMBER_OF_PROCESSORS`, `TEMP`, `TMP` and `RMM_WORK_DIR`.

**A script does not see the device's normal `Path`.** Start an installed program by its full path, such as `& "$env:ProgramFiles\Vendor\tool.exe"`. `TEMP` is a folder of this run that only SYSTEM can open. Both keep an ordinary user from planting a file that the script would then run as SYSTEM. For the same reason, do not run or load anything from a folder that ordinary users can write to.

Set `timeout_s` to at least 120, also for a short script, and the action's own `timeout_s` to more than its steps need together. The first time PowerShell runs on a device it can spend up to a minute examining the installed modules.

A time limit ends the script and the programs it started. It limits the script, not everything it set in motion: a script running as SYSTEM can still start something that outlives it through a scheduled task, a service, WMI or an MSI install. Look for these when you review a script.

## Before you sign

`rmm-sign review` prints each script with line numbers, the parameters it reads and calls that often run text as code. The list of calls can miss other spellings, so read the script yourself. Refuse it if it runs a parameter as code.

## Who can run one

Only someone who may open a SYSTEM shell on the device: they have a registered hardware key, the client is assigned to them, and they are on the signed technician list with that client. Admins need this too. The PSA also refuses managers.

The PSA shows the full script text before a run. Every technician can read the text of a signed action through the API, so never put a secret in a script.

## When the agent stops during a script

The run is reported as `failed` with "the agent stopped while this action was running". Neither the script nor the rollback runs again. Check the device by hand.

## Turn scripts on

1. Deploy the server.
2. Check that the PSA refuses a manager who tries to run a `script` action.
3. Sign a trust manifest with a higher `seq` and `script` in `capability_ceiling`, using the offline root key ([root-ceremony.md](root-ceremony.md)), and publish it.
4. Release agent `0.3.0` or later ([release.md](release.md)).

The first time, follow [sign-one-click-fixes.md](sign-one-click-fixes.md), which covers scripts, patching and the fixes in one go.

## Stop scripts

None of these stops a script that is already running.

- **One action, or all of them today:** publish a signed revocation list with the content id of every script action to stop, using the `artifact-revoke` key (the "Revoke a release" steps in [release.md](release.md) work the same way for a content id). The server refuses them at once. Agents fetch the list within 15 minutes or when they reconnect, and a command that has not reached its device expires after 10 minutes.
- **All scripts, also ones signed later:** sign a manifest with a higher `seq` and without `script`, using the offline root key. This takes longer, so revoke first.
