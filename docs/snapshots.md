# Btrfs snapshots and root (DSM 7)

Snapshots need root. On DSM 6 they work out of the box. On DSM 7, third-party packages cannot request root. If you accept that, you can switch the package to root by hand. Package updates undo this change.

```bash
sudo sed -i 's/"run-as": "package"/"run-as": "root"/' /var/packages/PBSAgent/conf/privilege
sudo synopkg restart PBSAgent
```

The overview then shows `running as root`, and backups read from `/volumeN/@pbsagent-snapshots/<share>-<time>`. That snapshot is deleted again after the run. If the share is on ext4, the agent falls back to live files.
