# Set up

## 1. On the Proxmox Backup Server

```bash
proxmox-backup-manager user create synology@pbs
proxmox-backup-manager user generate-token synology@pbs nas     # note the secret
proxmox-backup-manager acl update /datastore/backup DatastoreBackup --auth-id synology@pbs
proxmox-backup-manager acl update /datastore/backup DatastoreBackup --auth-id 'synology@pbs!nas'
```

`DatastoreBackup` is enough. The agent never deletes snapshots, so configure a **prune job** on the datastore for retention.

## 2. Give the agent read access (DSM 7)

On DSM 7, the package runs as its own system user, **PBSAgent**. For each shared folder you want to back up, go to **Control Panel › Shared Folder › Edit › Permissions**, choose *System internal user*, and give **PBSAgent** *Read only* access. The *Folders* tab marks folders the agent cannot read.

On DSM 6, the package runs as root and can read everything.

## 3. In DSM

Open **PBS Agent** from the main menu.

- **Server**: host, datastore, optional namespace, token ID (`synology@pbs!nas`) and secret. Click **Fetch from server** to pin the certificate fingerprint, then **Test connection**.
- **Folders**: pick shared folders or type paths such as `/volume1/photo/2024`. Each one becomes an archive.
- **Schedule**: daily, weekly, or every N hours, with optional catch-up after the NAS was off.
