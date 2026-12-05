---
name: git-history-rewrite
description: "Rewrite git history safely: interactive rebase, squash commits, amend, fixup, remove secrets or large files, recover with reflog."
metadata:
  tags: git, rebase, squash, reflog, history
---

# Git history rewrite

## Squash the last commits
`git rebase -i HEAD~5`, mark commits as `squash`/`fixup`.
## Undo mistakes
`git reflog` shows previous HEADs; `git reset --hard HEAD@{2}`.
## Remove a file from all history
`git filter-repo --path secrets.env --invert-paths`, then force-push and rotate the secret.
