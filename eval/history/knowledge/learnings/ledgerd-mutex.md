---
id: ledgerd-mutex
subjects:
- ledgerd
- tokio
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

In ledgerd, use tokio::sync::Mutex where a guard must live across .await.
