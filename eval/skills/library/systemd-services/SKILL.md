---
name: systemd-services
description: "Create, enable, restart and debug systemd services and unit files on Linux; read service status and failures."
metadata:
  tags: systemd, systemctl, services, units, linux
---

# Systemd services

## Unit file
```ini
[Service]
ExecStart=/usr/local/bin/app
Restart=on-failure
```
Place in `/etc/systemd/system/app.service`, then `systemctl daemon-reload`.
## Operate
`systemctl enable --now app`, `systemctl status app`, `systemctl restart app`.
## Failed units
`systemctl --failed`, then `journalctl -u app -b` for the reason.
