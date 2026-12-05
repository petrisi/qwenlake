---
name: linux-performance-profiling
description: "Find CPU and IO bottlenecks on Linux: top, perf, flamegraphs, iostat, vmstat, pidstat."
metadata:
  tags: performance, profiling, perf, flamegraph, cpu, slow
---

# Linux performance profiling

## Overview
`top`, `vmstat 1`, `iostat -xz 1`
## CPU profile
`perf record -g -p PID -- sleep 30 && perf script | flamegraph.pl > out.svg`
## Per process
`pidstat -d -u 1`
