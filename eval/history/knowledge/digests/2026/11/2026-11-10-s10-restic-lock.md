---
session: s10-restic-lock
title: "Restic backup failing: repository is already locked"
tags:
- restic
- lock
- backup
- stale lock
project: homelab
cwd: /home/user/homelab
host: ws
started: 2026-11-10T09:00:00Z
written: 2026-11-10T12:00:00Z
model: qwen4-max
covered: 12
---

## Goal
Backups failed for three nights with 'repository is already locked'.
## Outcome
A killed run left a stale lock; restic unlock fixed it; added TimeoutStartSec.
## Learned
- [restic] A killed backup leaves a stale lock; `restic unlock` removes it safely when nothing runs.
## Commands that worked
```
restic unlock
```
## Dead ends
none
## Files and hosts
/etc/systemd/system/restic-backup.service
