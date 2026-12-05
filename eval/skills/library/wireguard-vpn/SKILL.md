---
name: wireguard-vpn
description: "Set up and troubleshoot WireGuard VPN tunnels: keys, peers, allowed IPs, routing, handshakes."
metadata:
  tags: wireguard, vpn, tunnel, networking
---

# Wireguard vpn

## Keys
`wg genkey | tee priv | wg pubkey > pub`
## Interface
`wg-quick up wg0`, `wg show`
## No handshake
Check endpoint reachability (UDP 51820), keys, and `AllowedIPs` overlap.
