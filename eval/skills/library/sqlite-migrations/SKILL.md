---
name: sqlite-migrations
description: "Manage SQLite schemas and migrations, inspect databases, fix locked databases and corruption."
metadata:
  tags: sqlite, database, migrations, schema
---

# Sqlite migrations

## Inspect
`sqlite3 app.db .schema`
## Migrations
Keep numbered SQL files; track `PRAGMA user_version`.
## database is locked
Enable WAL: `PRAGMA journal_mode=WAL;` and keep transactions short.
## Integrity
`PRAGMA integrity_check;`
