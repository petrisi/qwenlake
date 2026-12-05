---
name: docker-compose
description: "Run and manage multi-container applications with Docker Compose: start, stop, logs, rebuild, volumes and networks."
metadata:
  tags: docker, compose, containers
---

# Docker compose

## Basics
```sh
docker compose up -d
docker compose logs -f web
docker compose down --volumes
```
## Rebuild after code changes
`docker compose build --no-cache web && docker compose up -d web`
## Troubleshooting
Port already allocated: find the process with `ss -ltnp`. Container keeps restarting: `docker compose ps` and inspect exit codes.
