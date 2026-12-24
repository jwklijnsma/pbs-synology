# PBS Agent for Synology

**Back up Synology shared folders to a Proxmox Backup Server** on a schedule, configured
from a DSM web UI. A native Rust implementation of the PBS backup protocol, as a DSM
package — no `proxmox-backup-client`, Docker or Debian chroot.

<div class="grid cards" markdown>

-   :material-package-down: **[Install](install.md)**

    The right `.spk` for your NAS from Package Center.

-   :material-cog: **[Set up](setup.md)**

    Server, fingerprint, folders and schedule in the DSM UI.

-   :material-camera-burst: **[Btrfs snapshots](snapshots.md)**

    Consistent point-in-time copies, like VSS on Windows.

-   :material-backup-restore: **[Restore](restore.md)**

    Single files in the PBS web UI, or whole folders.

</div>

## How it works

```mermaid
flowchart LR
  subgraph nas[Synology NAS]
    ui[DSM web UI<br>settings, schedule, Back up now] --> agent[PBS agent<br>static Rust binary]
    folders[(Shared folders)] -- "Btrfs snapshot as root,<br>otherwise the live files" --> agent
  end
  agent -- "PBS backup protocol<br>only new chunks, optional encryption" --> pbs[(Proxmox Backup Server<br>one snapshot per run)]
  pbs --> restore[Browse and restore single files<br>in the PBS web UI]
  other[pbs-backup on Linux, macOS,<br>Windows and Android] -- "same engine" --> pbs
```

## Features

| Feature | What you get |
|---|---|
| **Native PBS protocol** | `host/<nas>/<time>` snapshots, one `.pxar` per folder, plus a catalog |
| **Incremental and deduplicated** | Chunks already in the previous snapshot are not uploaded again |
| **Btrfs snapshots** | Consistent copies when running as root |
| **Unix metadata** | Owner, group, mode, mtime and symlinks; Synology junk skipped |
| **DSM integration** | Status, *Back up now*, *Test connection*, folder picker, schedule, snapshots, log |
| **Static binaries** | Every Synology CPU family, DSM 6 and DSM 7 |

| CPU family | Package | Example models |
|---|---|---|
| Annapurna Labs Alpine, Marvell Armada | `armv7` | **DS1515**, DS715, DS2015xs, DS215+, DS416 |
| Intel / AMD | `x86_64` | **DS1515+**, DS415+, DS918+, DS920+, RS820+ |
| Intel Atom CE5335 (evansport) | `i686` | DS214play, DS415play |
| Realtek RTD1296/1619B, Armada 37xx | `armv8` | DS118, DS218, DS220j, DS223 |
