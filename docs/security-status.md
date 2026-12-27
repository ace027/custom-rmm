# Security settings

Agents on Windows report how each device is set up: drive encryption, TPM, Secure Boot, antivirus, firewall, local administrators, Remote Desktop, SMB 1 and User Account Control. The agent only reads these; it changes nothing. Missing updates are separate, see the patch status route.

`GET /api/v1/security-status?client_id=&site_id=&cursor=&limit=` returns one row per active Windows device. It accepts Admin, Technician and Integration tokens, within their client scope.

- **Not read is not the same as off.** Each setting has a `value` or an `error`. A null `value` means that it could not be read, and `error` says why. A null `checked_at` means that the device never reported, for example because its agent is too old.
- The agent looks two minutes after it starts and then every hour. It reports when something changed, at least every six hours, and with an inventory scan.
- A report replaces the one before it. No history is kept here and no webhook fires.

## What each setting covers

| Setting | Read from | Limits |
| --- | --- | --- |
| `encryption` | BitLocker, Windows drive only | Other encryption products are not seen. `protected: false` with `state: encrypted` means that protection is suspended. On Windows Server BitLocker is an optional feature; without it the value is null and `error` says that it is probably not installed |
| `tpm` | TPM Base Services | |
| `secure_boot` | Firmware type and registry | Off on a device without UEFI |
| `antivirus` | Windows Security Center; on Windows Server, Microsoft Defender | On a server only Defender is seen (`source: defender`). If it is off, another product may still be protecting the server |
| `firewall` | Group policy, then the local setting, per network type | A setting that comes from Intune is not seen; the local one is reported. `other_products` lists other firewalls |
| `administrators` | Direct members of the local Administrators group, at most 100 | Members of nested groups are not listed. On a domain controller this is the domain's group |
| `remote_desktop` | Group policy, then the local setting | Whether the network lets connections through is not checked |
| `smb1` | The file server (SMB 1 as a server) | |
| `uac` | Registry | |
