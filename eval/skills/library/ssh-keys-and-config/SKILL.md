---
name: ssh-keys-and-config
description: "Set up SSH keys, ~/.ssh/config host aliases, agents and jump hosts; fix publickey authentication failures."
metadata:
  tags: ssh, keys, authentication, openssh
---

# Ssh keys and config

## Keys
`ssh-keygen -t ed25519 -C you@host`, `ssh-copy-id user@server`
## Config
```
Host nas
  HostName 10.0.0.5
  User admin
  ProxyJump bastion
```
## Permission denied (publickey)
Run `ssh -v`; check `~/.ssh` is 700, `authorized_keys` 600, and the server's `PubkeyAuthentication yes`.
