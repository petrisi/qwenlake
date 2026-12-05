---
name: software-raid-mdadm
description: "Manage Linux software RAID with mdadm: create arrays, check status, replace failed disks, rebuild."
metadata:
  tags: raid, mdadm, disks, storage
---

# Software raid mdadm

## Status
`cat /proc/mdstat`, `mdadm --detail /dev/md0`
## Replace
`mdadm /dev/md0 --fail /dev/sdb1 --remove /dev/sdb1`, then `--add /dev/sdc1`
## Save config
`mdadm --detail --scan >> /etc/mdadm/mdadm.conf`
