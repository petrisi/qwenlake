---
name: skill-authoring
description: Create, edit, validate, organize and publish qwenlake skills (Agent Skills SKILL.md format). Use when the user asks to write a new skill, turn a solved task or learnings into a reusable skill, improve or fix an existing skill, or publish skills to the skills repository.
metadata:
  tags: skills, skill.md, agentskills, authoring, publish, library
  pinned: "true"
---

# Writing qwenlake skills

Skills follow the open Agent Skills format (agentskills.io). A skill is a folder whose name equals
the skill name, containing `SKILL.md` and optional `scripts/`, `references/`, `assets/`.

## Where skills live

Run `qwenlake skill paths` to see the library locations, highest precedence last:

- built-in (inside the binary, read-only; copy with `qwenlake skill eject <name>` to customize)
- user library: personal skills, usually a git repository (e.g. `qwenlake-skills`)
- project: `.qwenlake/skills/` in the current project (project-specific procedures)

A skill with the same name in a higher layer replaces the lower one.

## SKILL.md format

```markdown
---
name: nfs-debug
description: Diagnose and fix NFS mount problems (stale file handles, permission denied, hangs). Use when an NFS share fails to mount, hangs, or shows stale handles.
metadata:
  tags: nfs, storage, mount, linux
  version: "1.0"
---

# NFS debugging
## Quick checks
...
```

Rules (validated by `qwenlake skill validate <dir>`):

- `name`: 1-64 chars, lowercase letters, digits, hyphens; no leading/trailing or double hyphen;
  must equal the folder name.
- `description`: 1-1024 chars. Say **what** the skill does and **when** to use it, with the words
  a user or agent would search for. This is what search and the agent see first.
- `metadata`: string values only (quote numbers: `version: "1.0"`). qwenlake reads `tags`
  (comma-separated) and `pinned: "true"` (always listed to the agent).
- Optional: `license`, `compatibility` (environment needs, e.g. "Linux, requires nfs-utils"),
  `allowed-tools`.

## Writing a good body

- Start with the fastest path to success; put edge cases later.
- Use exact commands in fenced blocks; state OS/shell when it matters (bash vs PowerShell).
- Use `##` sections with descriptive headings: search indexes each section separately.
- Keep it under ~500 lines / ~5000 tokens. Move long material to `references/<topic>.md` and
  link it with a relative path; put reusable code in `scripts/`.
- Record verification steps ("how to know it worked") and known dead ends.
- No secrets, hostnames or personal data in skills meant for publishing; put those in learnings.

## Creating a skill from a finished task

1. Pick a name describing the capability, not the incident (`nfs-debug`, not `fix-nas01`).
2. Write the description first (what + when + keywords).
3. Distill the steps that worked; drop the exploration.
4. Save to the user library (or project layer if project-specific), then validate:
   `qwenlake skill validate <path-to-skill-folder>`
5. Check it is found: `qwenlake skill search "<how a user would phrase the need>"`.

## Publishing

The user library is a git repository. Publishing = commit and push:

```sh
cd <user-library-path>
git add <skill-folder>
git commit -m "Add <skill-name> skill"
git push
```

Commit messages: brief and factual. Only publish when the user asks.
