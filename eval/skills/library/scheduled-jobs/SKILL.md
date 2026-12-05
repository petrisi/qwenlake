---
name: scheduled-jobs
description: "Schedule recurring jobs with cron and systemd timers; debug jobs that do not run."
metadata:
  tags: cron, crontab, systemd timers, scheduling
---

# Scheduled jobs

## cron
`crontab -e`: `0 3 * * * /usr/local/bin/backup.sh >> /var/log/backup.log 2>&1`
## systemd timer
Create `job.service` + `job.timer` with `OnCalendar=daily`, then `systemctl enable --now job.timer`; list with `systemctl list-timers`.
## Not running?
cron has a minimal PATH; use absolute paths and check mail/logs.
