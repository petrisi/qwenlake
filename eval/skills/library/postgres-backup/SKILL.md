---
name: postgres-backup
description: "Back up and restore PostgreSQL databases with pg_dump, pg_restore and pg_basebackup; verify and schedule backups."
metadata:
  tags: postgresql, postgres, database, backup, restore
---

# Postgres backup

## Logical backup
`pg_dump -Fc -d app -f app.dump`
## Restore
`pg_restore -d app_new --clean app.dump`
## Physical backup
`pg_basebackup -D /backup/base -Ft -z -P`
## Verify
Restore into a scratch database regularly; a backup you never restored is not a backup.
