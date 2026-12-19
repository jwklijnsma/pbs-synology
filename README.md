# PBS Agent for Synology

Back up Synology shared folders to a **Proxmox Backup Server** on a schedule, configured from a DSM web UI.

This is the Synology version of [voltpods/Windows-Agent-for-PBS](https://github.com/voltpods/Windows-Agent-for-PBS). It uses the same native Rust implementation of the PBS backup protocol and runs as a DSM package. It needs no `proxmox-backup-client`, Docker or Debian chroot.

- **Native PBS protocol.** It writes `host/<nas>/<time>` snapshots with one `.pxar` archive per folder, plus a catalog. You can browse and restore single files in the PBS web UI.
- **Incremental and deduplicated.** Chunks that are already in the previous snapshot are not uploaded again.
- **Btrfs snapshots** (when running as root) give a consistent point-in-time copy, like VSS on Windows. Without root, the agent reads the live files.
- **Unix metadata.** The archives store owner, group, mode, mtime and symlinks. Synology junk is skipped: `@eaDir`, `#recycle`, `#snapshot`, `.DS_Store`, and similar.
- **DSM integration.** A Package Center package with a web UI for admins: status, *Back up now*, server settings with *Test connection* and *Fetch fingerprint*, a folder picker, the schedule, snapshots and the log.
- **Static binaries** for every Synology CPU family. No dependencies on the NAS.
- **Client-side encryption** (AES-256-GCM, key file compatible with `proxmox-backup-client`). See [Encryption](#encryption).
- **`pbs-backup`: the same engine for Linux, macOS, Windows and Android**, on every common CPU. See [Other platforms](#other-platforms-pbs-backup).

| CPU family | Package | Example models |
|---|---|---|
| Annapurna Labs Alpine (AL-212/314/514), Marvell Armada | `armv7` | **DS1515**, DS715, DS2015xs, DS215+, DS416, DS1517, DS1817 |
| Intel Atom / Celeron / Pentium / Xeon, AMD | `x86_64` | **DS1515+** (Atom C2538), DS415+, DS918+, DS920+, RS820+ |
| Intel Atom CE5335 (evansport) | `i686` | DS214play, DS415play |
| Realtek RTD1296/1619B, Armada 37xx | `armv8` | DS118, DS218, DS220j, DS223 |

There are builds for DSM 6.x (`dsm6`) and DSM 7.x (`dsm7`).

## Install

### Option A: Package Center source (gets updates)

1. **Package Center › Settings › General**: set *Trust Level* to **Any publisher**.
2. **Package Center › Settings › Package Sources › Add**. Use the URL for your DSM version and CPU:

   | | DSM 7 | DSM 6 |
   |---|---|---|
   | armv7 (DS1515) | `https://jwklijnsma.github.io/pbs-synology/dsm7/armv7/` | `https://jwklijnsma.github.io/pbs-synology/dsm6/armv7/` |
   | x86_64 (DS1515+) | `https://jwklijnsma.github.io/pbs-synology/dsm7/x86_64/` | `https://jwklijnsma.github.io/pbs-synology/dsm6/x86_64/` |
   | i686 | `https://jwklijnsma.github.io/pbs-synology/dsm7/i686/` | `https://jwklijnsma.github.io/pbs-synology/dsm6/i686/` |
   | armv8 | `https://jwklijnsma.github.io/pbs-synology/dsm7/armv8/` | `https://jwklijnsma.github.io/pbs-synology/dsm6/armv8/` |

3. Install **PBS Agent** from the *Community* tab.

### Option B: Manual install

Download the `.spk` from [Releases](https://github.com/jwklijnsma/pbs-synology/releases), for example `PBSAgent-armv7-0.1.0-12-dsm7.spk` for a DS1515 on DSM 7. Then use **Package Center › Manual Install**.

## Set up

### 1. On the Proxmox Backup Server

```bash
proxmox-backup-manager user create synology@pbs
proxmox-backup-manager user generate-token synology@pbs nas     # note the secret
proxmox-backup-manager acl update /datastore/backup DatastoreBackup --auth-id synology@pbs
proxmox-backup-manager acl update /datastore/backup DatastoreBackup --auth-id 'synology@pbs!nas'
```

`DatastoreBackup` is enough. The agent never deletes snapshots, so configure a **prune job** on the datastore for retention.

### 2. Give the agent read access (DSM 7)

On DSM 7, the package runs as its own system user, **PBSAgent**. For each shared folder you want to back up, go to **Control Panel › Shared Folder › Edit › Permissions**, choose *System internal user*, and give **PBSAgent** *Read only* access. The *Folders* tab marks folders the agent cannot read.

On DSM 6, the package runs as root and can read everything.

### 3. In DSM

Open **PBS Agent** from the main menu.

- **Server**: host, datastore, optional namespace, token ID (`synology@pbs!nas`) and secret. Click **Fetch from server** to pin the certificate fingerprint, then **Test connection**.
- **Folders**: pick shared folders or type paths such as `/volume1/photo/2024`. Each one becomes an archive.
- **Schedule**: daily, weekly, or every N hours, with optional catch-up after the NAS was off.

## Btrfs snapshots and root (DSM 7)

Snapshots need root. On DSM 6 they work out of the box. On DSM 7, third-party packages cannot request root. If you accept that, you can switch the package to root by hand. Package updates undo this change.

```bash
sudo sed -i 's/"run-as": "package"/"run-as": "root"/' /var/packages/PBSAgent/conf/privilege
sudo synopkg restart PBSAgent
```

The overview then shows `running as root`, and backups read from `/volumeN/@pbsagent-snapshots/<share>-<time>`. That snapshot is deleted again after the run. If the share is on ext4, the agent falls back to live files.

## Command line

The package links `pbs-agent` into `/usr/local/bin`:

```
sudo pbs-agent status        # daemon status and recent runs
sudo pbs-agent run-now       # start a backup in the daemon
sudo pbs-agent backup        # run one backup in the foreground, with progress
sudo pbs-agent test          # test the server connection
sudo pbs-agent shares        # shared folders and whether the agent can read them
pbs-agent fingerprint pbs.lan 8007
```

Files are in `/var/packages/PBSAgent/var` on DSM 7 and `/var/packages/PBSAgent/etc` on DSM 6:
- `config.toml`
- `token.secret` (mode 0600)
- `state.json`
- `logs/agent.YYYY-MM-DD.log` (kept 14 days)

## Encryption

Backups can be encrypted on the NAS, so the PBS server only sees ciphertext. The format is the same as `proxmox-backup-client` (AES-256-GCM, keyed chunk digests, HMAC-signed manifest).

- **DSM**: open the **Encryption** tab, press *Create key*, tick *Encrypt backups* and save.
- **CLI**: `pbs-agent key create`, then enable it in the web UI. Also `key status|export|import|passwd`.
- A passphrase is optional. For unattended runs keep it in `key.passphrase` (mode 0600) or in `PBS_ENCRYPTION_PASSWORD`.
- **Back up the key file.** Without it the backups can not be restored.
- Encrypted snapshots can not be browsed in the PBS web UI. Restore with `proxmox-backup-client restore ... --keyfile key.json`.
- Turning encryption on, off or changing the key uploads everything once, because chunks are only reused from snapshots made with the same key.

## Other platforms: pbs-backup

`pbs-backup` is the same engine as a command line program for computers and other servers. Download it from the [releases](https://github.com/jwklijnsma/pbs-synology/releases):

| OS | CPU |
|---|---|
| Linux | amd64, arm64, armv7, armv6, 386; riscv64, ppc64le, s390x, loong64 (experimental) |
| macOS | arm64, amd64, universal |
| Windows | amd64, arm64, 386 |
| Android (Termux or `adb`, no app) | arm64, armv7, x86_64, x86 |

```bash
pbs-backup init --host pbs.example --datastore backup --auth-id 'backup@pbs!laptop' \
    --source ~/Documents --schedule daily@02:00 --encrypt --pin-fingerprint
pbs-backup test      # check the connection
pbs-backup backup    # one backup now
pbs-backup run       # stay running and follow the schedule
```

It makes backups only; restore with `proxmox-backup-client`. Scheduling per OS (systemd, launchd, Task Scheduler, Termux) is in the docs.

## Restore

- **Single files and folders**: in the PBS web UI, go to *Datastore › Content › (snapshot) › File Restore*.
- **Whole archives**, from any Linux machine:

  ```bash
  proxmox-backup-client restore host/nas/2026-11-28T02:00:00Z photo.pxar /restore/photo \
      --repository 'synology@pbs!nas@pbs.lan:backup'
  ```

## Security

- The web UI is only for DSM **administrators**. Each request carries the caller's DSM session and CSRF token. The daemon checks them with DSM's `authenticate.cgi` and the `administrators` group.
- The token secret is stored outside `config.toml` in a 0600 file. It is never sent back to the browser.
- Use a token that only has `DatastoreBackup`. Then a compromised NAS cannot delete its own backups.
- Backups can be encrypted before they leave the NAS: see [Encryption](#encryption).

## Building

```bash
cargo test --workspace
pip install ziglang cargo-zigbuild
rustup target add armv7-unknown-linux-musleabihf
cargo zigbuild --release --target armv7-unknown-linux-musleabihf -p pbs-agent
tools/build-spk.sh armv7 7 target/armv7-unknown-linux-musleabihf/release/pbs-agent dist
```

CI (`.github/workflows/build.yml`) builds all four architectures for DSM 6 and DSM 7 on every push. A release (`release.yml`, started by `auto-release.yml` or by hand) tags `main`, builds the packages for that tag, attaches them to the GitHub release, and republishes GitHub Pages: the docs plus the Package Center source of the latest release. Under *Settings › Pages*, set *Source* to **GitHub Actions** once.

Layout:

| Path | What |
|---|---|
| `crates/pbs-client` | PBS backup protocol: HTTP/2 upgrade, chunk upload, dynamic index, manifest, TLS pinning |
| `crates/backup-core` | Directory walker, pxar encoder, catalog, btrfs snapshots, share discovery, the backup job |
| `crates/common` | Config, schedule, state, local API types |
| `agent` | `pbs-agent` binary: daemon (scheduler and unix-socket API), CLI, DSM CGI |
| `package` | DSM package: web UI, scripts, privilege and resource files, icons |
| `tools` | `build-spk.sh`, `make-repo.py` (Package Center source), `make_icons.py` |
| `vendor/pxar` | Vendored Proxmox pxar crate |

## License

AGPL-3.0-or-later. Based on [voltpods/Windows-Agent-for-PBS](https://github.com/voltpods/Windows-Agent-for-PBS). It contains code derived from Proxmox Backup Server and pxar, © Proxmox Server Solutions GmbH, AGPL-3.0.
