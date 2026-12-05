---
session: s06-certbot-dns
title: "Certbot DNS-01 renewal failing with Cloudflare token"
tags:
- letsencrypt
- certbot
- dns-01
- cloudflare
- tls
project: homelab
cwd: /home/user/homelab
host: ws
started: 2026-11-06T09:00:00Z
written: 2026-11-06T12:00:00Z
model: qwen4-max
covered: 12
---

## Goal
Wildcard certificate renewal for *.home.example failed.
## Outcome
The Cloudflare API token lacked Zone:Read; new token with DNS edit + zone read works.
## Learned
- [certbot, cloudflare] The DNS plugin needs Zone:Read in addition to DNS:Edit.
## Commands that worked
```
certbot renew --dry-run
```
## Dead ends
none
## Files and hosts
/etc/letsencrypt/cloudflare.ini
