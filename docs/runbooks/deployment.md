# Production servers

One script installs the RMM, the PSA, or both on a fresh Ubuntu 24.04 server. After that the server backs itself up and installs new releases at night, and undoes a release that does not work. The code is in [`server-kit/`](../../server-kit/).

`deploy/compose.yaml` is for development only. Never run it in production.

Use one server for each app, so that a break-in on one does not open the other.

## What stays with a person

| Step | Why |
| --- | --- |
| Pointing the web address at the server | It is your domain |
| The root key and the YubiKeys ([root-ceremony.md](root-ceremony.md)) | They control every client PC, so no server holds them |
| Saving the backup key and the recovery file | A server that can open its own backups protects them less |
| Starting a release | It decides what reaches client data |

## Before you start

- An Ubuntu 24.04 server (64-bit Intel or AMD) with 4 GB of memory for the RMM, and 60 GB of disk or more.
- One of these ways in, which the setup asks about. You can switch later with `sudo mspctl tunnel on` or `off`.
  - **Cloudflare tunnel:** your domain is managed at Cloudflare (the free plan is enough). No port has to be open, on your own hardware or in Azure.
  - **Ports:** a DNS name that points at the server, and ports 80 and 443 reachable from the internet. The certificate needs both, and client PCs connect to 443.
