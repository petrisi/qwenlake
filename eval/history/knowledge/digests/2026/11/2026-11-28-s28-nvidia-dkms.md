---
session: s28-nvidia-dkms
title: "NVIDIA driver DKMS build fails after kernel update"
tags:
- nvidia
- dkms
- kernel
- driver
project: workstation
cwd: /home/user/workstation
host: ws
started: 2026-11-28T09:00:00Z
written: 2026-11-28T12:00:00Z
model: qwen4-max
covered: 12
---

## Goal
No GUI after kernel update.
## Outcome
Installed matching headers; DKMS rebuilt the module.
## Learned
- [nvidia] DKMS needs linux-headers for the new kernel.
## Commands that worked
```
sudo apt install linux-headers-$(uname -r) && sudo dkms autoinstall
```
## Dead ends
none
## Files and hosts
none
