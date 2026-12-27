# Installed programs: design

The agent sends the list of programs installed on a Windows device. The PSA compares it with free public lists of weaknesses that attackers are known to use. The agent only reads, and nothing about a client leaves our servers.

Order: after patching's Windows Update agent part, before winget and scripts. Migration 0025, to be confirmed when the slot opens.

## What we already have

| Source | What it knows | Why it is not enough |
| --- | --- | --- |
| Inventory | OS, hardware, volumes | No programs |
| Patching, winget | Updates that are *missing*, for programs winget knows | Not what is installed, nothing for other programs, and the agent part is not built |
| Live tools, registry | A technician can open the uninstall key of one device | On demand only, nothing is stored |

So this is a new collection. It repeats no scan that already runs.

## What the agent reads

`HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall`, in the 64-bit and 32-bit views. It never uses `Win32_Product`, which can start a repair of every MSI package.

- **Kept:** program name, version, publisher. Nothing else: no install date, folder, command line, licence data or user.
- **Skipped:** entries without a name, entries marked `SystemComponent`, and updates that belong to another entry (`ParentKeyName`).
- Duplicates are removed and the list is sorted, so only a real change looks like one.

**Not seen in the first version:** programs installed for one user only, Store apps, and portable programs. Reading them for one user means opening that person's registry, and the list would change at every sign-in. Patching has the same limit. The page must say this.

## Limits

| Limit | Value |
| --- | --- |
| Programs per device | 1,000; more sets `incomplete` |
| Name, version, publisher | 256, 64 and 128 characters, control characters removed |
| Whole list | 256 KiB; more is cut and sets `incomplete` |

`incomplete` is also set when some entries could not be read.

An incomplete list can prove that a program is there, never that it is not.

## When it is sent

New telemetry kind `soft`. The agent looks 3 minutes after start, then every 6 hours and with an inventory scan on request. It sends:

- when the list changed, or could no longer be read (with the reason)
- once after each start of the agent
- once a week, so that a server restored from a backup catches up

Between reports the last list stands for as long as the device checks in. An older server drops the new kind, so the server is deployed first, as with `sec`.

## Server

- Migration: `tenant.device_software`, one row per device: `device_id`, `client_id`, `checked_at`, `programs` (jsonb, null when it could not be read), `error`, `incomplete`. Row level security like `device_security`. An older report never replaces a newer one.
- `GET /api/v1/software?client_id=`: each different name, version and publisher once, with the ids of the devices that have it. Paged. A client's PCs mostly share programs, so this is far smaller than a list per device.
- `GET /api/v1/software-status?client_id=`: per active Windows device, when the list was read, the error, and whether some programs are missing. A null time means never.
- Both take the roles and client scope of `security-status`. No webhook.

A list of outdated programs helps an attacker, so it stays out of logs and of the client portal.

## Tests

- Windows CI: the real list is read, holds at least one program and stays inside the limits.
- Unit: hidden entries, duplicates, order, cutting, odd characters.
- Server: another client's token sees nothing; an old report loses; never, failed and cut lists differ in the answer.
- `scripts/agent-budget.sh` stays inside its limits.

## The PSA side

It is planned in the PSA repository, `docs/VCISO_PLAN.md` section 6.5: public lists, reviewed rules, and findings.
