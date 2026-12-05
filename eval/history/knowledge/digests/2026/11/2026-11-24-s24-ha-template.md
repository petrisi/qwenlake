---
session: s24-ha-template
title: "Home Assistant automation template error with states()"
tags:
- home assistant
- automation
- yaml
- jinja
- template
project: homelab
cwd: /home/user/homelab
host: ws
started: 2026-11-24T09:00:00Z
written: 2026-11-24T12:00:00Z
model: qwen4-max
covered: 12
---

## Goal
Heating automation failed with a template error.
## Outcome
Converted state to float with a default.
## Learned
none
## Commands that worked
```
{{ states('sensor.temp') | float(0) }}
```
## Dead ends
none
## Files and hosts
none
