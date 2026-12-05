---
name: http-api-testing
description: "Call and debug HTTP APIs with curl and httpie: headers, auth tokens, JSON bodies, status codes, timing."
metadata:
  tags: http, api, curl, rest, json
---

# Http api testing

## Requests
`curl -sS -H 'Authorization: Bearer $TOKEN' https://api.example.com/v1/items`
`curl -X POST -H 'Content-Type: application/json' -d @body.json URL`
## Debug
`curl -v`, timing with `-w '%{time_total}\n'`
## Status codes
401 auth, 403 permissions, 429 rate limit, 5xx server.
