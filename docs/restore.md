# Restore

- **Single files and folders**: in the PBS web UI, go to *Datastore › Content › (snapshot) › File Restore*.
- **Whole archives**, from any Linux machine:

  ```bash
  proxmox-backup-client restore host/nas/2026-11-28T02:00:00Z photo.pxar /restore/photo \
      --repository 'synology@pbs!nas@pbs.lan:backup'
  ```
