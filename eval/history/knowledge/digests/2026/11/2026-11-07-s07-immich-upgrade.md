---
session: s07-immich-upgrade
title: "Upgrade Immich with docker compose and database migration"
tags:
- docker
- compose
- immich
- upgrade
- postgres
project: homelab
cwd: /home/user/homelab
host: ws
started: 2026-11-07T09:00:00Z
written: 2026-11-07T12:00:00Z
model: qwen4-max
covered: 12
---

## Goal
Update Immich to the new release.
## Outcome
Updated .env version, pulled, migrations ran; needed the vectors extension upgrade.
## Learned
- [immich] Read the release notes: some versions require manual pgvecto.rs / vectorchord steps.
## Commands that worked
```
docker compose pull && docker compose up -d
```
## Dead ends
Skipping versions broke migrations once.
## Files and hosts
/opt/immich/docker-compose.yml
