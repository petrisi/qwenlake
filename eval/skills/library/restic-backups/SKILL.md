---
name: restic-backups
description: "Back up files with restic to local disks, S3 or SFTP: init repositories, snapshots, retention policies, restore and verify."
metadata:
  tags: backup, restic, restore, snapshots
---

# Restic backups

## Setup
`restic -r sftp:nas:/backup init`
## Backup
`restic backup /home --exclude-caches`
## Retention
`restic forget --keep-daily 7 --keep-weekly 4 --prune`
## Restore
`restic restore latest --target /restore`
## Verify
`restic check --read-data-subset=5%`
