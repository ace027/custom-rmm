# Checklist: sign the one-click fixes

For Dyllan. Nothing here has been done for you: no production key was used and no release was published. What each fix does is in [one-click-fixes.md](../one-click-fixes.md).

## With the script

On a Windows PC, make a fresh clone of `main` and double-click `scripts\release-guide.cmd`. It covers this whole page, and every later release. It checks what is already done, so you can close it and start it again at any time.

Have ready:

- the addresses of the RMM and the PSA, both on their newest version, and your RMM admin account
- your GitHub account that owns the RMM repository
- the tenant id and the "RMM API" application id from Entra (asked once)
- your YubiKey and its PIN
- only when the manifest has to change: the offline computer, the stick with the root key, its passphrase, and an empty USB stick
- only when the installer changed: a throwaway Windows 10 VM and a Windows 11 VM
- a test PC that has been used for a while

| You do | The script does |
| --- | --- |
| Say yes to installing missing programs | Installs them, builds the signing tool here and the agent on GitHub, and checks where the agent came from |
| Say which optional fixes you want | Works out what is not signed yet |
| Take the USB stick to the offline computer, double-click `SIGN.cmd`, enter the passphrase, read the changes, type `yes`. The first time, also write down the root public key it shows | Drafts the manifest from the current one, checks the result, publishes it |
| Paste the webhook secret in the PSA (only for patching) | Makes the new webhook, removes the old one |
| Copy a folder into each VM and double-click `CHECK.cmd` | Runs every installer check there |
| Read the list, type `yes`, enter the PIN once, touch the key once per item | Signs, checks and uploads the agent, the fixes, the revocation list and the technician list |
| Type `publish` | Publishes the agent. Active PCs install it by themselves |
| Look at the test PC and answer the questions | Runs each fix there, `show only` first |

It does not trust the server: it checks the signature of everything it gets, and refuses anything older than what this PC has seen. If it stops for that, sign nothing until you know why. After restoring the server from a backup it is expected: publish the `-newest.env` file that the message names, as in [release.md](release.md).

What it keeps: drafts, signed files and notes in `rmm-release` in your user folder. It never saves a PIN or passphrase, and it refuses a USB stick that holds the root key. If you weren't signed in to GitHub, it signs you in for the build, and GitHub's tool keeps that sign-in on the PC until the guide signs out right after the build. If you close the window before that and don't start the guide again, run `gh auth logout`. The Azure CLI keeps its own sign-in; `az logout` ends it.

If it says that consent is missing when it signs you in: in Entra, open the "RMM API" app registration, "Expose an API", add the client application `04b07795-8ddb-461a-9bbe-02f9e1bf7b46` (Azure CLI) and tick `access_as_user`. This lets the Azure CLI ask for a token as you. You can remove it afterwards.

For a Linux offline computer, build `rmm-sign` on Linux and start the guide with `-LinuxSigner <file>`. The agent comes from the "Build agent" workflow: the guide sets the repository variable `RMM_ROOT_PUBKEYS` to your root public key, starts the workflow, waits, downloads, and has GitHub vouch for each file before it uses it. With `-BuildDir <folder>` it takes a download of that workflow that you already have, built from the newest `main`. With `-BuildHere` it builds the agent on this PC, which needs the .NET SDK and WiX and has nobody to vouch for it.

