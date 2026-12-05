---
name: firewall-rules
description: "Open, close and inspect firewall ports with ufw, firewalld and nftables; debug blocked connections."
metadata:
  tags: firewall, ufw, nftables, iptables, ports, security
---

# Firewall rules

## ufw
`ufw allow 443/tcp`, `ufw status numbered`
## firewalld
`firewall-cmd --add-service=https --permanent && firewall-cmd --reload`
## nftables
`nft list ruleset`
## Blocked?
Test from outside with `nc -zv host 443`; check the service listens with `ss -ltnp`.
