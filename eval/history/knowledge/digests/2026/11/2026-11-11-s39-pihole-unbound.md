---
session: s39-pihole-unbound
title: "Pi-hole with unbound upstream failing after update"
tags:
- dns
- pihole
- unbound
- resolver
project: homelab
cwd: /home/user/homelab
host: ws
started: 2026-11-11T09:00:00Z
written: 2026-11-11T12:00:00Z
model: qwen4-max
covered: 12
---

## Goal
Name resolution failed for the LAN.
## Outcome
unbound root hints were outdated and the port changed to 5335.
## Learned
none
## Commands that worked
```
dig @127.0.0.1 -p 5335 example.com
```
## Dead ends
none
## Files and hosts
none
