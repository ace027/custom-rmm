# Installed programs

Agents on Windows report which programs are installed: name, version and publisher, nothing else. The agent only reads the machine's uninstall list in the registry; it changes nothing. Missing updates are separate, see the patch status route.

Both routes accept Admin, Technician and Integration tokens, within their client scope.

- `GET /api/v1/software?client_id=&cursor=&limit=` returns each different name, version and publisher of one client once, with the ids of the active devices that have it.
- `GET /api/v1/software-status?client_id=&site_id=&cursor=&limit=` returns one row per active Windows device: when its list was read, how many programs it holds, and what went wrong.

## Reading the answer

- **No list is not the same as no programs.** A null `checked_at` means that the device never reported, for example because its agent is too old. A null `programs` with an `error` means that the list could not be read. Devices without a list are missing from the `software` answer, so check both routes.
- `incomplete: true` means that some programs are missing: some entries could not be read, or the list was over 1,000 programs or 256 KiB. Such a list shows that a program is there, never that it is not.
- Not seen at all: programs installed for one user only, Microsoft Store apps, and portable programs.

## When it is sent

The agent looks three minutes after it starts, then every six hours and with an inventory scan. It reports when the list changed, once after each start, and once a week. A report replaces the one before it. No history is kept and no webhook fires.

A list of outdated programs is useful to an attacker. It is not written to logs; do not show it in a client portal.

## For the PSA's rule tests

The PSA tests its rules for weak programs on real installs. Its Windows job uses the action `.github/actions/list-programs`, which builds this same reader from this repository. The job names the action by commit, so a change to the reader reaches the PSA only when the PSA moves to a newer commit.
