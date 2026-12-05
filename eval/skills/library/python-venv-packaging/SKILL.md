---
name: python-venv-packaging
description: "Create Python virtual environments, manage dependencies with uv or pip, fix import and version conflicts, and package projects."
metadata:
  tags: python, venv, pip, uv, packaging, dependencies
---

# Python venv packaging

## Environment
`uv venv && source .venv/bin/activate`, `uv pip install -r requirements.txt`
## Conflicts
`pip check`; pin versions in `pyproject.toml`.
## ModuleNotFoundError
Usually the wrong interpreter: `which python`, `python -m pip install ...`.
