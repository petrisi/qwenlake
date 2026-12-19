# qwenlake — design

Status: living document. Started 2026-12-05. Decisions marked **[decided]** were agreed in planning;
**[proposed]** items are open for review.

## 1. Product

qwenlake is a lightweight, fully interactive terminal agent harness for **coding and system
maintenance**, built for a single provider: **QwenCloud**, primarily through a **Token Plan**
subscription. Member of the "lake" family of harnesses.

Differentiators:

- One provider, every modality: text, vision, image generation, video generation, TTS, ASR, realtime voice.
- Minimal fixed toolset; everything else is **skills + CLI** (the `qwenlake` binary is also the CLI).
- First-class **memory**: skills (procedural), sessions + digests (episodic), learnings (semantic),
  all searchable with one hybrid search engine.
- Rich terminal UI: panes, colours, inline images, mouse, input while the model is working.
- Cross-platform: Linux and Windows (modern terminals only). Public release in mind.

Non-goals for v1: strict governance / permission system (runs mostly in VMs/snapshotted environments),
legacy Windows console, multi-provider support.

## 2. Platform decisions [decided]

| Area | Decision |
|---|---|
| Language | Rust, single static-ish binary |
| TUI | ratatui + crossterm; kitty keyboard protocol when available |
| Async | tokio |
| Shell tool | bash on Linux, PowerShell 7 on Windows (configurable); tool description states the shell |
| Inline images | kitty graphics / sixel / iTerm2 protocol auto-detected, halfblock fallback; always saved to disk too |
| Audio | cpal (ALSA/PipeWire, WASAPI); degrade gracefully when no device |
| Licences | not a constraint for our own code choices; model weights must allow commercial use by default |

## 3. Provider: QwenCloud [decided]

- Token Plan host `https://token-plan.maas.qwencloudapi.com` (Singapore only, keys `sk-sp-…`).
  Base URL is configurable (docs show alternative hostnames). Key from env `QWENLAKE_API_KEY`.
- **Text**: OpenAI Chat Completions at `/compatible-mode/v1/chat/completions` (richest documented
  parameter set: `enable_thinking`, `reasoning_effort`/`thinking_budget`, `preserve_thinking`,
  `tool_stream`, `parallel_tool_calls`, explicit `cache_control`, `response_format`, `enable_search`).
  Responses API later behind a flag (note silent truncation at ~80% context).
- **Media**: native DashScope JSON under `/api/v1/...` (image sync, video async submit+poll,
  TTS sync/SSE, ASR sync). **Realtime**: WebSocket `/api-ws/v1/realtime`.
- Results URLs expire in 24 h → download immediately into the session artifacts folder.
- Never use `auto` model.
- Token Plan terms: interactive use only. No daemons/cron/background batch on the plan key. Headless
  mode on a plan key only runs when spawned from an interactive parent session.
- Concurrency cap: 3 in-flight model requests (Standard tier suggests 3–4), configurable.
- Two 429 kinds: `insufficient_quota` (stop, tell user) vs rate limit (backoff + retry).
- No quota API: track tokens locally (incl. cached tokens), show PAYG-equivalent estimate.

### Model registry

Capabilities and quirks are **data**, not code: TOML registry with three layers
(built-in snapshot → published registry fetched by `qwenlake models refresh` → user overrides).
Entries carry `verified_at`; limited-time offers carry `valid_until`. A built-in
`refresh-registry` skill lets the agent update the registry from docs with a diff for approval.
`qwenlake doctor --probe` verifies endpoints and quirks against the live API.

### Roles [decided]

| Role | Primary | Fallback |
|---|---|---|
| main | qwen4-max (thinking, effort high) | deepseek-v4.1-flash-1017 |
| subagent | deepseek-v4.1-flash-1017 | qwen3.8-flash |
| digest / compaction | qwen3.8-flash (no thinking, JSON schema) | deepseek-v4.1-flash |
| vision | qwen4-max inline; qwen3.7-plus for vision subagent | qwen3.8-flash |
| utility | qwen3.8-flash (no thinking) | deepseek-v4.1-flash (effort low) |
| deep think | qwen4-max (effort xhigh) | deepseek-v4-pro-0813 (effort max) |

Night window 22:00–08:00 UTC+8: optional `[roles.night]` overrides; status bar shows 🌙.

## 4. Tools [decided]

