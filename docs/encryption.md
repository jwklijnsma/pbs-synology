# Encryption

Backups can be encrypted on the NAS (or computer) **before** they leave it. The PBS server only ever sees ciphertext, so it can not read your data. The format is the same as `proxmox-backup-client`: AES-256-GCM, with a key file you can use for restore.

## Turn it on

=== "Synology"

    Open the **Encryption** tab, press *Create key*, then tick *Encrypt backups* and save.

=== "pbs-backup (Linux, macOS, Windows, Android)"

    ```bash
    pbs-backup key create    # asks for a passphrase (at least 5 characters)
    pbs-backup init --encrypt ...   # re-run init with the same options plus --encrypt
    ```

The key is a JSON file in the data directory. With a passphrase it is wrapped with scrypt. The passphrase can be kept in `key.passphrase` (mode 0600) or in the `PBS_ENCRYPTION_PASSWORD` environment variable, so scheduled runs do not need you.

!!! warning "Back up the key"
    **Without the key file (and its passphrase) the backups can not be restored.** Export it (`pbs-backup key export`, or *Export* in the web UI) and keep a copy somewhere other than the PBS server and the machine you back up.

## What is protected

- All chunks (file data), the pxar metadata and the catalog.
- The snapshot manifest is signed with an HMAC, so tampering on the server is detected.
- The key fingerprint is stored in each snapshot; the PBS web UI shows it.
- Chunk digests are keyed (`SHA-256(data ‖ id_key)`), so the server can not tell whether you hold a known file.

File names and sizes sit inside encrypted archives, but the snapshot's backup type, id, time and the number and size of its chunks are visible to the server.

## Deduplication

Unchanged chunks are still skipped between runs. A snapshot is only reused as a reference when it used the **same key**. After you switch encryption on or off, or change the key, the next run uploads everything once (the log says so).

## Restore

Encrypted snapshots can not be browsed in the PBS web UI. Restore from any machine with `proxmox-backup-client` and the key file:

```bash
proxmox-backup-client restore host/nas/2026-11-28T02:00:00Z photo.pxar /restore/photo \
    --repository 'backup@pbs!nas@pbs.example:backup' \
    --keyfile ./key.json
```

`pbs-backup` itself only makes backups; it does not restore.

## Other commands

| Command | |
|---|---|
| `key status` | Show whether a key exists and its fingerprint |
| `key create [--replace]` | Make a new key (a replaced key can not read older snapshots) |
| `key export` / `key import` | Move the key to another machine |
| `key passwd` | Change the passphrase without changing the key |
