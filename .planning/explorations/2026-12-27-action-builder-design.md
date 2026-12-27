# Design: author signed actions from the PSA (FR-4)

Status: proposed 2026-12-27. Design only; no code. PSA side: FR-5 in the PSA backlog.

## Decision

An admin builds the action in the PSA. The RMM stores it as an unsigned draft. The admin signs it on their own computer with `rmm-sign` and a YubiKey, then uploads the signed file in the PSA.

The signing key stays on the YubiKey. No server ever holds it, and no server can cause a signature. This is the workflow `docs/spec.md` ("Trust and signing") already describes, and the agent's signature checks do not change.

The PSA page can guide the whole flow, but the signature itself happens outside the browser.

## Options considered

| Option | Verdict | Why |
| --- | --- | --- |
| **Local `rmm-sign` with a YubiKey** | Chosen | The key cannot leave the card. A separate program, not a web page, shows what is being signed. The agent already trusts this signature. |
| Separate signing service holding the key | Rejected | It is still an online key. Whoever takes over that host can sign for every device. |
| Signing service that waits for a hardware-key approval in the browser | Rejected | Same online key. The service enforces the approval, so taking over the service bypasses it. |
| Browser hardware-key (WebAuthn) approval used directly as the signature | Rejected | No server key, but the page decides what the admin sees. A compromised PSA could show one script and have another signed. It also needs a new trust rule in every agent. |

Remote shells do use browser approval. The difference is reach: a shell grant covers one device once, while a signed definition can run on every device until it is revoked.

## What exists today

- `rmm-sign sign --type definition` validates a JSON draft, shows a diff, and signs with a card or a key file. `PUT /api/v1/catalog` verifies and stores the result.
- The PSA catalog page uploads that signed file. Nothing helps with writing the JSON.
- `GET /api/v1/catalog` returns metadata and parameters, but not the steps.
- There are six blocks: four `service.*` and two `files.*`. There is no script block and no platform field in a definition.

## Flow

1. **Build.** The PSA builds a form from the RMM's block list and saves a draft in the RMM.
2. **Submit.** The RMM validates the draft, assigns the next version for that action id, encodes the exact bytes to sign, and freezes them.
3. **Download.** The PSA offers the frozen draft as a request file.
4. **Sign.** The admin runs `rmm-sign review --request <file> --trust <file> --backend card --out <file>`, reads the action, types `yes`, enters the PIN and touches the key.
5. **Publish.** The admin uploads the signed file on the same PSA page, through the existing `PUT /api/v1/catalog`. The RMM verifies the signature and marks the matching draft published.

Draft states: `draft` -> `submitted` -> `published`. Withdrawing or rejecting a submitted draft returns it to `draft`, and a rejection carries a reason. Only a `draft` can be edited. Only one draft per action id can be submitted at a time; a second submit answers 409. This stops two drafts from getting the same version and one being refused only after it was signed. Editing a published action creates a new draft; signed definitions never change.

## Signing tool

Treat the request file as hostile, because a compromised server could have written it. `rmm-sign review` must:

- **Always show the full action**, decoded from the bytes it will sign. It never shows a description supplied by the server. It runs the same `validate_definition` as today.
- **Add a diff only as an extra**, after the full action, and name the version it compares with. The server picks that version, so even a genuine one could be an older action revoked for a harmful line, which the diff would then show as unchanged or not at all.
- **Verify the previous version before diffing.** The file carries the previous signed envelope and the trust manifest. The tool checks both against root keys pinned on the admin's computer, and checks that the action id matches and the version is lower. If anything fails, it shows a warning and no diff. Today's `--prev` only decodes the file and never checks its signature.
- **Remember the highest manifest sequence it has seen**, so a server cannot replay an old manifest in which a revoked key is still valid.
- **Show scripts as readable text**, with real line breaks and line numbers. Today a script would print as one escaped JSON line. Control characters and Unicode direction overrides are shown as visible escapes.
- **Always ask.** `review` has no `--yes` option.

It stays offline: no network code is added to `rmm-sign`.

## RMM API

All routes need `RMM.Admin` on a user token, so the PSA app identity cannot call them. All changes are audited.

| Route | Purpose |
| --- | --- |
| `GET /api/v1/catalog/blocks` | Blocks, their arguments and the limits, for building the form |
| `GET /api/v1/catalog/{content_id}` | Full definition, for viewing, editing and cloning |
| `GET`, `POST /api/v1/catalog/drafts` | List and create drafts |
| `GET`, `PUT`, `DELETE /api/v1/catalog/drafts/{id}` | Read, save and delete a draft. `PUT` carries the `revision` last read; a mismatch answers 409. |
| `POST /api/v1/catalog/drafts/{id}/validate` | Answers 200 with `{ok, errors: [{message}]}`; the validator stops at the first problem |
| `POST .../submit`, `.../withdraw`, `.../reject` | State changes |
| `GET /api/v1/catalog/drafts/{id}/signing-request` | The request file: payload bytes, previous signed envelope, manifest |

**Storage.** One new table, `msp.action_draft`: id, action id, state, revision, draft JSON, frozen payload, content id, author, rejection reason, timestamps. Like the other `msp.*` tables it is not per client, and only `rmm_api` is granted access. This needs one migration.

**Changes to existing behavior**

