---
name: nfs-debug
description: "Diagnose and fix NFS client and server problems: stale file handles, permission denied, hanging mounts, export configuration."
metadata:
  tags: nfs, storage, mount, linux
---

# Nfs debug

## Quick checks
```sh
showmount -e server
mount | grep nfs
rpcinfo -p server
```
## Stale file handle
Unmount lazily and remount: `umount -l /mnt/share && mount /mnt/share`. Happens when the export was recreated on the server.
## Permission denied
Check `/etc/exports` options (`no_root_squash`, allowed networks) and run `exportfs -ra`. UID/GID must match on both sides.
## Hanging mounts
Use `soft,timeo=50` for non-critical mounts; check firewall for ports 2049 and 111.
