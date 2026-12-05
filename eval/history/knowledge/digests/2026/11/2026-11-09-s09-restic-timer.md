---
session: s09-restic-timer
title: "Nightly restic backup to B2 with a systemd timer"
tags:
- restic
- backup
- b2
- systemd
- timer
project: homelab
cwd: /home/user/homelab
host: ws
started: 2026-11-09T09:00:00Z
written: 2026-11-09T12:00:00Z
model: qwen4-max
covered: 12
---

## Goal
Automate encrypted backups of /srv to Backblaze B2.
## Outcome
restic-backup.service + .timer at 02:30; forget --keep-daily 7 --keep-weekly 4.
## Learned
- [restic] Env file /etc/restic/b2.env holds the repo and keys; the service loads it with EnvironmentFile.
## Commands that worked
```
systemctl enable --now restic-backup.timer
```
## Dead ends
cron lacked the env vars.
## Files and hosts
/etc/systemd/system/restic-backup.{service,timer}
