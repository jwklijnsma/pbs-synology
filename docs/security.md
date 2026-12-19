# Security

- The web UI is only for DSM **administrators**. Each request carries the caller's DSM session and CSRF token. The daemon checks them with DSM's `authenticate.cgi` and the `administrators` group.
- The token secret is stored outside `config.toml` in a 0600 file. It is never sent back to the browser.
- Use a token that only has `DatastoreBackup`. Then a compromised NAS cannot delete its own backups.
- Optional **client-side encryption** (AES-256-GCM, compatible with `proxmox-backup-client`). Keep a copy of the key file: see [Encryption](encryption.md).
