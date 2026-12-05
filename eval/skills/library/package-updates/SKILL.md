---
name: package-updates
description: "Update and upgrade system packages safely on Debian/Ubuntu (apt) and Fedora/RHEL (dnf); hold versions; fix broken dependencies."
metadata:
  tags: apt, dnf, packages, updates, upgrade
---

# Package updates

## Debian/Ubuntu
`apt update && apt upgrade`, `apt-mark hold nginx`
## Fedora/RHEL
`dnf upgrade --refresh`
## Broken
`apt --fix-broken install`, `dpkg --configure -a`
## Reboot needed?
`needrestart` or `/var/run/reboot-required`.
