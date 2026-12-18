# Runbook: agent resource budget

CI fails when the release `rmm-agent` uses noticeably more memory or CPU than the committed baseline. The check is `scripts/agent-budget.sh`, run in the `test-linux` job right after the inventory-scan end-to-end test.

## What is measured

The script starts the dev stack, builds the release agent, enrolls it and runs it on the test platform (fake DMI tree, `RMM_AGENT_TEST_PLATFORM=1`, long metric and inventory intervals so only the heartbeat runs). It measures three metrics:

| Metric | Window |
| --- | --- |
| `idle_rss_kb` | VmRSS 20 s after the first inventory arrives |
| `idle_cpu_ms` | utime+stime consumed over a 30 s idle window |
| `scan_cpu_ms` | utime+stime consumed from the forced inventory scan (`POST .../inventory-scan`) until 5 s after the new `inventory_at` appears |

Release builds ignore `RMM_AGENT_EXTRA_CA`, so the script points `SSL_CERT_FILE` at the dev CA instead. It needs docker, root or passwordless sudo, cargo, curl and python3, and takes about 3.5 minutes.

## Baseline and margins

`ci/agent-budget.json` holds the baseline values plus two margins:

- Memory limit: `idle_rss_kb * (1 + margin_pct/100)`.
- CPU limit: the larger of `baseline * (1 + cpu_margin_pct/100)` and `baseline + 200 ms`. The 200 ms floor absorbs scheduler noise, because idle and scan deltas on Linux are only 0 to 10 ms.

The script exits 1 when any metric exceeds its limit.

## Linux baseline versus the Windows target

CI runs on Linux, so the baseline is a Linux release-build measurement. It guards against regressions, not against the product target. The target is a Windows measurement: about 5.7 MB idle memory and under 0.5% CPU during a scan. It is documented, not enforced in CI. Do not compare the Linux numbers with it.

## Run it locally

```sh
RMM_HTTPS_PORT=8443 scripts/agent-budget.sh
```

Overrides:

- `RMM_BUDGET_FILE`: baseline to compare against (default `ci/agent-budget.json`). Use it to try a candidate baseline without editing the committed one.
- `RMM_BUDGET_OUT`: where to write the measurements (default `target/agent-budget.json`).

## Read the CI artifact

Each run uploads `agent-budget` (`target/agent-budget.json`), even when the check fails. It contains `clk_tck`, `agent_version` and, per metric, `measured`, `baseline`, `limit` and `ok`. A failing metric has `ok: false` and `measured` above `limit`. If the artifact is missing, the script failed before measuring (stack, enrollment or first inventory); read the job log.

## Update the baseline after an intended change

1. Run `scripts/agent-budget.sh` three times on the same machine type as CI. Use `RMM_BUDGET_FILE` to point at a permissive file if the current baseline would fail the run.
2. Take the maximum of the three `measured` values for each metric.
3. Round up: RSS to the next 256 kB, CPU to the next 10 ms (use 10 ms where the delta was 0).
4. Edit `ci/agent-budget.json` and update the `note` if the method changed.
5. Commit with the reason in the commit message (what changed in the agent and why the cost is accepted).
