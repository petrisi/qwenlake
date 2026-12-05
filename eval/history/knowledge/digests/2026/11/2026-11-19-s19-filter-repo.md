---
session: s19-filter-repo
title: "Remove leaked API key from git history with filter-repo"
tags:
- git
- secret
- filter-repo
- history rewrite
project: shop-api
cwd: /home/user/shop-api
host: ws
started: 2026-11-19T09:00:00Z
written: 2026-11-19T12:00:00Z
model: qwen4-max
covered: 12
---

## Goal
An API key was committed months ago.
## Outcome
Rotated the key, rewrote history with git filter-repo --replace-text, force-pushed, asked team to re-clone.
## Learned
- [git] Rotate a leaked secret first; history rewrite does not remove it from forks or clones.
## Commands that worked
```
git filter-repo --replace-text secrets.txt
```
## Dead ends
BFG was not installed.
## Files and hosts
none
