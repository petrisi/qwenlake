---
name: smart-disk-health
description: "Check hard drive and SSD health with smartctl: SMART attributes, self-tests, predicting disk failure."
metadata:
  tags: smart, smartctl, disk health, ssd, hdd
---

# Smart disk health

## Check
`smartctl -a /dev/sda`; watch Reallocated_Sector_Ct, Current_Pending_Sector, wear level.
## Test
`smartctl -t long /dev/sda`
## NVMe
`smartctl -a /dev/nvme0`
