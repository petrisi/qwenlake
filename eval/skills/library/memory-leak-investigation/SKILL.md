---
name: memory-leak-investigation
description: "Investigate memory growth and leaks in processes and services: RSS trends, heap profiling, OOM killer events."
metadata:
  tags: memory, leak, oom, heap, rss
---

# Memory leak investigation

## Is it leaking?
Track RSS over time: `ps -o rss= -p PID` in a loop.
## OOM
`journalctl -k | grep -i oom`
## Profilers
heaptrack (C/C++/Rust), tracemalloc (Python), Chrome devtools heap snapshots (Node).
