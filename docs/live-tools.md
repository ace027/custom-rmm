# Live management tools

Manage a Windows device's services, processes and registry live, over a session
the technician opens with their hardware key. For the console (the PSA) and for
operators. `crates/rmm-proto/src/tools.rs` is the exact definition.

## Open a session

The same three steps as a shell, with the shell `tools`:

1. `POST /api/v1/agents/{agent_id}/shell` with `{"shell": "tools"}`. Leave out
   `run_as`; the tools always run as the agent's account.
2. Have the hardware key sign the challenge, then
   `POST /api/v1/shell-sessions/{grant_id}/open`.
3. Connect the WebSocket to `ws_url`.

One session serves all three tools, so one key touch covers them. A device
allows two sessions at a time, shells included. The default length is one hour,
the longest four.

## Messages

Every frame is JSON text. Frames with `type` are about the session:

- `{"type":"ready"}`: the device listens. Send nothing before it.
- `{"type":"closed","reason":"...","message":"..."}`: the session ended. A
  device whose agent is too old, or that does not run Windows, answers
  `shell_not_allowed`. Other reasons are those of a shell, plus
  `audit_unavailable` and `bad_response`.

Requests and responses carry an `id` (1 or higher, unique among the requests
waiting; at most 16 wait at once). Responses can arrive out of order.

```json
{"id": 7, "op": "services.stop", "params": {"name": "Spooler"}}
{"id": 7, "ok": true, "before": {"status": "running", "...": "..."}, "after": {"status": "stopped", "...": "..."}}
{"id": 8, "ok": false, "error": {"code": "refused", "message": "..."}}
```

Error codes: `invalid`, `refused`, `not_found`, `too_large`, `timeout`,
`partial`, `unsupported`, `failed`, `not_ready`. Show `message`.

| `op` | `params` | Answer |
| --- | --- | --- |
| `services.list` | none | `result`: list of services |
| `services.start`, `services.stop`, `services.restart` | `name` | the service before and after |
| `services.set_start_type` | `name`, `start_type` (`automatic`, `automatic_delayed`, `manual`, `disabled`) | the service before and after |
| `processes.list` | none | `result`: list of processes |
| `processes.end` | `pid`, `started_at_ms` (from the list), `tree` (default false) | the processes before; `after.ended`, `after.failed` |
| `registry.list` | `path`, or `""` for the roots | `result`: `subkeys`, `values`, `incomplete` |
| `registry.get_value` | `path`, `name` (`""` is the default value) | `result`: the value |
| `registry.set_value` | `path`, `name`, `value` | the value before and after |
| `registry.delete_value` | `path`, `name` | the value before |
| `registry.create_key` | `path` | `after.created`: the keys created |
| `registry.delete_key` | `path`, `recursive` (default false) | `before.keys`: every key with its values |

- **Live processes:** ask for `processes.list` again every two seconds or so
  while the page is visible. `cpu_percent` is the share of the whole machine
  since the previous list, so it is null in the first.
- **Registry values** look like `{"type": "REG_DWORD", "data": 80}`. `REG_SZ` and
  `REG_EXPAND_SZ` take a string, `REG_MULTI_SZ` a list of strings, `REG_DWORD` a
  number, `REG_QWORD` a decimal string and `REG_BINARY` hex. `OTHER` is read only.
- **Large values** are cut in `registry.list` (`truncated`). Fetch them with
  `registry.get_value` before editing.
- **Roots** are HKLM, HKU, HKCR and HKCC. A signed-in user's own settings are
  under `HKU\<SID>`.

## What the device refuses

- Changing the service the agent runs under, or ending the agent.
- Any registry change to that service's key, in every control set, and deleting a
  key above it. If the agent cannot tell which service it runs under, it changes
  nothing under `Services`.
- Deleting a key right under `HKLM\SYSTEM`, such as `Select` or `Setup`.
- Ending a process Windows cannot run without.
- `HKLM\SAM` and `HKLM\SECURITY`, which hold credentials.
- Changing or deleting a value over 64 KiB, and deleting a key tree over 500 keys
  or 64 KiB: the previous content could not be audited in full.

**These refusals guard against mistakes. They are not a security boundary.** A
technician with a tools session has the agent's full rights on the device, as in
a remote shell. Other registry settings can still stop the agent or Windows from
starting. What protects a device is who may open a session: the hardware key, the
technician list and the client scope. The audit log then shows what they did.

## Audit

Tools sessions have no recording. Opening one is audited like a shell
(`shell.grant`, `shell.open`). Each change adds two events, readable with
`GET /api/v1/audit`:

- `tools.request`, written before the device gets the request: `session_id`,
  `tech_id`, `request_id`, `op`, `params`.
- `tools.result`: `session_id`, `request_id`, `op`, `outcome` (`succeeded`,
  `failed` or `unknown`), `error`, `before`, `after`.

A request that cannot be audited is refused. `unknown` means the connection to
the device was lost before it answered; the change may have been made. If the
API itself stopped meanwhile, the request has no result event at all.

Lists and reads are not audited.

**Registry data is for admins only.** Registry values can hold secrets, so
technicians and the PSA's app login get `"hidden": true` in place of `data`, in
`params.value` as well as in `before` and `after`. The path, value name, type and
size stay visible. The log itself keeps the data, so treat the database and its
backups as sensitive.
