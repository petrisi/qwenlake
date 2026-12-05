---
name: github-actions-ci
description: "Write and debug GitHub Actions CI workflows: matrix builds, caching, secrets, artifacts, failing jobs."
metadata:
  tags: github actions, ci, workflows, yaml
---

# Github actions ci

## Workflow
```yaml
on: [push, pull_request]
jobs:
  test:
    strategy:
      matrix: {os: [ubuntu-latest, windows-latest]}
    runs-on: ${{ matrix.os }}
```
## Debug
`gh run view --log-failed`; rerun with debug logging enabled.
## Cache
`actions/cache` keyed on lockfile hash.
