---
name: zfs-pools
description: "Manage ZFS pools and datasets: create, scrub, snapshots, replace failed disks, check pool health and degraded states."
metadata:
  tags: zfs, storage, snapshots, pool
---

# Zfs pools

## Health
`zpool status -x`, `zpool list`
## Snapshots
`zfs snapshot tank/data@before`, `zfs rollback tank/data@before`
## Replace a disk
`zpool replace tank old-disk new-disk`, watch resilver in `zpool status`.
## Scrub
`zpool scrub tank` monthly.
