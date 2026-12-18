# Phase 14: API contract check and end-to-end PSA simulator — Review Fixes

Fixes applied by the review loop, one section per cycle. Re-review decides whether each one holds.

## Cycle 1

**Date**: 2026-12-18
**Checks**: 18/18 passed
**Files changed**: `scripts/check-openapi-compat.py`, `scripts/test-openapi-compat.sh`

| Finding | Severity | File | Agent | Status | Notes |
|---------|----------|------|-------|--------|-------|
| F-001 | critical | `scripts/check-openapi-compat.py` | engineering-backend-architect | fix applied | `schema()` now pairs `oneOf` and `anyOf` variants and recurses into each pair. Pairing is by `$ref` name, then by `type`, then by index. A base variant with no head counterpart is reported as removed or changed. On a synthetic spec with a nullable `oneOf [null, $ref]`, deleting a property of the referenced schema is now flagged and exits 1. An unchanged spec still exits 0. |
| F-002 | major | `scripts/test-openapi-compat.sh` | engineering-senior-developer | fix applied | Added six breaking-change mutations to the self-test, each expected to exit 1. They are method removal, parameter removal, response code removal, a type change, a property removed from AgentBody (reached only via oneOf), and a renamed AgentBody property. My first remove_param version passed falsely, because the mutation exited before writing its output file. I fixed it to a direct pop on the action-runs GET parameters. |