- The Microsoft sign-in apps. As an Entra administrator, open [Azure Cloud Shell](https://shell.azure.com) (Bash) and run:

  ```sh
  curl -fsSLO https://github.com/ace027/custom-rmm/releases/latest/download/microsoft-setup.py
  python3 microsoft-setup.py
  ```

  It creates three apps for production, gives you the RMM's admin role, and prints one line for each server to paste during the setup. The servers never get your administrator rights. [entra-setup.md](entra-setup.md) says what the apps are, and how to make them by hand.

## Install

```sh
curl -fsSLO https://github.com/ace027/custom-rmm/releases/latest/download/install.sh
sudo bash install.sh
```

It asks a few questions, makes every password and key itself, and starts the app. On a new RMM server it stops once in the middle:

1. It makes the server's command key and shows its **public** key and key id. Both go into the first trust manifest. `sudo mspctl show rmm` shows them again.
2. Do the root key ceremony. It gives you the root **public** key.
3. Run `sudo mspctl setup rmm` and paste that key. The server starts.
4. Publish the manifest.

If you leave out an optional answer, set it later with `sudo mspctl set rmm NAME`. That also changes `RMM_BULK_DEVICE_CAP` and `RMM_RECORDING_RETENTION_DAYS`, which it does not ask about.

For an install without anyone present, put the answers in a JSON file and use `sudo bash install.sh --answers file.json`. The names are those in `app.json`, plus `apps`, `rmm_host`, `psa_host`, `timezone`, `access` (`tunnel` or `ports`), `cloudflare_token`, `alert_url`, `offsite` and `backup_recipient` (the public half of a key made with `age-keygen` somewhere else). The file can hold secrets: make it readable by root only (`sudo chmod 600`), and delete it after the install.

Set `RMM_WEBAUTHN_AAGUIDS` and put the maker's attestation root in `/etc/msp/rmm/webauthn-root.pem` before technicians register security keys. Until then registration is off.

### On Azure

In [Azure Cloud Shell](https://shell.azure.com) (Bash), as Owner of the subscription:

```sh
curl -fsSLO https://github.com/ace027/custom-rmm/releases/latest/download/azure-setup.sh
bash azure-setup.sh create rmm     # and once more with psa
```

**This costs money every month.** The script shows the server's list price and creates nothing until you type `create`. Then it makes the server and starts the installer on it.

- Nothing can connect to the server except on 80 and 443, or not at all with a tunnel. SSH is open only for your session: `bash azure-setup.sh ssh rmm` opens it for your address and closes it when you leave.
- Backups are also copied to a storage account. The server can add to it but not delete, and replaced versions are kept for 30 days. Backups there are deleted after 90 days.
- **If it stops halfway,** the server may exist already and cost money. The script says so. Run the same `create` line again to carry on, or remove everything.
- Cloud Shell forgets its files when it has no storage. Then download the script again with the first line above; `ssh` gives the server a new key.
- If the window is cut off while SSH is open, run `bash azure-setup.sh close rmm`. The script says "SSH is closed" only after checking.
- To remove everything: `az group delete -n msp-rmm`. That deletes the backups too.

## Cloudflare tunnel

The server connects out to Cloudflare, and Cloudflare passes visitors on through that connection. The setup asks for an API token, makes the tunnel and points your addresses at it. An address that is in use is replaced only after you confirm it.

- **Cloudflare decrypts the traffic.** It could read PSA pages and remote sessions. It cannot make agents do anything, because they accept only what your keys signed.
- **The Cloudflare account becomes a way in.** Whoever controls it can send your addresses elsewhere. Protect it with a passkey or security key.
- The API token is used once and not kept. The tunnel's own key is in `/etc/msp/tunnel-token`; it can only run this tunnel.
- One upload can be at most 100 MB on the free plan, which is enough for the agent program and for attachments.
- If you set the server up behind a strict firewall, let it connect out to port 7844.

## Release

Actions > **Release server** > Run workflow. It builds the image, tests an install, an update, a broken update and a restore with it, signs it and publishes it. Servers install it the next night. `sudo mspctl update` installs it at once.

To ask for a second look before publishing, add yourself as a required reviewer under Settings > Environments > production.

### The agent

1. Once: put the public key of the offline root key in the repository variable `RMM_ROOT_PUBKEYS` (Settings > Secrets and variables > Actions > Variables).
2. Actions > **Build agent** > Run workflow, with the new version.
3. Download the `agent` file from the finished run and check where it came from: `gh attestation verify rmm-agent.exe --repo ace027/custom-rmm`, and the same for the MSI.
4. Sign and publish it with the release YubiKey (`release.md`). Nothing reaches a PC before that.

## What an update does

1. **Checks** that the release was signed by this repository's release workflow on `main`, is newer than the running one, and was not undone here before. Every file must match the signed list.
2. **Prepares** while the app still runs: loads images, makes new settings. It stops here if a setting needs an answer or the disk is too full.
3. **Stops** the app and copies the database (and the RMM's message queue).
4. **Tests** the new release while nobody can reach it and it sends nothing out.
5. **Opens** it. From this moment nothing is undone automatically, because that would lose what people did since.

If step 3 or 4 fails, the old release comes back with the copied data, and that release is not tried again. If the power goes out before step 5, the server does the same when it starts; during step 5, it finishes opening the new release. Agents keep their data while the server is away and send it afterwards.

To go back after step 5: `sudo mspctl undo rmm`. **This loses everything since the update.** The copy is kept for seven days. There is only one, so a later update attempt or a restore replaces it, and `undo` then refuses.

## Every night

| Time | What |
| --- | --- |
| 01:00 | Backup |
| 02:30 | New release, if there is one. The kit updates itself first |
| 04:30 | Restart, only if an Ubuntu security update needs it |

Images from others (PostgreSQL, NATS, nginx, Caddy) are pinned and change only with a release, so release now and then even if nothing else changed.

`sudo mspctl status` shows what runs. Set `alert_url` during the install to hear about a failed backup or update, or an agent release that paused itself; without it, look at `journalctl -u msp-update -u msp-backup -u msp-watch`.

## Backups

They are in `/var/backups/msp/<app>`, encrypted, for 14 days: the database, and the RMM's artifacts and recordings. The server has only the public half of the key.

**A backup on the same disk is lost with it.** Give a second place during the install: an [rclone](https://rclone.org/docs/) remote, which you set up once with `sudo rclone config`. Use an account that can add files but not delete them.

`/var/backups/msp/recovery` holds the server's settings and keys, encrypted with the same key. It is never copied to the second place, so one stolen account does not get both. Save it in your password manager, again after each change of settings.

### Restore

Copy the backup key to the server for this, and delete it afterwards.

```sh
sudo mspctl restore rmm 20270131T083000Z --key /root/backup.key
```

If it fails, the database and the RMM's message queue from before come back. Artifacts and recordings that were already unpacked from the backup stay.

On a new server, bring back the settings first, or the old recordings and stored secrets stay unreadable:

```sh
sudo bash install.sh            # stop it with Ctrl+C at the first question
sudo age -d -i /root/backup.key recovery-<...>.tar.age | sudo tar -x -C /etc
sudo mspctl setup rmm
sudo cp <backup files> /var/backups/msp/rmm/
sudo mspctl restore rmm <time> --key /root/backup.key
```

Try this once on a spare server before you rely on it.

## Good to know

- Only ports 22, 80 and 443 are open, and with a tunnel only 22. SSH stays as you set it up; use keys, not passwords.
- PostgreSQL and NATS cannot be reached from outside, and only `api` and `notify` can connect out (`scripts/check-egress.sh`).
- The server refuses to start with a development shortcut switched on. The reason is in `sudo docker compose -p rmm logs api`.
- Whoever can change `main` and start a workflow can release a server. That does not let them run anything on client PCs: agents accept only what the root key and the YubiKeys signed.
