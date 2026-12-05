---
session: s15-tokio-deadlock
title: "Deadlock in ledgerd: std Mutex held across await"
tags:
- rust
- tokio
- deadlock
- mutex
- async
project: ledgerd
cwd: /home/user/ledgerd
host: ws
started: 2026-11-15T09:00:00Z
written: 2026-11-15T12:00:00Z
model: qwen4-max
covered: 12
---

## Goal
ledgerd froze under load.
## Outcome
A std::sync::Mutex guard lived across an .await; restructured to drop before await.
## Learned
- [ledgerd, tokio] Never hold std Mutex guards across .await; clippy await_holding_lock catches it.
## Commands that worked
```
cargo clippy -- -W clippy::await_holding_lock
```
## Dead ends
tokio-console showed the stuck task.
## Files and hosts
ledgerd/src/sync/queue.rs
