---
session: s40-postfix-relay
title: "Postfix relay through SMTP2GO with SASL auth"
tags:
- postfix
- email
- relay
- sasl
- smtp
project: infra
cwd: /home/user/infra
host: ws
started: 2026-11-12T09:00:00Z
written: 2026-11-12T12:00:00Z
model: qwen4-max
covered: 12
---

## Goal
Server mail (smartd, cron) was not delivered.
## Outcome
relayhost [mail.smtp2go.com]:2525 with sasl_passwd hashed by postmap.
## Learned
- [postfix] After editing sasl_passwd run postmap and reload.
## Commands that worked
```
postmap /etc/postfix/sasl_passwd && systemctl reload postfix
```
## Dead ends
none
## Files and hosts
none
