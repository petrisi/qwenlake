---
name: nginx-reverse-proxy
description: "Configure nginx as a reverse proxy for web apps: upstreams, proxy headers, websockets, timeouts, config testing and reload."
metadata:
  tags: nginx, proxy, web server, http
---

# Nginx reverse proxy

## Site config
```nginx
location / {
  proxy_pass http://127.0.0.1:8080;
  proxy_set_header Host $host;
  proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
}
```
## WebSockets
Add `proxy_http_version 1.1; proxy_set_header Upgrade $http_upgrade; proxy_set_header Connection upgrade;`
## Apply
`nginx -t && systemctl reload nginx`. 502 Bad Gateway means the upstream is down or wrong port.
