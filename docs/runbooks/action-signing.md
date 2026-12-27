# Runbook: write, sign and publish a catalog action

An action is written as an unsigned draft, signed on an admin's own computer with a YubiKey, and uploaded. No server holds the signing key, and a draft cannot run on any device.

For the fixes that ship in `catalog/`, use the [release guide](sign-one-click-fixes.md#with-the-script) instead. This page is for actions you write yourself.

You need the `RMM.Admin` role, `rmm-sign` built from a reviewed commit, and a YubiKey certified for the `catalog` role (`yubikey-setup.md`).

## Once per computer: pin the root keys

```sh
rmm-sign pin --roots <root public_key hex> --root-threshold 1 --out trust.json
```

Take the root key from the key register, not from the server. `review` checks everything the server sends against this file. It also records the newest trust manifest seen there, so keep the file.

## Write and submit

These are API calls under `/api/v1/catalog`; the PSA page makes them for you.

| Step | Call |
| --- | --- |
| See the available blocks and limits | `GET /blocks` |
| Start from an existing action | `GET /{content_id}` |
| Create a draft | `POST /drafts` with `{"definition": {...}}` |
| Save it | `PUT /drafts/{id}` with `{"definition": {...}, "revision": n}` |
| Check it | `POST /drafts/{id}/validate` |
| Submit it | `POST /drafts/{id}/submit` with `{"revision": n}` |
| Download the signing request | `GET /drafts/{id}/signing-request` |

Every new action must set `platforms` (`windows`, `linux`, `macos`) and a `min_agent_version` of at least `0.2.0`, the first agent release that checks platforms. Actions signed before this have no list and keep running everywhere they ran before; `review` warns when the list is missing.

Fill in `description` too: up to 1,000 bytes of plain text that tells a technician what the action stops, deletes or resets. It is part of what you sign, and `review` warns when it is missing.

An action that runs PowerShell has extra rules: see [action-scripts.md](action-scripts.md).

Submitting assigns the next version number and freezes the content. Only one draft per action can be submitted at a time. `withdraw` or `reject` makes a submitted draft editable again.

## Sign

```sh
rmm-sign review --request request.json --trust trust.json --backend card \
  --expect-key-id <key_id> --out action.env
```

Read the **full action** before typing `yes`. The diff below it is only a help, because the server chooses the version it compares with. Text such as `«U+202E»` stands for a character that is not plain ASCII, including invisible ones.

| Message | What to do |
| --- | --- |
| `trust manifest not accepted` | The server sent an expired, older or wrongly signed manifest. Find out why before signing. |
| `no diff, the earlier version in the request was refused` | The earlier version is not genuine. Treat it as a warning about the server. |
| `would not be accepted for the catalog` | This key is not certified for the `catalog` role. Nothing was written. |

## Publish

Upload `action.env` with `PUT /api/v1/catalog` (on the PSA catalog page: "Signed definition file"). The draft becomes `published`.

A 409 means that version already exists with different content. Withdraw the draft, submit it again and sign the new request.

## Stop a bad action

Deleting is not enough, because the signature stays valid. Publish a signed revocation list that names its content id (`release.md`).
