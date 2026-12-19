# Other platforms: pbs-backup

`pbs-backup` is the same backup engine as the Synology package, as a single command line program for the **desktop and other servers**. It needs no PBS client install.

| OS | CPU | Download |
|---|---|---|
| Linux | amd64, arm64, armv7, armv6, 386, riscv64, ppc64le, s390x, loong64 | `pbs-backup-VERSION-linux-*.tar.gz` |
| macOS | Apple silicon, Intel, universal | `pbs-backup-VERSION-macos-*.tar.gz` |
| Windows | amd64, arm64, 386 | `pbs-backup-VERSION-windows-*.zip` |
| Android | arm64, armv7, x86_64, x86 | `pbs-backup-VERSION-android-*.tar.gz` |

Get them from the [releases page](https://github.com/jwklijnsma/pbs-synology/releases). `SHA256SUMS` is attached. The Linux builds are static (musl) except riscv64, ppc64le, s390x and loong64, which are glibc builds and marked experimental.

## Set up

```bash
pbs-backup init \
    --host pbs.example --datastore backup \
    --auth-id 'backup@pbs!laptop' \
    --source ~/Documents --source ~/Pictures \
    --schedule daily@02:00 \
    --encrypt --pin-fingerprint
```

You are asked for the API token secret (or give `--secret-stdin`, or set `PBS_PASSWORD`). Then:

```bash
pbs-backup test        # connect, authenticate, check the datastore
pbs-backup backup      # one backup now
pbs-backup run         # stay in the foreground and follow the schedule
pbs-backup snapshots   # list what is on the server
```

Use a token that only has `DatastoreBackup`. Schedules: `daily@HH:MM`, `weekly@HH:MM:mon,thu`, `every@6` (hours), `off`.

## Run it on a schedule

=== "Linux (systemd)"

    ```ini
    # ~/.config/systemd/user/pbs-backup.service
    [Service]
    ExecStart=%h/bin/pbs-backup run
    Restart=on-failure
    [Install]
    WantedBy=default.target
    ```
    `systemctl --user enable --now pbs-backup`

=== "macOS (launchd)"

    Put `pbs-backup run` in a LaunchAgent plist with `RunAtLoad` and `KeepAlive`, or run `pbs-backup backup` from `StartCalendarInterval`. Give the binary *Full Disk Access* in System Settings if you back up protected folders.

=== "Windows"

    Task Scheduler › *Create task* › trigger *At log on* › action `pbs-backup.exe run`. Or a daily trigger running `pbs-backup.exe backup`. The data directory is `%APPDATA%\pbs-backup`.

=== "Android"

    Use [Termux](https://termux.dev) (or `adb shell`). Copy the binary, `chmod +x`, then `pbs-backup init --source /sdcard/DCIM ...` (run `termux-setup-storage` first). Keep it alive with `termux-wake-lock`. This is a command line tool, not an app; it has no GUI. Without HOME the data directory is `/data/local/tmp/pbs-backup`. System certificates are not available there, so the built-in Mozilla roots are used, or pin the server with `--pin-fingerprint`.

## Differences from the Synology package

- No web UI and no Btrfs snapshots (files are read live; locked files are skipped with a warning).
- Windows and macOS system folders (`$Recycle.Bin`, `System Volume Information`, `.Trash`, ...) are excluded by default.
- Backup only. Restore with `proxmox-backup-client` (see [Restore](restore.md)).
- Encryption works the same way: see [Encryption](encryption.md).
