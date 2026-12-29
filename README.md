# [qwenlake](https://www.simol.in/qwenlake)

A terminal agent for coding and system maintenance, built for QwenCloud models and its Token
Plan. One binary for Linux and Windows: it reads and edits your files, runs
commands behind a safeguard, loads skills when a task needs them, and remembers what it learned
across sessions.

![qwenlake fixing a failing test: reasoning, the edit, the test run in the side pane, and the diff](docs/images/fix.png)

- **Coding and system work** with a small toolset (`shell`, `read`, `edit`, `write`, `skill`,
  `agent`), streaming reasoning, diffs in a side pane, and a message queue you can type into while
  the agent works.
- **Skills on demand**: a local semantic search finds the right skill and the agent loads it only
  for the task; a [public skill pack](https://github.com/petrisi/qwenlake-skills) covers images,
  video, data, Android, LXD, desktop automation and more.
- **A safeguard** checks every command before it runs: catastrophic deletes are blocked, risky ones
  ask you first.
- **Background jobs, subagents, memory**: long commands run in the background and report back;
  subagents work in parallel with their own context; session digests and learnings carry over to
  later sessions.
- **Media, vision and voice** on the same key: image and video generation, image understanding,
  dictation, spoken replies and a realtime voice mode.
- **MCP servers as a command**, connected only while a task needs them, with approval per call.

## Quick start

1. Download the release for your system from
   [Releases](https://github.com/petrisi/qwenlake/releases), check its `.sha256`, unpack it, and put
   `qwenlake` on your PATH (details in [Install](#install)).
2. Set your QwenCloud Token Plan key: `export QWENLAKE_API_KEY=sk-sp-…` (PowerShell:
   `$env:QWENLAKE_API_KEY = "sk-sp-…"`).
3. Run `qwenlake doctor` once to check the connection, then `qwenlake` in your project folder.

Optional, for semantic skill search and memory: `qwenlake models install` (local embedding model,
verified download) and `qwenlake skill sync` (the skill pack). Try it offline first with
`qwenlake --mock`, a scripted model that needs no key.

## Contents

[Install](#install) · [Usage](#usage) · [Keys](#keys) · [Configuration](#configuration) ·
[Skills](#skills) · [Safeguard](#safeguard) · [Background jobs](#background-jobs) ·
[Subagents](#subagents) · [Memory across sessions](#memory-across-sessions) ·
[Compaction](#compaction) · [MCP servers](#mcp-servers) · [Media and vision](#media-and-vision) ·
[Voice](#voice) · [Web search](#web-search) · [QwenCloud account](#qwencloud-account) ·
[Building from source](#building-from-source) · [Development](#development) ·
[Disclaimer and license](#disclaimer-and-license)

## Install

**Linux** (x86_64, glibc 2.39+: Ubuntu 24.04, Debian 13, Fedora 40, RHEL 10 or newer): two variants
are attached to each release, `qwenlake-<version>-x86_64-linux.tar.gz` (voice, dictation and
playback; needs ALSA, `libasound2`) and `…-linux-noaudio.tar.gz` (no audio devices, for servers).
Check the `.sha256`, unpack, and put `qwenlake` on your PATH (e.g. `~/.local/bin`).

**Windows** 10/11 x64: `qwenlake-<version>-x86_64-windows.zip`. Unpack the whole folder to a
folder of its own (e.g. `%LOCALAPPDATA%\Programs\qwenlake`) and put that on your PATH: keep the
DLLs next to `qwenlake.exe` (the VC++ runtime and the DirectML that the bundled ONNX Runtime was
built against), and don't unpack it into a shared bin folder, where other programs would load those
DLLs too. The shell tool uses PowerShell 7 (`winget install Microsoft.PowerShell`).

To build it yourself, see [Building from source](#building-from-source).

### Keeping up to date

1. Update qwenlake: a new release, or `git pull` and rebuild. On Windows a running qwenlake's files
   can't be overwritten, but they can be renamed: rename every locked file (`qwenlake.exe`, and in
   the release folder also `DirectML.dll` and the four VC++ DLLs), put the new ones in place, and
   delete the old files once the open sessions are closed. Open sessions keep the old version until
   restarted. In PowerShell, in that folder (the timestamp keeps a second update from colliding with
   files still locked from the first):
   `$t = Get-Date -Format yyyyMMddHHmmss; Get-ChildItem qwenlake.exe, *.dll | Rename-Item -NewName { "$($_.Name).old-$t" }`;
   later `Remove-Item *.old-* -ErrorAction Ignore` (files still in use stay until next time).
2. `qwenlake skill sync`: update the skill packs.
3. `qwenlake models update`: the published model registry (`models refresh` compares it with what
   the providers list now).
4. `qwenlake models status`: after an update that changes the embedding model it shows it as
   missing; then `qwenlake models install`.
5. `qwenlake doctor`: version, system, endpoint and a quick request to the default model
   (`--probe` tests every model).

## Usage

```sh
qwenlake                                # start in the current folder (default model qwen4-max)
qwenlake -m qwen3.8-flash --effort low  # another model, reasoning effort
qwenlake -c                             # continue the last session in this folder
qwenlake -r 17853b                      # resume a session by id prefix
qwenlake --mock                         # offline, scripted model, no key needed
qwenlake doctor [--probe]               # connectivity check; --probe tests every model's capabilities
qwenlake sessions [--here] [--all]      # earlier sessions (--all includes subagents')
qwenlake config                         # create a commented sample config.toml
qwenlake models [install [--reranker] | status | update | refresh]
qwenlake skill paths | list | search <q> | show <name> | validate [dir] | eject <name> | sync
qwenlake history search <q> [--here] | show <id> [--full] | digest <id>|--missing | reindex | paths
qwenlake learn add "<fact>"|- --subject a,b [--host h] [--scope project] | search | list | verify | rm
qwenlake mcp servers | tools <server> | schema <server> <tool> | call <server> <tool> '<json>'
qwenlake gen image "<prompt>" [--size 1024*1024] [--image ref.png] [--model wan2.7-image]
qwenlake gen video "<prompt>" [--resolution 720P] [--duration 5] [--image first.png] [--detach]
qwenlake tts "<text>" [--voice longanlingxin] [--out file.mp3]
qwenlake asr recording.mp3 [--language en]
qwenlake web search "<query>" | scrape <url> | images "<query>"
```

`QWENLAKE_BASE_URL` overrides the endpoint (default: the Token Plan host
`token-plan.maas.qwencloudapi.com`).

## Keys

| Key | Action |
|---|---|
| Enter | send (queued if the agent is busy) |
| Alt+Enter / Ctrl+J / `\` then Enter | newline (Shift+Enter only in terminals with the kitty keyboard protocol, and on Windows, where it is the one to use: Windows Terminal takes Alt+Enter for fullscreen) |
| Esc | cancel the current step (stream or tool) |
| ↑ on empty input | pull the last queued message back for editing |
| Enter on empty input | resume a queue paused by cancel |
| PgUp / PgDn / mouse wheel | scroll (side pane scrolls when the mouse is over it) |
| F2 | toggle side pane; click `[x]` to close; click a tool line to inspect it. File edits open it automatically with the diff (until you close it) |
| Shift+← / Shift+→ | previous / next tool in side pane |
| Alt+↑ / Alt+↓ | browse tool calls (selected call shown in side pane; Esc stops browsing) |
| Ctrl+O | expand / collapse the selected (or latest) tool call inline |
| `!cmd` | run `cmd` in the project directory; output is added to the agent's context (no turn is started) |
| Ctrl+R | show / hide reasoning |
| Ctrl+C | clear input → cancel → quit (press twice) |
| F3 | background jobs view |
| Alt+V / `/paste` | attach an image from the clipboard; `@path` in a message attaches a file |
| F4 | dictate (press again to stop) |
| F6 / `/voice` | realtime voice mode |
| `/speak` | read replies aloud |
| `/learnings` | review facts proposed from session digests: Space toggles, Enter records the checked ones and dismisses the rest |
| `/sessions` | browse earlier sessions: type to filter, Enter switches to one, Tab puts its digest into your input |
| `/model [id]`, `/compact [focus]`, `/clear`, `/help`, `/quit` | commands |

## Configuration

`qwenlake config` writes a commented sample `config.toml` (model, effort, base_url, api_key_env,
shell, sessions_dir, max_concurrency, compact_at, keep_recent_tokens, safety, skill packs, memory,
voice). Model registry overrides go in `models.toml` (same schema as
`crates/ql-provider/registry.toml`; entries merge by id, `[roles.night]` overrides apply
22:00–08:00 UTC+8). Session logs (JSONL) are written to the sessions folder (`--no-save` to
disable).

| | Linux | Windows | macOS |
|---|---|---|---|
| config (`config.toml`, `models.toml`, `registry.toml`, `mcp.json`, `mcp-trust.json`, `skills\`) | `~/.config/qwenlake` | `%APPDATA%\qwenlake` | `~/Library/Application Support/qwenlake` |
| data (`sessions`, `skill-packs`, `models`, `artifacts`, `knowledge`) | `~/.local/share/qwenlake` | `%LOCALAPPDATA%\qwenlake` | `~/Library/Application Support/qwenlake` |
| cache (`embeddings`, `history-index`) | `~/.cache/qwenlake` | `%LOCALAPPDATA%\qwenlake` (same folder as data) | `~/Library/Caches/qwenlake` |

Other paths in this README are the Linux ones; `qwenlake config`, `qwenlake skill paths` and
`qwenlake history paths` print the actual ones. On Unix the data and cache folders are private to
your user (0700) and session logs are 0600, since logs keep commands and their output verbatim.

## Skills

![The image-processing skill suggested, loaded and followed for an icon task](docs/images/skill.png)

Skills use the [Agent Skills](https://agentskills.io/specification) format: a folder named after
the skill with a `SKILL.md` (YAML frontmatter `name`, `description`, optional `metadata` with
`tags` and `pinned`) plus optional `scripts/`, `references/`, `assets/`. The agent uses one `skill`
tool: `search`, `load`, `unload` (with an optional note kept in context), `list`. Loaded skills and
their size are shown in the status bar; unloading replaces the skill text in the context with a
stub. New or edited skills are picked up automatically.

- **Sources**, later wins on a name clash: built-in (in the binary) → skill packs →
  user (`skill_dirs`, default `<config dir>/skills`) → project (`.qwenlake/skills`).
  `qwenlake skill sync` clones or updates the configured packs (default: the public
  [qwenlake-skills](https://github.com/petrisi/qwenlake-skills) repo).
- **OS-specific parts**: `platform/linux.md`, `platform/windows.md` (only the current OS's part is
  used), `platforms`, `requires-bins`/`requires-env` (shown as "needs X") and `verified-<os>`
  metadata; see the built-in `skill-authoring` skill.
- **Hints**: when a turn starts, qwenlake may suggest a skill to the agent (`skill_hints = false`
  to disable): a skill named in the message, or one that matches a message of 3+ content words
  clearly better than generic everyday tasks.
- **Search** is hybrid: local embeddings (IBM granite-embedding-english-r2, int8 ONNX, on the CPU)
  lead, and tantivy BM25 (code-aware tokenizer, stemming, stop words) is fused in with weight 0.5.
  Without the model installed, search is BM25 only. Measurements are in
  [Development](#development).

## Safeguard

![The safeguard asking before a recursive delete outside the project folder](docs/images/guard.png)

Every shell command the agent (or a subagent) wants to run is parsed (quotes, `;`/`&&`/`|`,
`$(…)`, `if`/`for`/`while` blocks, `sudo`/`env`/`xargs`/`bash -c`/`find -exec`, PowerShell
`iex`/`-EncodedCommand`/`cmd /c`) and checked before it runs:

| verdict | examples | what happens |
|---|---|---|
| block | `rm -rf` on `/`, `~`, `$HOME`, system folders, `..`; `--no-preserve-root`; `mkfs`, `wipefs`, `dd of=/dev/sdX`; recursive `chmod`/`chown` of `/`; `find / -delete`; fork bombs; PowerShell `Remove-Item -Recurse` on `C:\`, `Format-Volume`, `Clear-Disk`; deleting shadow copies, backups or boot entries | not run; the agent is told not to work around it |
| confirm | `rm -rf` outside the project folder or of the project itself; `rm -rf $VAR/…` (unresolved variable); force-push/delete of main; `git clean -fdx`; `git reset --hard` with uncommitted changes; `DROP DATABASE`; stopping sshd/networking; reboot; registry deletes | a prompt: **y** allow once, **a** allow for the session, **n**/Esc deny (5 min timeout = deny) |
| allow | everything else, including `rm -rf` inside the project folder (`target`, `node_modules`, `build/*`) | runs |

`safety = "strict"` also confirms any recursive delete, `sudo`, package removal and overwriting
files outside the project; `safety = "off"` disables it; `safety_allow = ["rm -rf /scratch/*"]` adds
exceptions (applied per command); `safety_confirm = ["terraform destroy*"]` adds your own
confirmation rules (built-in rules confirm account-changing `qwencloud` commands: payment methods,
purchases, support tickets, logout, config/plugin changes). Your own `!cmd` commands are not
checked. This is a guard against accidents, not a sandbox: a script that deletes files internally
is not inspected, so snapshots and git remain the real safety net.

## Background jobs

![A background job finishing and the agent reporting its result](docs/images/jobs.png)

The agent can run any shell command as a background job (`"background": true`): long builds, test
suites, dev servers, `qwenlake gen video …`. It gets a job id immediately and keeps working; when
the job ends, its exit status and last output arrive as a message at the next step (or start a
turn when idle), with no polling. Up to 4 jobs run at once (default timeout 2 hours); output is
logged to the session's artifacts folder; jobs are stopped when qwenlake exits. F3 shows the jobs
with live output, `/jobs` lists them, `/jobs cancel N` stops one. Background commands go through the
safeguard like any other.

A dropped connection mid-response is retried (up to 2 times, with backoff); the partial output is
discarded.

## Subagents

The `agent` tool delegates a self-contained task to a child agent with a fresh context and the same
tools (no nested subagents). The parent receives only the child's final report, so exploration,
large logs and large skills (passed via `skills`) stay out of the parent's context. Several agent
calls in one step run in parallel. Children use the registry role `subagent` (default
deepseek-v4.1-flash-1214), have a step budget (`subagent_max_steps`, default 40), share the skill
library and embedder, are cancelled with Esc, and log to their own session (linked by
`parent_session`, excluded from digests and from `-c`). All model requests, parent and children,
share one in-flight cap (`max_concurrency`, default 3, matching the Token Plan Standard tier). In
the UI each agent call streams its child's activity; the side pane shows the activity and the
report.

## Memory across sessions

| Kind | Where | Written |
|---|---|---|
| Session logs | `sessions_dir` (local JSONL) | always |
| Digests | `knowledge_dir/digests/YYYY/MM/` (markdown) | when a session ends |
| Learnings | `knowledge_dir/learnings/` (one fact per file) | by the agent via `qwenlake learn add`, or proposed from digests and accepted by you |

`knowledge_dir` defaults to `~/.local/share/qwenlake/knowledge`; point it at a git clone of a
private repository to share memory between machines (pull at start, commit and push on exit). The
search index is a local cache, updated incrementally. Secrets are masked before anything is
digested, indexed or committed; the session logs themselves are kept verbatim.

On the first message of a session, matching learnings and the Outcome/Learned sections of the best
matching digests are put into the agent's context (`history_hints`). The built-in `session-memory`
skill teaches the agent to search history and record learnings. Exiting writes the session digest
(Ctrl+C skips it) and prints the tokens it used, which are also recorded in the session log. Sessions
that crashed or skipped it are counted at the next start; `qwenlake history digest --missing` writes
theirs. qwenlake makes no digest requests at start or while idle.

The digest is asked for in the session's own context, with one final message, so nothing is cut
whatever the session's length. The session's own model writes it, usually from mostly cached tokens
(after a long pause the cache may have expired). `qwenlake history digest` rebuilds the context from
the log and uses the `digest` role model. An unusable answer gets one more try. Details that a
compaction summary left out are not in the digest.

**Proposed learnings**: each digest lists durable facts under "Learned". They are offered for review
(`/learnings` in the TUI, or `qwenlake learn proposed | accept <key>… | reject <key>…`); nothing is
recorded without your choice. Proposals similar to an existing learning are flagged and unchecked
by default. Review state is kept in the knowledge folder, so a proposal is not offered again on
another machine.

## Compaction

When the context reaches `compact_at` (default 160k tokens, at most 75% of the model window), at
the next step boundary the `compact` role model (default qwen3.8-flash) summarizes older steps into
fixed sections: Goal, Current state, Next steps, Key facts, Files, Decisions, Dead ends, Open
questions. The model then sees the summary, all user messages verbatim (budgeted), and the most
recent steps verbatim (`keep_recent_tokens`), and continues the turn. Repeated compactions merge the
earlier summary; one that would not shrink the context is discarded. `/compact [focus]` runs it
manually. The full history stays in the session log.

## MCP servers

[MCP](https://modelcontextprotocol.io) servers are used through `qwenlake mcp` and the built-in `mcp`
skill, not as permanent tools: each command connects, lists or calls, and disconnects, so no
server's tool list sits in the agent's context. Servers are configured in `mcp.json`
(`mcpServers`, the Claude Desktop / VS Code format, `${VAR}` substitution), stdio or HTTP.

- **Approval per call** until you trust a server (`qwenlake mcp trust <server>`, asked in the TUI).
  Trust follows the server's identity (command, arguments, environment as written, or URL), so a
  changed entry is untrusted again; tool definitions are pinned, and a changed definition is shown
  as a diff for approval.
- Stdio servers get a minimal environment (no API keys), their whole process tree is stopped on
  disconnect, and their log goes to a file; results are marked as untrusted data and large ones are
  saved to the artifacts folder.
- The agent asks before adding or changing an entry in `mcp.json`, and the safeguard confirms
  writes to it.

## Media and vision

![An image generated with qwen-image-3.0-pro, shown inline and in the side pane](docs/images/media.webp)

*Shown as in a terminal with graphics support (kitty, WezTerm, foot, iTerm2); other terminals get a
coloured half-block preview.*

All media models run on the same Token Plan key: images (qwen-image-3.0-pro, wan2.7-image/-pro),
video (wan3.0-video, happyhorse-1.1-t2v/i2v), text-to-speech (qwen-audio-3.0-tts-plus) and speech
recognition (qwen-audio-3.0-asr-flash). Results are downloaded immediately into the session's
artifacts folder, and the CLI prints `[artifact] <path>`. The agent uses them through built-in
skills (`image-generation`, `video-generation`, `speech-audio`); defaults are registry roles
`image`, `video`, `tts`, `asr`.

Attach images to a message with `@path/to/image.png`, by dragging a file into the terminal, or with
Alt+V (`/paste`) from the clipboard; `/detach` clears them. `read` on an image file shows it to the
model (downscaled to ≤1280 px). Images are drawn inline with kitty, sixel or iTerm2 graphics when
the terminal supports them, coloured half-blocks otherwise (`QWENLAKE_GRAPHICS=off` forces
half-blocks).

## Voice

| | how | model |
|---|---|---|
| Dictation | F4 starts recording, F4 again stops; the transcript lands in the input box to review | qwen-audio-3.0-asr-flash |
| Spoken replies | `/speak` toggles; each final answer is read aloud as it streams (code blocks skipped); Esc stops | qwen-audio-3.0-tts-plus |
| Voice mode | `/voice` or F6: talk naturally; the realtime model chats and hands work to the agent with a `delegate` tool, then speaks a summary of the agent's result | qwen-audio-3.0-realtime-plus |

Voice mode is half-duplex by default (the microphone is muted while the assistant speaks); with
headphones set `voice_full_duplex = true` to interrupt it by talking. Audio uses cpal (ALSA/PipeWire
on Linux, WASAPI on Windows, CoreAudio on macOS). Config: `voice`, `voice_language`, `tts_voice`,
`realtime_voice`, `voice_full_duplex`, `voice_turn_detection`.

## Web search

`qwenlake web search "<query>" [--recent day|week|month|year] [-n 8]`, `qwenlake web scrape <url>`
(page as markdown) and `qwenlake web images "<query>" [--download N]` use
[serper.dev](https://serper.dev) (set `SERPER_API_KEY`; 2,500 free queries on signup). The built-in
`web-search` skill teaches the agent when to search, to read primary sources, to cite URLs, and to
treat page content as untrusted.

## QwenCloud account

The built-in `qwencloud-account` skill uses the official QwenCloud CLI
(`npm install -g @qwencloud/qwencloud-cli`, browser login with `!qwencloud auth login`) for
read-only account information: Token Plan credits and reset date, subscription, usage and billing,
the model catalog, and documentation search. When the CLI is installed and logged in, the status
bar shows `credits N% left · resets <date>`. Account changes are out of scope.

## Building from source

Rust stable (edition 2024); on Linux `libasound2-dev` for the audio variant; on Windows the MSVC
toolchain from **Visual Studio 2022** Build Tools (MSVC 14.4x) with the C++ workload.

```sh
cargo install --path . --locked                         # full build into ~/.cargo/bin
cargo install --path . --locked --no-default-features   # without audio devices (no ALSA)
qwenlake --version                                      # version (commit, date); --version adds target and profile
```

**Windows notes.**

- **Visual Studio 2019 can't link it.** VS 2019 (MSVC 14.29) is too old for the STL that the
  prebuilt ONNX Runtime needs. The build ends in about a hundred `LNK2019`/`LNK2001` errors from
  `libort_sys`, such as `unresolved external symbol __std_find_trivial_1` or
  `__std_minmax_element_8`.
- **Install the VS 2022 Build Tools** with the C++ workload:
  `winget install Microsoft.VisualStudio.2022.BuildTools --override "--quiet --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"`.
  Rust uses the newest Visual Studio that has the C++ tools, so VS 2019 can stay.
- **VS 2022 without the C++ workload doesn't count**: the build quietly uses VS 2019 and fails as
  above.
  - Check with `vswhere -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`
    (in `%ProgramFiles(x86)%\Microsoft Visual Studio\Installer`).
  - To add the tools to an existing VS 2022, from the same Installer folder:
    `setup.exe modify --installPath <VS 2022 folder> --add Microsoft.VisualStudio.Component.VC.Tools.x86.x64 --add Microsoft.VisualStudio.Component.Windows11SDK.26100 --passive`.
- **`cargo install` copies only `qwenlake.exe`**, which then uses the VC++ runtime and
  `DirectML.dll` installed in Windows. Current Windows 11 has a recent enough DirectML; Windows 10
  may not: its `System32\DirectML.dll` can be older than the one ONNX Runtime was built against.
  On Windows 10, or to be independent of what Windows has, build the release folder instead and
  install it as described in [Install](#install):

```powershell
cargo build --release --locked
pwsh .github/scripts/package-windows.ps1 -Name local   # → dist\qwenlake-local-x86_64-windows\ (+ .zip)
```

## Development

```sh
cargo test --workspace
# live API tests (use a few plan credits)
QL_LIVE_MODEL=qwen4-max cargo test -p ql-core --test live -- --ignored --nocapture
# skill discovery: search → load → follow → unload
QL_LIVE_MODEL=qwen3.8-flash cargo test -p ql-core --test live live_skill -- --ignored --nocapture
# vision and media: read an image; generate an image via skill + CLI and check it with vision
QL_LIVE_MODEL=qwen4-max cargo test -p ql-core --test live live_vision -- --ignored --nocapture
cargo build && cargo test -p ql-core --test live live_agent_generates -- --ignored --nocapture
# voice: synthetic speech → realtime session → delegate call → spoken summary; dictation path
cargo test -p ql-voice --test live -- --ignored --nocapture
# subagents: parent fans out one subagent per service in parallel and combines the reports
QL_LIVE_MODEL=qwen4-max cargo test -p ql-core --test live live_subagents -- --ignored --nocapture
# cross-session memory: session A explores, session B must go straight to the remembered file
cargo build && QL_LIVE_MODEL=qwen4-max cargo test -p ql-core --test live live_cross -- --ignored --nocapture
# compaction continuity eval (QL_FILES, QL_COMPACT_AT adjustable)
QL_LIVE_MODEL=qwen3.8-flash cargo test -p ql-core --test live live_compaction -- --ignored --nocapture
```

CI (`ci.yml`) runs on pull requests and by hand, on Linux and Windows. Releases: pushing a tag
`vX.Y.Z` makes `.github/workflows/release.yml` build, test and publish both Linux tarballs and the
Windows zip (`.github/scripts/package-windows.ps1`, also runnable locally). The design and its
decisions are in [docs/DESIGN.md](docs/DESIGN.md).

### Evaluations

**Skill search** (`qwenlake eval skills`; `eval/skills`: 32 skills, 80 queries including 16
exact-token ones; i7-10610U):

| mode | hit@1 | hit@3 | MRR | ms/query |
|---|---|---|---|---|
| BM25 | 76.2% | 91.2% | 0.835 | 0.3 |
| dense (granite) | 97.5% | 98.8% | 0.981 | 15 |
| **dense + BM25 ×0.5 (default)** | 96.2% | 100% | 0.975 | 16 |
| equal-weight RRF | 87.5% | 97.5% | 0.926 | 15 |
| hybrid + Ettin-68m rerank | 92–94% | 97% | ~0.95 | 1800–2600 |

The reranker is optional (`models install --reranker`, `eval --compare`); it was slower and less
accurate here.

**Skill hints** (`qwenlake eval hints`; `eval/hints/messages.toml`: messages modelled on real
sessions plus generic and clear skill requests; `heldout.toml`: messages written after tuning). A
similarity threshold alone fails on short or generic messages ("commit and push", "run security
upgrades" score 0.72–0.79 against broad skill descriptions, like real matches), so a skill must also
beat the closest of a set of generic task sentences by 0.02 cosine:

| rule (14 skills) | useful | missed | false hints | skills shown |
|---|---|---|---|---|
| cosine ≥ 0.74, up to 2 skills (old) | 21 / 22 | 1 | 19 / 34 | 71 |
| named, 3+ words, generic margin 0.02, 1 skill | 19 / 22 | 3 | 0 / 34 | 21 |
| held-out set, old | 9 / 10 | 0 (1 wrong skill) | 4 / 12 | 22 |
| held-out set, new | 7 / 10 | 2 (1 wrong skill) | 0 / 12 | 9 |

**Learning duplicates** (`qwenlake eval dedup`; `eval/dedup/pairs.toml`): facts are compared by
meaning (embedding cosine ≥ 0.89) after removing dates, versions and hashes, or by word overlap
(≥ 0.30) without the model. On 75 same-subject pairs from a real store: 1 false alarm; the old
keyword check flagged distinct facts that shared only boilerplate.

**History hints** (`qwenlake eval history`; synthetic corpus in `eval/history`: 40 digests, 12
learnings, 50 positive and 16 negative opening messages, including near-duplicate topics):

| history hint rule | useful hints | off-topic queries hinted | unrelated items per hint |
|---|---|---|---|
| cosine ≥ 0.75 per item (old) | 100% | 6/16 | 1.4 |
| **best ≥ 0.79, items within 0.03 of best** | 98% | 1/16 | 0.1 |
| keyword only, BM25 ≥ 10 (old) | 96% | 15/16 | 2.1 |
| **keyword only, BM25 ≥ 25** | 90% | 2/16 | 0.6 |

Ranking: dense + BM25 puts a useful item first for 96% of queries (BM25 alone 88%). Embeddings are
cached by content hash; models live in the data folder's `models` (`QWENLAKE_MODELS_DIR`
overrides). ONNX Runtime is linked statically.

## Disclaimer and license

qwenlake is an independent project. It is not made, endorsed or supported by QwenCloud or Alibaba
Cloud; product and model names belong to their owners. Use it with your own account and within
your plan's terms (the Token Plan is for interactive use).

Licensed under the [Apache License, Version 2.0](LICENSE).