Fixed toolset: `shell`, `read`, `edit`, `write`, `skill`, `agent`. Everything else (image, video,
TTS, ASR, history, learnings, registry refresh, skill authoring) is a **built-in skill** (embedded in
the binary, overridable, ejectable) that drives `qwenlake` subcommands through `shell`.

### 4.1 MCP servers as a CLI [implemented 2026-12-07]

MCP servers are used through the `mcp` built-in skill and `qwenlake mcp` (crate `ql-mcp`, on the
official Rust SDK `rmcp`), not as permanent tools: each command connects, lists/calls, and
disconnects, so no server's tool list sits in the context. Servers come from `mcpServers` in
`<config>/qwenlake/mcp.json` (Claude Desktop / VS Code format, `${VAR}` substitution); stdio and
Streamable HTTP; spec 2026-07-28 with fallback to older servers. OAuth (cloud servers such as
Autodesk Fusion Data/Compute) is not done yet.

- **Approval** (owner's decision: every call until the server is trusted). Enforced in
  `qwenlake mcp` itself, not by matching command text: each agent core with a UI starts a local
  approval endpoint (127.0.0.1, random port, 32-byte token compared in constant time, one request
  per connection, 1 MiB limit) and passes `QWENLAKE_APPROVAL`/`QWENLAKE_APPROVAL_TOKEN` to its
  commands; the CLI asks through it and the TUI shows the normal y/a/n prompt ("a" = this server
  for the session). Without an endpoint, untrusted servers are refused. There is no terminal
  prompt: an agent can give a command a terminal of its own and type the answer (`script`,
  `setsid -f`, detached processes re-parented to systemd or orphaned), so a person approves only in
  the qwenlake UI (`!qwenlake mcp …` at the prompt goes through it too).
- **Trust** is keyed on the server's identity: a hash of transport, command, args, cwd, env and
  headers, URL and `inheritEnv`, as written in mcp.json before `${VAR}` substitution. A changed
  command or a changed literal value (PYTHONPATH, NODE_OPTIONS) is a new, untrusted server;
  secrets kept as `${TOKEN}` references can rotate without re-approval. The trust file's
  location ignores $HOME/$XDG_* (Unix: user database), so an environment override can't point it
  at a forged file. `qwenlake mcp trust` asks too.
- **Pinning**: tool definitions are stored at first approved use; a changed definition needs
  approval with a diff, also for trusted servers (tool poisoning).
- **Output** is framed as data from an external program, large output spills to the artifacts
  folder, binaries are saved as files. stdio servers get a minimal environment (no qwenlake API
  keys) and run in a job object / process group that is killed on disconnect.
- **Safeguard rules (defence in depth, not a guarantee)**: shell commands that touch
  `mcp-trust.json` or the config's `mcp.json` (except plain reads), and the write/edit tools on
  them (path resolved against the agent's folder), ask first; so do `systemd-run`, `setsid`,
  `script`, `unbuffer` and `schtasks /create` when the command line runs `qwenlake mcp`, and
  `at`/`batch`/`Register-ScheduledTask` always (their command isn't visible). The prompt shows
  the server identity's short hash next to the requester's wording.
- **Threat model, plainly**: an agent with a same-user shell can always do the same things by
  other means (Python writing the trust file, its own program speaking MCP to the server). This
  boundary stops ordinary, accidental and prompt-injected use of untrusted servers through
  `qwenlake mcp`; it does not stop a determined agent.
- **Session-held servers** [implemented 2026-12-07, owner's decision: stdio only, subagents
  share]. An entry with `"lifetime": "session"` is held by the session instead of started per
  command, for stateful servers (CAD, REPLs) whose state would die with each process. One pool
  per session (`ql_mcp::session::Pool`, created by the main agent core, passed to subagents,
  shut down when the main core ends). `qwenlake mcp` sends such operations over the approval
  channel as an `op` request; the session runs the gate, pinning and the operation itself and
  sends back the result (at most 16 MiB). The gate must run session-side: the token is in every
  shell child's environment, so a forwarded "already approved" call would let any child skip
  it; the approval prompt's summary is built from the operation, not from requester text. The
  session reads only the default mcp.json (a CLI `--config` can't reach session servers).
  Operations on one server are serialised. A changed entry restarts the server (with a note); a
  server that died is reported as lost state, never restarted silently mid-task;
  `qwenlake mcp stop` resets one. Outside a session these entries are refused. Cleanup when
  qwenlake is killed: Windows, the job object (kill on close) ends the server and its
  children; Linux, the kernel's parent-death signal ends the server (process-wrap
  `PropagateThreadDeath`); other Unixes rely on the server exiting when its stdin closes.
  Processes a Unix server starts itself are cleaned up on a normal session end (process group)
  but not after a hard kill (build123d-mcp's multiprocessing helpers exited on their own 35-60 s
  later). Session-held servers get a 120 s connect timeout (started once; a cold Windows start
  of build123d-mcp took 42 s). An operation keeps running in the session if the requesting
  `qwenlake mcp` is killed (e.g. by the shell timeout), so its effect can land after the command
  reported a timeout. Sandbox test 2026-12-07 with build123d-mcp 0.3.91 (Ubuntu 26.04 and
  Windows 11): state kept across calls, stop/restart, cleanup on quit and on a hard kill.

## 5. Core loop and context [proposed — agenda item 1]

### 5.1 Session log (source of truth)

Append-only JSONL, one file per session. Every line is an `Entry`:

```
SessionStart { id, created_at, cwd, project, host, os, model, metadata{agent_name, description,
               role, parent_session, tags, ...open map} }
User         { id, text, attachments[], source: typed|queued|voice|job }
Assistant    { id, model, reasoning, text, tool_calls[], finish_reason, interrupted }
ToolResult   { id, call_id, name, output, is_error, artifacts[] }
ContextEdit  { id, kind: Unload|Trim|Compact, targets[ids], replacement }
Usage        { request_id, model, prompt, completion, cached, cache_created, reasoning }
Note         { kind, text }   // system notices: job finished, model switch, error
```

Entries are never rewritten. Every record type carries an open `metadata` map.

### 5.2 Context = projection(log)

The request sent to the model is computed: `project(entries) -> Vec<Message>`, applying
`ContextEdit`s (skill unload → stub, trim large tool output, compaction → summary replaces a range).
Consequences: unload/trim/compaction are one mechanism; the full history is always kept; edits are
auditable and reversible.

Projection rules that keep transcripts valid for the API:

- Every assistant `tool_call` has exactly one `ToolResult`; cancelled calls get a synthetic
  `"cancelled by user"` result.
- Reasoning is replayed per model registry (`preserve_thinking` / GLM `reasoning_content` verbatim).

### 5.3 Turn state machine

```
Idle ──user msg──▶ Requesting ──stream done──▶ (tool calls?) ──yes──▶ RunningTools
  ▲                                                │no                     │
  │                                                ▼                       ▼
  └───── queue empty ◀──── TurnEnd ◀── boundary: drain queue ◀── results appended
                              │ queue non-empty → append queued users → Requesting
```

- **Step boundary** = after tool results are appended and before the next request, or at TurnEnd.
- **Queue**: input submitted while busy is queued (visible, editable, cancelable). At the next
  boundary all queued messages are appended as user entries (`source: queued`) and the loop
  continues. Jobs/voice/subagent notices use the same queue.
- **Cancel** (Esc): aborts the HTTP stream and kills running tool process groups. Partial assistant
  text is kept with `interrupted: true`. Queue is not drained on cancel (user decides).

### 5.4 Caching

Explicit `cache_control` breakpoints: (1) end of system prompt + tool definitions, (2) end of the
last compaction summary, (3) rolling breakpoint on the latest stable message. Context edits before a
breakpoint invalidate the cache; the UI shows this cost. Breakpoint count/TTL per model in registry.

### 5.5 Compaction [implemented]

Trigger: estimated context ≥ `compact_at` (default 160k, capped at 75% of the model window), checked
at every step boundary; or `/compact [focus]`. Estimate = last usage (prompt + completion) + new
chars/3; tool-schema overhead is measured from usage.

Plan: split at the earliest step boundary (User or Assistant entry) whose tail fits
`keep_recent_tokens`; everything before is compacted. Never splits a tool call from its result.

Summary: `compact` role model, fixed sections (Goal, Current state, Next steps, Key facts, Files,
Decisions, Dead ends, Open questions). Input transcript honours earlier edits, so repeated
compactions merge the previous summary. Large tool outputs are middle-truncated for the summarizer.

Result: `ContextEdit::Compact` anchored at the session start; projection emits one user message =
header (continue from Next steps, don't ask the user to repeat, re-read files for exact contents) +
summary + all user messages verbatim (budgeted, first message favoured). Rejected if the summary is
malformed or the context would not shrink by ≥10%; backoff prevents loops. The turn continues.
The same summary will seed the session digest (M2).

### 5.6 Core ↔ UI boundary

The core never imports the UI. `Core` takes `Command`s (Submit, Cancel, EditQueued, RemoveQueued,
SetModel, …) and emits `Event`s (TurnStarted, ReasoningDelta, TextDelta, ToolCallStarted,
ToolOutputDelta, ToolFinished, QueueChanged, Usage, StateChanged, Notice, Error). Headless mode is
just a different event consumer.

### 5.7 Subagents

`agent` tool spawns an in-process child loop with its own session file (`parent_session` set), role
`subagent`, optional preloaded skills, restricted tools. Shares the global request semaphore. Events
are forwarded tagged with the agent id (side pane). Returns a final report as the tool result.
`qwenlake run --headless` runs the same core for scripts/skills (parent-session token required on
Token Plan keys).

## 6. Skills [decided]

- Format: **Agent Skills** standard (`SKILL.md` + optional files). qwenlake extras under `metadata`.
- Layers: built-in → `qwenlake-skills` repo(s) → project `.qwenlake/skills/`.
- Agent workflow: `skill search` → `skill load` → work → `skill unload` (agent decides; user can
  ask). Status bar lists loaded skills and token sizes.
- Publishing = git commit/push to the skills repo.

## 7. Memory and search [decided]

| Kind | Store | Written by |
|---|---|---|
| Procedural: skills | `qwenlake-skills` (git) | user/agent deliberately |
| Episodic: sessions | raw JSONL local (optionally synced folder) | automatic |
| Episodic: digests | `qwenlake-knowledge/digests/` (git) | session's own model when a session ends; digest role for stored sessions |
| Semantic: learnings | `qwenlake-knowledge/learnings/` (git), one fact per file | agent + digest extraction |

- Learnings have automatic provenance (`recorded_on`: host, os, project, session, time, model) and
  inferred `about` (subjects, scope: general/host/project). Dedupe on write; `verified_at` staleness.
- Project identity: normalised git remote, else path.
- Secrets redaction before anything is digested or indexed.
- Indexes are local caches only (rebuildable): `~/.cache/qwenlake` / `%LOCALAPPDATA%\qwenlake`.
- Search engine `ql-search`: tantivy BM25 (code-aware tokenizer) + dense vectors (flat int8,
  brute-force scan) + RRF + cross-encoder rerank.
  - **M2a**: BM25 engine, hybrid-ready schema, eval set (~50 queries), session-start hint.
  - **M2b** [done]: ONNX Runtime (`ort`), embedder **granite-embedding-english-r2** (gte-modernbert
    evaluated, slower and less accurate), reranker **ettin-reranker-68m** optional (eval: no gain).
  - Reusable retrieval eval harness (`qwenlake eval search`) to measure models over time.

## 8. UI [partly decided]

Panes: conversation (left, primary), side pane (diffs, tool output, media, jobs, subagents; toggle,
mouse close), multi-line input (always editable; queued messages as chips), status bar (model,
state, tokens/cost, night 🌙, loaded skills, queue). Media goes to a per-session artifacts folder.
Voice mode: realtime model as a front-end with a `delegate(task)` tool into the main agent queue.

## 9. Workspace layout

```
crates/ql-provider   HTTP/SSE/WebSocket clients, registry, mock provider
crates/ql-core       session log, projection, turn loop, queue, tools, subagents
crates/ql-tui        ratatui UI
crates/ql-search     (M2) index + search
crates/ql-media      (M3/M4) images, audio
crates/ql-mcp        MCP client for `qwenlake mcp` (rmcp), approval channel, trust/pins
src/main.rs          binary `qwenlake`: TUI + subcommands
```

## 10. Milestones

| | Scope |
|---|---|
| M0 | provider (streaming, tools, reasoning), panes, input editor, queue, `doctor --probe` |
| M1 | core tools + diff pane, sessions & resume, compaction, cost/quota, config |
| M2 | skills + search (M2a keyword, M2b embeddings), history, learnings |
| M3 | media subcommands + skills, background jobs, inline images |
| M4 | voice: push-to-talk ASR, TTS playback, realtime voice front-end |
| M5 | Windows CI, packaging, docs, starter skill pack, public release |

Prototypes:

- **P1** (done): M0 chat loop: streaming, reasoning, queue, cancel, panes, mock + real provider.
- **P2** (done): edit/write + diff pane, markdown, TOML config + layered registry, `doctor --probe`,
  session resume. Live probe 2026-12-05: all 14 text models pass streaming, reasoning parsing,
  tool call + round trip; read→edit→read verified live on qwen3.8-flash, qwen4-max,
  deepseek-v4.1-flash-1017.
- **P3** (done): compaction (structured summary + verbatim user messages + verbatim recent tail,
  step-boundary split, merge on repeat, no-shrink guard, `/compact [focus]`, context meter);
  `!cmd` user shell (output joins context, no turn); keyboard browsing of tool calls (Alt+↑/↓,
  Ctrl+O); parallel `read` calls; system prompt without time-of-day (prompt-cache stability).
  Live eval 2026-12-05 (10 files, forced mid-task compaction ×2): qwen3.8-flash, qwen4-max,
  deepseek-v4.1-flash-1017 all finished correctly with no re-reads and no questions to the user.
- **M2a** (done): `ql-search` (tantivy BM25, code-aware tokenizer, stemming, stop words,
  header + section docs), `ql-skills` (Agent Skills parsing/validation per spec, layers,
  change detection), `skill` tool (search/load/unload/list; loaded state derived from the log;
  unload = ContextEdit; compaction lists skills it removed), turn-start skill hints, built-in
  skills `skill-authoring` and `qwenlake-config`, CLI `qwenlake skill …`, retrieval eval
  (`eval/skills`: 32 skills, 64 positive + 12 negative queries; baseline hit@1 73.4%,
  hit@3 90.6%, MRR 0.817; hint threshold 8.0 keeps 46/47 correct, hints 2/12 negatives).
  Live: qwen3.8-flash, qwen4-max, deepseek-v4.1-flash-1017 discover/load/follow an unknown
  skill; both Qwen models unload it with a note unprompted.
- **History** (done): `ql-memory` (session log parsing, digest + learning files, secret redaction,
  project identity from normalised git remote, persistent incremental tantivy index shared between
  processes, project/recency/digest ranking, git sync), digests by the `digest` role (when a
  session ends), session-start memory hint with digest Outcome/Learned inline, `qwenlake history` and
  `qwenlake learn` CLI, built-in `session-memory` skill, child processes get
  `QWENLAKE_SESSION_ID/PROJECT/MODEL`. Live cross-session eval 2026-12-05 (setting hidden under a
  non-obvious key, decoys match the obvious grep): with memory, session B's first action targets
  the right file on qwen4-max (4→1 exploration steps), qwen3.8-flash (6→3), deepseek-v4.1-flash-1017
  (4→4, extra verification). First hint version (title + pointer only) did not change behaviour;
  inlining digest facts did.
- **M2b** (done): `ql-embed` (pinned HF revisions + SHA-256 verified downloads, ONNX Runtime via
  `ort` statically linked, CLS-pooled normalized embeddings, Ettin cross-encoder with its
  Dense/GELU/LayerNorm/Dense head implemented in Rust, content-hash embedding cache). Measured on
  i7-10610U: granite 89 ms / 123-token text, ettin-68m 52 ms / pair, gte-modernbert 2× granite.
  Eval decided defaults: granite dense-led weighted RRF (BM25 weight 0.5); reranker off by default;
  gte not used. Skills embed all chunks; history embeds session titles, digest goal/outcome/learned
  and learnings (raw turns stay BM25). Background model load + vector attach at session start;
  keyword search until ready. Live cross-session test with embeddings: qwen4-max 14→1,
  deepseek 3→2 exploration steps; first action hits the remembered file.
- **Subagents** (done): `agent` tool (description, task, skills), in-process child cores with fresh
  context, role `subagent` model, step budget, shared library/embedder, child sessions linked via
  `parent_session` and excluded from digests, parallel execution (buffer_unordered, max_parallel),
  cancel propagation, live activity streamed as tool output; `LimitedProvider` caps in-flight
  requests across parent and children. Live 2026-12-05: qwen4-max and qwen3.8-flash parents each
  ran 3 deepseek-v4.1-flash-1017 subagents in parallel (3 concurrent), correct combined result,
  parent context ≤ 5.6k tokens, ~41 s.
- **M3** (done): `ql-media` (image sync, video async submit/poll with backoff, TTS, ASR; data URIs;
  immediate download), CLI `gen image|video|status`, `tts`, `asr` printing `[artifact]` lines,
  per-session artifacts folder via `QWENLAKE_ARTIFACTS`, media roles in the registry, built-in
  skills `image-generation`, `video-generation`, `speech-audio`; vision (`read` on images → image
  parts after the tool batch, downscaled JPEG data URIs, note for non-vision models); inline images
  with ratatui-image (terminal protocol probe, half-block fallback). Live 2026-12-05:
  qwen-image-3.0-pro 1024² in 56 s, wan2.7-image 19 s, wan3.0-video 480P/2 s in 99 s, TTS→ASR round
  trips exact; vision on qwen4-max and qwen3.8-flash; agent loads skill, generates, copies and
  verifies an image with vision. Not done: background jobs pane for video (CLI waits or
  `--detach` + `gen status`); TTS playback (M4).
- **M4** (done): `ql-audio` (cpal capture → 16 kHz mono, playback ← 24 kHz with resampling and
  barge-in clear, WAV), streaming TTS (SSE PCM), in-memory ASR, `ql-voice` realtime client
  (session.update with `delegate` tool, server VAD, audio/transcript/function-call events,
  response.create queued until the current response is done), TUI: F4 dictation into the editor,
  `/speak` spoken replies, `/voice` realtime front end (delegate → agent queue; agent's final answer
  → `[agent result]` → spoken summary; half-duplex echo guard). Live 2026-12-05 with synthetic
  speech: exact transcript, `delegate` with a well-formed task, correct spoken summary of an injected
  result; dictation PCM→ASR exact. Real microphone/speaker devices open (smoke test).
- **Safeguard** (done): `safety.rs` command checker (shell-aware splitting incl. substitutions and
  wrappers; bash and PowerShell rules; path classes catastrophic / unresolved / project root / inside /
  outside; standard/strict/off; allowlist), approval broker shared with subagents, modal UI prompt
  (y/a/n, 0.6 s typing-ahead guard, 5 min timeout = deny). Corpus: ~115 bash + 11 PowerShell cases,
  parsing only. Live: qwen4-max asked → denied → respected and offered alternatives; deepseek declined
  on its own. Compound statements (2026-12-07/08): bash `if/then/else` and loop bodies are checked as
  commands (#33); in PowerShell, script-block braces always delimit commands (also unspaced:
  `if($x){…}`, `&{…}`, `% {…}`, `try {…} catch {…}`, `trap {…}`), an assignment is checked as its
  right-hand side (`$null = Remove-Item …`), and a `foreach (… in <command>)` header as that command.
  Still out of reach: code built at run time (`[scriptblock]::Create(…)`, strings passed to `iex`
  through variables).
- Known gaps: emoji from the Windows emoji picker (Win+.) do not reach the editor (low priority,
  decided 2026-12-07; see §11). On Linux, Shift+Enter needs the kitty keyboard protocol (fallbacks:
  Alt+Enter, Ctrl+J, `\`+Enter); on Windows it works without it.

## 11. Backlog

- **API key in shell commands' environment** (harness review 2026-12-07, F1; decided: no change for now).
  `QWENLAKE_API_KEY` (and `SERPER_API_KEY`) are inherited by every shell command, so `env` dumps,
  tools that print their environment and install scripts can see them. Same-user code can read the
  key from `~/.bashrc` anyway, so removing it only prevents accidental exposure. Option if wanted:
  drop the keys from child environments; `qwenlake` subcommands started by the agent (e.g. `tts`,
  image generation) get the key from the parent through a per-session local channel; suggest a
  0600 key file or the desktop keyring instead of `~/.bashrc`. Note that **session logs are not
  redacted** (corrected 2026-12-07, harness review A3): the JSONL log keeps what was typed and
  every command and its output verbatim, so a key printed by `env` ends up there. Only what is
  derived from the logs is masked (`ql-memory/src/redact.rs`): digests, learnings and the
  history index. Keeping the keys in the environment therefore relies on the session folder
  staying private: on Windows `%LOCALAPPDATA%` is the user's own; on Linux the files get the
  umask's permissions (often readable by other local users).

QwenCloud CLI integration done 2026-12-05:
built-in `qwencloud-account` skill (own content adapted from QwenCloud/qwencloud-ai, Apache-2.0), quota in
the status bar via `qwencloud subscription status` (2026-12-06: `usage summary` reports zeros for Individual plans), generic `safety_confirm` rules + built-in account rules.

Postponed (by the user, 2026-12-05):

| Item | Why postponed / condition |
|---|---|
| Cost / credit estimates per request | cost not important; remaining quota is now shown (status bar, via the QwenCloud CLI) |
| Voice tuning (turn detection, echo cancellation, hold-to-talk, progress cues, playback speed) | needs real-use evaluation first |
| Settings UI | the agent can edit config via the `qwenlake-config` skill on request |

Done 2026-12-05: stream retry (2 retries, backoff, partial discarded); generic background jobs
(shell `background: true`, completion delivered as a Job message, F3 view, `/jobs`, max 4).
Done 2026-12-05: image attachments in user messages (`@path`, dragged paths, Alt+V clipboard via arboard).
Done 2026-12-05: session picker (`/sessions`: filter, digest preview, Enter resumes via a fresh core, Tab inserts digest).
Done 2026-12-05: render cache per conversation item, only visible lines materialized (2000 items: 25 ms → 0.5 ms per frame).
Done 2026-12-05: proposed learnings from digest Learned bullets (`- [subjects] fact`), reviewed via `/learnings` or `qwenlake learn proposed|accept|reject`; never automatic.
Done 2026-12-05: history-hint eval (`qwenlake eval history`, eval/history); hint rule changed to gate 0.79 on best cosine + 0.03 margin, BM25-only threshold 25. Tuned on the same set (no hold-out); revisit with real digests.
Done 2026-12-05: `models refresh` (/models + CDN catalog table + optional `qwencloud models info`; deterministic, no LLM extraction: the catalog is a structured table and docs pages have no stable per-model URL; --probe, --write to models.toml; `meta.ignored_ids`), `models update` (published registry.toml layered between built-in and models.toml, validated, used only if newer), skill note in qwenlake-config.

Done 2026-12-06: web search via serper.dev (`SERPER_API_KEY`): `qwenlake web search|scrape|images`, built-in `web-search` skill
(search procedure, primary sources, citations, untrusted-content rule, credit costs).
Web search — consider later (serper.dev endpoints not in v1): news, scholar, patents, videos, places/maps, shopping,
autocomplete; also lens/reviews if Serper documents them. Search-result caching per session.

Done 2026-12-06: knowledge repo `petrisi/qwenlake-knowledge` (private) with sync; version with commit/date (`--version`, doctor,
session metadata); `audio` cargo feature (default on; `--no-default-features` drops ALSA); Linux release workflow (tag → two
tarballs built on Ubuntu 24.04: glibc 2.39+, because the prebuilt ONNX Runtime needs glibc 2.38+;
older distros would need ORT loaded dynamically or built from source — consider later) and CI on PRs/manual (minutes on private repo).

Done 2026-12-06 (Windows): native MSVC build and tests pass (no CMake/NASM needed; the aws-lc problem was cross-compiling only); shell output fix (lossy decoding, UTF-8 from pwsh, own hidden console per command; PR #1); Windows CI job (windows-2025) and release zip (`.github/scripts/package-windows.ps1`). The prebuilt ONNX Runtime is built with /MD, so `+crt-static` does not link: the zip carries the VC++ runtime DLLs app-local, plus the `DirectML.dll` that ort copies to target/ (the binary imports it; System32 has one on Windows 11, older on Windows 10).

Done 2026-12-07 (Windows): interactive TUI tested in Windows Terminal (pwsh) and cmd.exe. crossterm reads
the Win32 console there: no bracketed paste and no keyboard-enhancement flags, but Shift+Enter is reported
as such. Pastes arrive as a burst of key presses, which `ql-tui/src/paste.rs` folds back into one paste
(multi-line paste, Ctrl+V, right-click paste and image paste tested by the user); AltGr characters
come as Ctrl+Alt and are typed as text. Voice tested by the user: F4 dictation and F6 work. Known limitation,
low priority by the user's decision: an emoji chosen in the Win+. picker does not arrive (Enter in the picker
does nothing in qwenlake; the same picker works in a plain PowerShell prompt). Quit no longer waits up to
2 minutes for the history index when memory is off (it never opens then; runtime shutdown timeout 1 s; PR #5). All 10
starter-pack skills verified on Windows (qwenlake-skills PRs #1–#11).

Essential skills: plan, OS handling and decisions in `docs/SKILLS-PLAN.md` (priorities set by the user).

Open (not yet scheduled): learn model quirks from runtime API errors (e.g. a rejected parameter → proposed `models.toml` note); hold-out set for the history-hint eval from real digests.
