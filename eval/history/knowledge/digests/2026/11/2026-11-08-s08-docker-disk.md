---
session: s08-docker-disk
title: "Root disk full from Docker overlay2; pruning images and logs"
tags:
- docker
- disk full
- overlay2
- prune
- logs
project: homelab
cwd: /home/user/homelab
host: ws
started: 2026-11-08T09:00:00Z
written: 2026-11-08T12:00:00Z
model: qwen4-max
covered: 12
---

## Goal
Server app01 hit 100% disk.
## Outcome
Pruned unused images and capped container logs with log-opts.
## Learned
- [docker, app01] Container json logs were unbounded; daemon.json now sets max-size 10m, max-file 3.
## Commands that worked
```
docker system prune -a --volumes
journalctl --vacuum-size=200M
```
## Dead ends
none
## Files and hosts
app01:/etc/docker/daemon.json
