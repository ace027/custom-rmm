---
phase: 07-catalog-read-and-on-behalf-of-actions
compacted: 2026-12-17
original_summaries: [07-01-SUMMARY.md, 07-02-SUMMARY.md]
requirements_satisfied: [REQ-07]
---

# Phase 7: Catalog read and on-behalf-of actions — Compacted Summary

## Deliverables
- 07-01 OBO identity (via) and catalog read (Complete): crates/rmm-api/src/auth.rs, crates/rmm-api/src/caller.rs, crates/rmm-api/src/catalog.rs, crates/rmm-api/src/lib.rs, crates/rmm-api/tests/catalog.rs
- 07-02 On-behalf-of action runs with technician audit (Complete): crates/rmm-api/src/actions.rs, crates/rmm-api/tests/obo_actions.rs, docs/openapi.json

## Decisions
- 07-01: Decoding uses Envelope::from_bytes then Definition::from_envelope_payload. I did not call actions.rs's private check_definition, because the plan forbids editin
- 07-01: ParamSpec is serialized as-is for params, with kind in snake_case. In OpenAPI it is typed as Vec<Object>.
- 07-02: issue_command keeps its 5-argument signature and delegates to the new issue_command_as. tests/actions.rs and tests/integration_clients.rs call it directly and a
- 07-02: Admin callers also get tech_oid and tech_name in the audit; via is set only when the azp is on the Integration allowlist.

## Conventions and Open Questions
- 07-01 convention: Caller now has `via: Option<String>`. Wave 2 should take it from the Caller extractor and pass it into the issue_command audit detail.
- 07-01 convention: Authenticator::is_integration_app(&str) and verify_full -> Verified { claims, kind, azp } are available.
- 07-01 convention: Caller is only constructed in caller.rs, so no other call sites needed changing.
- 07-02 convention: Use issue_command_as with ActorInfo{oid,name,via} for any new caller that needs the technician identity in the audit.
- 07-02 convention: git status also shows .planning/memory/PREFERENCES.md modified. I did not touch it.

## Files Modified
| File | Change |
|------|--------|
| `crates/rmm-api/src/auth.rs` | 07-01: OBO identity (via) and catalog read |
| `crates/rmm-api/src/caller.rs` | 07-01: OBO identity (via) and catalog read |
| `crates/rmm-api/src/catalog.rs` | 07-01: OBO identity (via) and catalog read |
| `crates/rmm-api/src/lib.rs` | 07-01: OBO identity (via) and catalog read |
| `crates/rmm-api/tests/catalog.rs` | 07-01: OBO identity (via) and catalog read |
| `crates/rmm-api/src/actions.rs` | 07-02: On-behalf-of action runs with technician audit |
| `crates/rmm-api/tests/obo_actions.rs` | 07-02: On-behalf-of action runs with technician audit |
| `docs/openapi.json` | 07-02: On-behalf-of action runs with technician audit |

## Verification
- 07-01 (REQ-07): 6/6 verification commands passed
- 07-02 (REQ-07): 6/6 verification commands passed

## Agents
- 07-01: engineering-security-engineer
- 07-02: engineering-security-engineer