- `PUT /api/v1/catalog` refuses a definition whose id and version already exist with different content. The table is keyed by content id only, so today both would be stored.
- The dev stack mounts the whole `deploy/dev/trust` folder into the API container, and `scripts/dev-trust.sh` keeps the throwaway root and catalog keys there. Mount only `command.seed`, so that dev follows the same rule as production.
- Running an action checks the device's platform and agent version first and answers 422. Today the agent rejects it after the command is sent.
- The server checks every block's capability against the signed ceiling, as the agent does. Today it checks only the definition's own.

## Definition format changes

**Platform.** Add `platforms`, a list of `windows`, `linux` and `macos`. When the field is present, the agent refuses a definition that does not list its own platform. When it is missing, there is no platform check, so every definition signed so far keeps running as it does today. New drafts must set it. An empty list must be **left out of the encoding**: the agent and server re-encode a definition and compare bytes, so writing an empty list would invalidate every definition already signed.

**Scripts.** Add one block, `script.run`, in a new capability group `script`.

| Topic | Rule |
| --- | --- |
| Script text | A literal in the signed definition. The validator rejects a parameter or snapshot value there; otherwise anyone who can run the action could run any code. |
| Parameters | Passed as environment variables (`RMM_PARAM_<NAME>`), never pasted into the script text. |
| Size | At most 64 KiB of script text per definition. The whole definition travels inside each command. |
| Interpreter | Windows PowerShell 5.1 first, run from a plain file in a folder only SYSTEM can write. No encoded commands. |
| Account | SYSTEM. Running as the signed-in user is a later addition. |
| Limits | The step has a timeout, and the whole process tree is killed when it expires. |
| Result | Exit code 0 is success. The end of the output is kept, within the existing 4,096-byte stage limit. |
| Rollback | A rollback step can be a script. A private folder (`RMM_WORK_DIR`) lasts for the run, so an early step can save state for rollback to restore. |
| Autonomy | `max_autonomy` is at most 1, as the spec requires. |

A definition with `capability: script` may also use the service and file blocks. Other capabilities may not use `script.run`.

**Scripts are off by default.** The agent only runs capabilities listed in the root-signed manifest. Turning scripts on therefore takes a manifest signed with the offline root key, which no server can do.

**Old agents.** The validator requires `min_agent_version` to be at least the release that added any feature the definition uses.

`script.run` is listed as out of scope in `.planning/PROJECT.md` for milestone 2. The owner's later FR-4 request asks for scripts, so the milestone that plans this must update that line.

## What the PSA needs

The PSA stores nothing for this feature and never handles a key.

1. **Proxy routes** for the table above, all with `rmm:admin`. The proxy only forwards listed routes. The upload route already exists.
2. **A builder page:** details, platforms, parameters, and the four step lists (precheck, steps, verify, rollback). Build the block fields from `GET catalog/blocks`; do not hard-code them.
3. **A drafts list** with state, author and rejection reason.
4. **A signing panel** for a submitted draft: download the request file, show the command to run, and upload the signed file.
5. **Platform filtering** when picking an action for a device, using the new `platforms` field in the catalog list.

Notes for the PSA build:

- There are no webhooks for drafts, because the RMM's webhook events always belong to a client. Refetch when the page opens or regains focus.
- Parameter values and script output are stored with the run and visible to technicians. The page should warn authors not to put secrets in either.
- The page can be built against stage 1 below. Script fields appear once `catalog/blocks` lists `script.run`.

## Risks that remain

- **Malware on the admin's computer** could swap what is shown just before the touch. Requiring two signatures is the fix; the format and the manifest thresholds already support it, but it needs a second person with a key.
- **One person can write and sign.** That fits a one-admin shop. The audit log records the author and the uploader, and the envelope records the signing key.
- **`reversible` is the author's claim.** Nothing can prove that a script undoes itself.
- **A bad action that was signed** is stopped with the existing signed revocation list, not by deleting it.

## Build order

Each stage is a separate PR or phase and is useful alone.

1. **Drafts and signing:** the migration, the API, `rmm-sign review`, the duplicate-version check, and the layering check for the server crates. Works with today's six blocks and needs no agent release. The PSA page can start here.
2. **Platforms:** the new field, and the checks before running. Needs an agent release.
3. **Scripts:** `script.run`. Needs an agent release, then a root-signed manifest to turn it on.
4. **Optional signing helper:** a small desktop program, separate from `rmm-sign`, that signs the admin in with Entra, fetches submitted drafts and uploads the result. It removes the file download and upload. The PIN, the touch and the review stay.

## Acceptance checks

- No server process, image or secret contains a catalog key, and `rmm-server` still does not enable signing code (`rmm-trust` feature `sign`). Stage 1 adds `rmm-db`, `rmm-api` and `rmm-server` to that check in `scripts/check-layering.sh`, which covers only the agent crates today.
- A draft that was never signed cannot run on any device.
- A request file changed after submit is shown as changed content by `rmm-sign review`, and its signature does not publish the original draft.
- A forged "previous" version is refused as a diff base.
- With a genuine but revoked previous version that shares a harmful line with the draft, `rmm-sign review` still shows that line in the full action.
- Submitting a second draft of the same action answers 409.
- Every definition signed before the `platforms` change still verifies, byte for byte, and still runs on an updated agent.
- A script whose text comes from a parameter is rejected by the validator on the server, in `rmm-sign` and on the agent.
- `script.run` is rejected by an agent whose manifest does not list `script`.
