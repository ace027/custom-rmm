# Phase 17: Shell rejection reason, SYSTEM or user shell, and key management -- Context

## Phase Goal
A rejected shell tells the technician why; Windows shells can run as SYSTEM or the signed-in user; technicians can see and remove their own hardware keys.

## Requirements Covered
- REQ-18

## What Already Exists (from prior phases)
- ShellGrant in crates/rmm-trust/src/docs.rs:197 (deny_unknown_fields): grant_id, agent_id, client_id, tech_id, cred_id, issued_at, open_by, max_duration, shell, record, e2e_pubkey; co-signed via WebAuthn (rmm-trust/src/webauthn.rs)
- API builds the grant in crates/rmm-api/src/shell.rs:167-272; audits shell.grant :253, shell.assertion_rejected :412, shell.open :463; RequireRole<Technician> at :294 and :532
- Relay crates/rmm-api/src/relay.rs: waits for status 'opening' (:132), sets 'open' on first output (:218); rmm-db shell.rs update_shell_status already supports status 'rejected' with close_reason (:485), ShellSession.close_reason exists (:408)
- Agent verifies grants in crates/rmm-agent-core (shell_verify.rs:78 returns unknown_tech etc.) and returns the refusal as a signed ActionResult (commands.rs:536-548), which never reaches the session row today (issue #16)
- Recording header written in crates/rmm-api/src/recording.rs:160-166
- Windows spawn: crates/rmm-platform/src/pty.rs:160 spawn_shell via portable-pty ConPTY; windows 0.62 crate features in root Cargo.toml:27-38
- WebAuthn credentials: msp.webauthn_credential (0006_shell.sql); register routes lib.rs:332-339 (technicians.rs:156, 232); rmm-db shell.rs list_credentials:275, revoke_credential:306
- Latest migration 0016

## Key Design Decisions
- Rejection reason: wherever the server receives the agent's ActionResult for a shell-open command, a refusal marks the session 'rejected' with close_reason = the agent's code. The relay checks the row both before waiting and while waiting; on 'rejected' it sends {"type":"closed","reason":code,"message":text} and closes, so a browser that connects after the refusal still gets it (no race). Codes map to fixed messages in the API (unknown_tech -> 'Your hardware key is not on this device's technician list yet; wait a minute and retry, or ask an admin to resync technicians'; expired, bad_signature, wrong_agent, busy and an 'other' fallback). Unknown codes pass through as 'other' with the raw code.
- run_as is an optional grant field: absent means the agent's own account (today's behaviour, SYSTEM for the installed service), Some(User) means the active console user. It is skip_serializing_if None so grants without it stay byte-identical and old agents keep working; old agents reject run_as=user grants (deny_unknown_fields), which fails closed. The API body field run_as is 'system' (default) or 'user'.
- Role policy (assumed, owner may tighten): both run_as values need RMM.Technician as today. The board suggested admin-only SYSTEM; not adopted because installed-service shells are already SYSTEM for technicians and the PSA sends no run_as until its phase 35, so admin-only would break every current technician shell.
- Windows user shell: WTSGetActiveConsoleSessionId + WTSQueryUserToken + CreateProcessAsUserW with a ConPTY (PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE) and the user's environment block (CreateEnvironmentBlock). No console user -> refusal code 'no_user_session'. Non-Windows agents refuse run_as=user with 'unsupported'.
- run_as is stored on the shell session (migration 0017 adds msp.shell_session.run_as text not null default 'system' check in ('system','user')), included in the shell.grant and shell.open audit details and in the recording header as "run_as".
- Key management: GET /api/v1/technicians/me/credentials lists the caller's keys (cred_id base64url, alg, aaguid, created_at, revoked_at; no public key); DELETE /api/v1/technicians/me/credentials/{cred_id} revokes one of the caller's own keys (404 for someone else's or unknown, 404 if already revoked), audited as technician.credential_revoked, and triggers the same technician-list republish that registration does. Deleting the last key is allowed (the user can register again).
- Board quick-assess ran (6.3/10, no red flags); its split into rejection/keys first and run_as second is adopted as two waves.

## Plan Structure
- **Plan 17-01 (Wave 1)**: Shell rejection reason and hardware-key list and removal -- Send the agent's shell refusal reason to the browser without a race, and let technicians list and revoke their own hardware keys.
- **Plan 17-02 (Wave 2)**: Shell as SYSTEM or the signed-in Windows user -- Carry a run_as choice in the signed shell grant and have the Windows agent open a user shell in the active console session when asked.
