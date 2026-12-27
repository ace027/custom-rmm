# Shell session recordings

## What is recorded

Each co-signed shell session writes one asciicast v2 file with the terminal
**output** and window **resizes**. Typed input is never recorded, so a password
typed at a prompt (echo off) cannot end up in a recording. Output can still
contain secrets the shell prints (`cat` of a credentials file); treat every
recording as sensitive. The session list shows who connected, when and why it
closed; only an admin can download a recording
(`GET /api/v1/shell-sessions/{session_id}/recording`, the API decrypts it).

Files are `<RMM_RECORDING_DIR>/<client_id>/<session_id>.cast.enc`, encrypted
with XChaCha20-Poly1305 using the server's recording key. The SHA-256 and size
stored on the session are those of the encrypted file. Recordings made before
encryption existed (`.cast`) are served as stored until retention deletes them.

## The key

| Variable | Meaning |
| --- | --- |
| `RMM_RECORDING_KEY_FILE` | Path to the current key: 64 hex characters (32 bytes), file mode 0600, readable by the API user (uid 10001 in the container). |
| `RMM_RECORDING_OLD_KEY_FILES` | Comma separated paths of retired keys, used only to read older recordings. |
| `RMM_RECORDING_MAX_BYTES` | Plaintext size limit per recording, default 67108864 (64 MiB). |
| `RMM_RECORDING_MIN_FREE_BYTES` | Free space the recording volume must keep, default 1073741824 (1 GiB); `0` turns the check off. |
| `RMM_RECORDING_RETENTION_DAYS` | Days a recording is kept, default 365; a daily job deletes older files and their session rows. |

Dev: `scripts/dev-up.sh` creates `deploy/dev/recording.key` once. It is
throwaway, gitignored (`deploy/dev`) and must never be used in production.

### Generate a production key

On a trusted admin host, not on the API server's shared disk:

```sh
umask 077
head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n' > recording.key
```

Mount it into the API container as a read-only secret (Docker/Kubernetes
secret, or a root-owned file chowned to uid 10001, mode 0600) and set
`RMM_RECORDING_KEY_FILE` to its path. The server refuses a key file with group
or world access.

### Back it up

**Losing the key loses every recording encrypted with it; there is no recovery.**
Store a copy in the organisation's secrets vault (or sealed offline, two
custodians), separate from the recordings and from database backups. Back up
retired keys for as long as recordings they encrypted may exist (retention
period plus slack). Restore test: start a staging API with the backed-up key
and download an old recording.

### Rotate

1. Generate a new key file as above.
2. Add the current key's path to `RMM_RECORDING_OLD_KEY_FILES` (append, comma
   separated) and point `RMM_RECORDING_KEY_FILE` at the new key.
3. Restart the API. New sessions use the new key; older recordings are found
   by the key id in their header and still download.
4. After retention has deleted every recording written under a retired key,
   remove it from `RMM_RECORDING_OLD_KEY_FILES` and destroy it (keep the vault
   copy until then). Rotate on suspected exposure, and at least yearly.

If a key id in a file matches no configured key, the download fails with an
internal error and the log says the recording cannot be decrypted: restore the
missing key from the vault.

## Limits and what to watch

- Size limit: a session whose recording reaches `RMM_RECORDING_MAX_BYTES` is
  closed with reason `recording_limit`. Raise the limit only with disk space
  in mind.
- Free space: when the recording volume has less than
  `RMM_RECORDING_MIN_FREE_BYTES` free, new shells are closed at once and running
  ones within 1 MiB of further output, with reason `recording_storage_low`.
  Recordings are never deleted to make room. Free space on the volume (whatever
  uses it), enlarge it, or lower `RMM_RECORDING_RETENTION_DAYS` and restart,
  which deletes older recordings and their session rows for good.
- `recording_unavailable`: the session was closed (or refused) because it
  could not be recorded: no `RMM_RECORDING_KEY_FILE` is configured (the API
  logs a warning at start), the key file could not be used (the API fails to
  start with the reason, usually mode other than 0600 or not 64 hex
  characters), or the recording could not be written (disk full, directory not
  writable by uid 10001). Fix the cause; no unrecorded shell is ever allowed.
- Retention: change `RMM_RECORDING_RETENTION_DAYS` and restart; files and rows
  older than the value are removed on the next daily run. This includes files left
  behind by an API that stopped in the middle of a session.
