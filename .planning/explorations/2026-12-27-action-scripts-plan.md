# Plan: scripts in signed actions (FR-4, stage 3)

Status: planned 2026-12-27, not built. It implements the "Scripts" part of [the action builder design](2026-12-27-action-builder-design.md), and waits for the agent slot after patching and the security dashboard's collection. No migration.

## The block

`script.run`, capability `script`, arguments `script` (text) and `timeout_s` (int). It produces no snapshot.

A `script` definition may also use `service` and `files.write` blocks. No other capability may use `script.run`.

**Validator (`rmm-recipe`, shared by server, agent and `rmm-sign`)**

- A block argument can be marked literal-only. `script` is, so a parameter or snapshot there is refused.
- `script` is not empty, has no NUL, and all scripts of a definition total at most 64 KiB.
- `script.run` requires `platforms` to be exactly `[windows]`, `max_autonomy` at most 1, and `min_agent_version` at least the release that adds the block.
- The literal-only flag goes into `GET catalog/blocks` (additive), so the PSA form offers a text box and no parameter picker.

## Running it (Windows)

1. Create `<state dir>/scripts/<cmd_id>/` with the same SYSTEM-only access list the key folder uses. Refuse to run if the folder already exists.
2. Write the script as UTF-8 **with** a byte order mark. PowerShell 5.1 reads a file without one in the local code page, so accented text would change after signing.
3. Start `%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe` by full path with `-NoProfile -NonInteractive -ExecutionPolicy Bypass -File`, no window and no input. A group policy that enforces signed scripts still wins; the step then fails with PowerShell's own message.
4. Start it suspended, put it in a job object that kills everything on close, then resume it. Starting first and assigning later would let a fast child escape.
5. Pass a small fixed environment plus `RMM_PARAM_<NAME>` and `RMM_WORK_DIR`. The agent's own environment is not inherited, because it can hold agent settings.
6. Read both output streams while it runs and keep only the last part, so a chatty script can neither fill memory nor block on a full pipe.
7. Stop at the smaller of `timeout_s` and what is left of the action's own budget. `StepCtx` gains that deadline.
8. Delete the folder after the last stage, rollback included. On start, the agent deletes folders left by a crash.

Exit code 0 is success. Anything else, a timeout, or a start failure is a failed step.

## Problems found while reading the code

- **Output can lose the whole result.** The server drops a result whose detail contains a NUL, and PowerShell can print one. The agent must replace control characters other than line breaks and tabs before signing.
- **The end of the output is what gets cut.** The executor joins all steps of a stage and keeps the first 4,096 bytes. A script's error is at the end. Each script gets an equal share of the stage limit and keeps its tail, with a note of how much was cut.
- **Retries repeat a script.** Up to 3 retries are allowed on any step. Keep that, because the author signs the number, but show it next to the script in `rmm-sign review`.
- **Windows PowerShell writes output in the console code page.** Set the output encoding to UTF-8 without touching the signed text, or decode by the code page. Decide by testing on Windows CI.

## Where it goes

| Part | Change |
| --- | --- |
| `rmm-recipe` | Block, literal-only flag, limits, capability rule |
| `rmm-platform` | A `run_script` function with the job object; a fake for tests; "not supported" on Linux and macOS |
| `rmm-agent-core` | The block, the deadline, output cleaning, folder cleanup |
| `rmm-api` | Block list fields only |
| `rmm-sign` | Already prints scripts as numbered lines |
| Docs | Signing runbook, release order (server first), and the `script.run` line in `PROJECT.md` that lists it as out of scope |

## Tests

- Validator: parameter or snapshot as script text, size, platform, autonomy, wrong capability.
- Agent without `script` in its manifest refuses it.
- Any OS, with the fake: output tail, control characters, deadline, rollback reads a file an earlier step saved, folder removed afterwards.
- Windows CI: exit codes, accented text both ways, a parameter holding `"; Remove-Item` stays data, a grandchild process dies on timeout, a non-admin cannot read or write the folder.

## Turning it on

Scripts stay off until Dyllan signs a new trust manifest that lists `script`, using the offline root key. Building and releasing the code does not turn them on.
