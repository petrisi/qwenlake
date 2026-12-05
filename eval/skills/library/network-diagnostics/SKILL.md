---
name: network-diagnostics
description: "Diagnose network connectivity: DNS resolution, routing, latency, packet loss, open ports, with dig, ping, mtr, ss, tcpdump."
metadata:
  tags: network, dns, connectivity, latency, tcpdump
---

# Network diagnostics

## Layers
`ping -c3 1.1.1.1` (IP), `dig example.com` (DNS), `curl -v https://example.com` (app)
## Path
`mtr -rw example.com`
## Who listens
`ss -ltnp`
## Capture
`tcpdump -ni eth0 port 53`
