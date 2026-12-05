---
session: s11-zfs-replace
title: "Replace failing disk in ZFS pool tank (degraded)"
tags:
- zfs
- tank
- degraded
- replace disk
- resilver
project: homelab
cwd: /home/user/homelab
host: ws
started: 2026-11-11T09:00:00Z
written: 2026-11-11T12:00:00Z
model: qwen4-max
covered: 12
---

## Goal
zpool status showed tank DEGRADED with a faulted disk.
## Outcome
Replaced by-id disk, resilver finished in 6 h.
## Learned
- [zfs, tank] Always replace using /dev/disk/by-id paths, never sdX.
## Commands that worked
```
zpool replace tank ata-OLD ata-NEW
zpool status -v tank
```
## Dead ends
none
## Files and hosts
nas01 pool tank
