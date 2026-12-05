---
name: user-account-management
description: "Create and manage Linux users and groups, sudo rights, passwords, account locking and home directories."
metadata:
  tags: users, groups, sudo, accounts, permissions
---

# User account management

## Users
`useradd -m -s /bin/bash alice`, `passwd alice`, `usermod -aG sudo alice`
## Lock
`usermod -L alice`
## Sudo rules
`visudo -f /etc/sudoers.d/alice`
