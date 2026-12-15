# Building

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