It does not do more than one root signature (`root_threshold` above 1), and it leaves trying out patching to [patching.md](../patching.md#try-it-on-one-test-pc-first).

## By hand

The same steps without the script. Do them in this order. One trip to the offline key covers fixes, scripts and patching.

**1. Servers**

- [ ] The RMM server is deployed from the commit you will build the agent from.
- [ ] The PSA is deployed from its latest `main`. It shows a script's text before a run and has the upload page.
- [ ] Only for patching: in the RMM, delete the webhook to the PSA and create it again with every event type that the PSA's `docs/INTEGRATIONS.md` lists ("Webhook from the custom RMM"), `patch_run.finished` included. Save its **new secret** in the PSA's RMM integration. Without this, failed installs open no tickets.
- [ ] The PSA refuses a manager who tries to run a script action.

**2. Trust manifest, with the offline root key** ([root-ceremony.md](root-ceremony.md))

- [ ] Get the manifest that is in use now, with an admin token in `ADMIN`:

  ```sh
  curl -sS -f -H "Authorization: Bearer $ADMIN" -o manifest-current.env \
    https://rmm.example.com/api/v1/trust/manifest
  rmm-sign verify --roots <root public_key hex> --root-threshold 1 manifest-current.env
  ```

  **If the server answers 404,** it has no manifest yet: do all of [root-ceremony.md](root-ceremony.md) with the `capability_ceiling` below, publish it, and go on with step 3.
- [ ] Copy the JSON that `verify` prints into `manifest.json`. Do not start from an empty one: a key or role you leave out stops working.
- [ ] Change only these: a higher `seq`, new `issued_at` and `expires_at`, and `"capability_ceiling": ["service", "files.write", "patch", "script"]`. If the current list has anything else, keep that too.
- [ ] Sign with `--prev manifest-current.env`. The diff shows only those four changes. Every key and role is still there, `release` and `catalog` included.
- [ ] Publish it: `PUT /api/v1/trust/manifest`, with the same `curl` as in [release.md](release.md).

Leave out `script` or `patch` if you do not want scripts or patching. Adding one later takes another trip.

**3. Agent 0.3.0**

- [ ] [Check the installer on Windows 10 and 11](release.md#check-the-installer-on-windows-10-and-11). If a step fails, stop here.
- [ ] Build it as `0.3.0`, sign it and publish it ([release.md](release.md)).
- [ ] PCs that already have the agent: also install the new MSI. A release replaces only the agent program, not the installer's folder fix, the watchdog or the session helper.

**4. Actions** (below). Disk cleanup needs `files.write`; the DNS, app, policy and Windows Update fixes need `script`.

**For each action, with your everyday YubiKey**

From a clean checkout of `main`. `rmm-sign` prints a script as one long line, so read it in `catalog/scripts/` first. The first command proves that the definitions hold exactly those files.

```sh
cargo run -p xtask -- catalog --check
rmm-sign sign --type definition --in catalog/<fix>.json --backend card \
  --expect-key-id <key_id> --out <fix>.env
```

Read what it prints, type `yes`, touch the key. Then upload `<fix>.env` in the PSA: RMM, Action catalog, "Signed definition file".

- [ ] `service.restart`: check that it says `"version": 2`. Never sign version 1, which has no description.
- [ ] `network.refresh`
- [ ] `apps.close-hung`
- [ ] `device.policy-sync`
- [ ] `windows-update.reset`
- [ ] `maintenance.disk-cleanup`
- [ ] `patching.install`, only if you want patching. No schedule starts by itself; see [patching.md](../patching.md#turning-it-on)
- [ ] `maintenance.recycle-bin` (**optional**: it permanently deletes files that people have thrown away)

Skip an action you do not want. An unsigned one cannot run anywhere.

**Try each on one test PC before any client**

No automated test covers the Intune sync, a domain, closing a real app in someone's session, or cleaning a PC that has been used. Do not skip those.

- [ ] Fixes with a `mode`: run `show only` first and read the result, then run it for real.
- [ ] `device.policy-sync` on a PC that is enrolled in Intune: the last check-in time in Intune changes.
- [ ] `device.policy-sync` on a PC that is joined to a domain, at the office or on VPN: a changed computer policy arrives.
- [ ] Patching: the list in [patching.md](../patching.md#try-it-on-one-test-pc-first).
- [ ] `apps.close-hung` on a real app, such as Outlook or Chrome, in the session of someone who is signed in: only that app closes, all of it.
- [ ] `maintenance.disk-cleanup` on a PC that has really been used: `show only` gives believable numbers. After `delete`, documents and downloads are still there, and the browsers are still signed in and have their saved passwords.
- [ ] `maintenance.recycle-bin`, if you signed it, on the same PC: items thrown away less than 30 days ago are still in the bin and can be restored.
- [ ] `windows-update.reset`: afterwards, checking for updates in Settings works.

To stop a fix later, revoke it: "Stop a bad action" in [action-signing.md](action-signing.md).
