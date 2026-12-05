---
name: disk-space-cleanup
description: "Find what fills a disk and free space safely: du, ncdu, journal vacuum, package caches, docker prune, deleted-but-open files."
metadata:
  tags: disk, storage, cleanup, du, df
---

# Disk space cleanup

## Find usage
`df -h`, `du -xh / --max-depth=2 | sort -h | tail`, or `ncdu -x /`
## Common culprits
`journalctl --vacuum-size=500M`, `apt clean`, `docker system prune -a`
## No space left on device but df shows space
Check inodes with `df -i`. Deleted files held open: `lsof +L1`, restart the holder.
