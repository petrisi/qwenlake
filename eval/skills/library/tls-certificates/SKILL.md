---
name: tls-certificates
description: "Obtain, renew and debug TLS/SSL certificates with Let's Encrypt certbot; inspect expiry and certificate chains with openssl."
metadata:
  tags: tls, ssl, https, certbot, letsencrypt, openssl
---

# Tls certificates

## Issue
`certbot --nginx -d example.com`
## Renew
`certbot renew --dry-run`; renewal runs from a systemd timer.
## Inspect
`openssl s_client -connect example.com:443 -servername example.com | openssl x509 -noout -dates`
## Expired certificate errors
Check the timer, port 80 reachability for HTTP-01, and the full chain file.
