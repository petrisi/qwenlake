---
name: session-memory
description: Search what earlier sessions already found out (digests, logs) and record durable facts (learnings) for future sessions. Use at the start of non-trivial work, when something looks familiar, before re-researching a system, and whenever you discover a fact worth remembering.
metadata:
  tags: memory, history, past sessions, learnings, digest, recall, remember
  pinned: "true"
---

# Session memory

qwenlake keeps three kinds of memory, all searchable with one command:

- **Learnings**: durable facts, one per entry (e.g. "nas01 runs Debian 12; NFS exports are in
  `/etc/exports.d`"). Most valuable; always check them first.
- **Digests**: a structured summary of each past session (goal, outcome, learned, commands that
  worked, dead ends).
- **Session logs**: the raw transcripts.

## Recall before you research

```sh
qwenlake history search "<the problem in plain words, plus key names>"
qwenlake history search --here "<query>"        # current project only
qwenlake history show <session-id>             # digest of a past session
qwenlake history show <session-id> --full      # condensed transcript
```

Search when you start a non-trivial task, when an error or system looks familiar, and before
spending several steps rediscovering how something is set up. A hint with relevant memory may
already be in your context at the start of a session; open the referenced sessions if useful.
Treat memory as a strong lead, not ground truth: verify facts that could have changed.

## Record what future sessions should know

Pass the fact on standard input (`-`), quoted so that the shell leaves it alone. Inside `"…"` a
shell expands `$`: a price `$29.99` would be saved as `.99` or `9.99`.

```sh
qwenlake learn add - --subject <host-or-tool>,<topic> [--host <host>] [--scope project] <<'EOF'
<one fact, 1-3 sentences>
EOF
```

```powershell
@'
<one fact, 1-3 sentences>
'@ | qwenlake learn add - --subject <host-or-tool>,<topic> [--host <host>] [--scope project]
```

Record a learning when you discover something durable and non-obvious:

- how a system is laid out (paths, config locations, versions, ports, service names)
- root causes and their fixes, gotchas, things that look wrong but are intentional
- user preferences and decisions that should persist

Rules:

- One fact per learning, specific and self-contained (include names, paths, versions).
- `--subject`: what the fact is about (hostnames, services, tools, project names).
- `--host <name>` when the fact is about a specific machine (scope becomes `host`);
  `--scope project` when it only applies to the current project.
- If `learn add` reports a similar learning, update it instead:
  the same command with `--update <id>`.
- When you confirm an existing learning still holds: `qwenlake learn verify <id>`.
  Remove wrong ones: `qwenlake learn rm <id>`.
- Never record secrets, passwords, tokens or private keys.

Digests are written automatically; you do not need to summarize the session yourself.
