---
name: journal-log-analysis
description: "Search and analyze system logs with journalctl and log files: filter by unit, time, priority, boot; find error causes."
metadata:
  tags: logs, journalctl, syslog, troubleshooting
---

# Journal log analysis

## Filters
`journalctl -u nginx --since '1 hour ago' -p err`
`journalctl -b -1` previous boot
## Follow
`journalctl -f`
## Kernel
`journalctl -k | grep -i error`, `dmesg -T`
