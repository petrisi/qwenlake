---
id: nas01-nfs-fsid
subjects:
- nas01
- nfs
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

Exports on nas01 set an explicit fsid; without it client handles go stale after changes.
