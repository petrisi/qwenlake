---
id: nas02-backup-uid
subjects:
- nas02
- backup
scope: general
recorded_on:
  host: ws
  os: linux
  session: ''
  at: 2026-11-20T10:00:00Z
  model: qwen4-max
  project: ''
verified_at: 2026-11-20
---

Writes to nas02 backups must run as uid 1050 (user backup) because of root_squash.
