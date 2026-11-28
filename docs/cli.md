# Command line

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
