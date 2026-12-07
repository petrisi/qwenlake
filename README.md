# qwenlake

Interactive terminal agent harness for QwenCloud (coding + system maintenance). See
[docs/DESIGN.md](docs/DESIGN.md) for the design and decisions.

Status: **M4 voice**: full minimal toolset (`shell`, `read`, `edit`, `write`, `skill`, `agent`), skill
library, cross-session memory, local semantic search, on top of prototype P3: streaming agent loop with reasoning; tools `shell`, `read`, `edit`, `write`;
message queue injected at step boundaries; cancel; automatic context compaction; `!cmd` user shell;
markdown rendering; diffs in the side pane; keyboard browsing of tool calls; TOML config + model
registry; session resume; `doctor --probe`.

## Install

Release tarballs (Linux x86_64, glibc 2.39+: Ubuntu 24.04, Debian 13, Fedora 40, RHEL 10 or newer) are attached
to GitHub releases in two variants: `qwenlake-<version>-x86_64-linux.tar.gz` (voice, dictation and
playback; needs ALSA, `libasound2`) and `…-linux-noaudio.tar.gz` (no audio devices, for servers).
Check the `.sha256`, unpack, and put `qwenlake` on your PATH (e.g. `~/.local/bin`).

Windows 10/11 x64: `qwenlake-<version>-x86_64-windows.zip`. Unpack the whole folder and put it on
your PATH: keep the DLLs next to `qwenlake.exe` (the VC++ runtime and the DirectML that the bundled
ONNX Runtime was built against). The shell tool uses PowerShell 7 (`winget install Microsoft.PowerShell`).

From source (Rust stable, edition 2024; on Linux `libasound2-dev` for the audio variant; on Windows
the MSVC toolchain from **Visual Studio 2022** Build Tools (MSVC 14.4x; CI and the release use the
windows-2025 runner) with the C++ workload):

```sh
cargo install --path . --locked                         # full build into ~/.cargo/bin
cargo install --path . --locked --no-default-features   # without audio devices (no ALSA)
qwenlake --version                                      # 0.1.1 (commit, date); --version adds target and profile
```

Visual Studio 2019 (MSVC 14.29) can't link it: the prebuilt ONNX Runtime needs a newer STL, and
the build ends in about a hundred `LNK2019`/`LNK2001` errors from `libort_sys` such as
`unresolved external symbol __std_find_trivial_1` or `__std_minmax_element_8`. Install the VS 2022
Build Tools with the C++ workload (`winget install Microsoft.VisualStudio.2022.BuildTools --override
"--quiet --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"`); Rust uses the
newest Visual Studio that has the C++ tools, so VS 2019 can stay. A VS 2022 *without* the C++
workload doesn't count: the build quietly uses VS 2019 and fails as above. Check with
`vswhere -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property
installationPath` (in `%ProgramFiles(x86)%\Microsoft Visual Studio\Installer`). To add the tools
to an existing VS 2022: `setup.exe modify --installPath <VS 2022 folder> --add
Microsoft.VisualStudio.Component.VC.Tools.x86.x64 --add Microsoft.VisualStudio.Component.Windows11SDK.26100 --passive`
(`setup.exe` is in the same Installer folder).

`cargo install` on Windows copies only `qwenlake.exe`; it then uses the VC++ runtime and
`DirectML.dll` installed in Windows. Current Windows 11 has a recent enough DirectML; **Windows 10
may not** (its `System32\DirectML.dll` can be older than the one ONNX Runtime was built against;
from 2021 on one tested Windows 10). On Windows 10, or
to be independent of what Windows has, build the release folder instead:

```powershell
cargo build --release --locked
pwsh .github/scripts/package-windows.ps1 -Name local   # → dist\qwenlake-local-x86_64-windows\ (+ .zip)
```

Copy that folder somewhere of its own (e.g. `%LOCALAPPDATA%\Programs\qwenlake`) and put it on PATH.
Don't unpack it into a shared bin folder: the VC++ DLLs next to `qwenlake.exe` would also be loaded
by unrelated programs there.

Releases: push a tag `vX.Y.Z` → `.github/workflows/release.yml` builds, tests and publishes both
tarballs and the Windows zip (`.github/scripts/package-windows.ps1`, also runnable locally after
`cargo build --release`). CI (`ci.yml`) runs on pull requests and by hand, on Linux and Windows.

## Build & run

```sh
cargo build --release

# Offline, no API key needed (scripted mock model)
./target/release/qwenlake --mock

# Real QwenCloud Token Plan
export QWENLAKE_API_KEY=sk-sp-...          # Token Plan key
# export QWENLAKE_BASE_URL=...             # optional, defaults to token-plan.maas.qwencloudapi.com
./target/release/qwenlake doctor           # tiny connectivity check
./target/release/qwenlake                  # default model qwen4-max
./target/release/qwenlake -m qwen3.8-flash --effort low
./target/release/qwenlake -c               # continue the last session in this directory
./target/release/qwenlake -r 17853b        # resume a session by id prefix
./target/release/qwenlake sessions [--here]
./target/release/qwenlake models           # effective registry and roles
./target/release/qwenlake doctor --probe   # probe every model: streaming, reasoning, tools, effort
./target/release/qwenlake config           # create ~/.config/qwenlake/config.toml (commented sample)
./target/release/qwenlake skill paths|list|search <q>|show <name>|validate [dir]|eject <name>
./target/release/qwenlake eval skills --library eval/skills/library --set eval/skills/queries.toml [--compare granite]
./target/release/qwenlake models install [--reranker] | status   # local search models (verified downloads)
./target/release/qwenlake gen image "<prompt>" [--size 1024*1024] [--image ref.png] [--model wan2.7-image]
./target/release/qwenlake gen video "<prompt>" [--resolution 720P] [--duration 5] [--image first.png] [--detach]
./target/release/qwenlake gen status <task_id> [--wait]
./target/release/qwenlake tts "<text>" [--voice longanlingxin] [--out file.mp3]
./target/release/qwenlake asr recording.mp3 [--language en]
./target/release/qwenlake history search <q> [--here] | show <id> [--full] | digest <id>|--missing | reindex | paths
./target/release/qwenlake learn add "<fact>" --subject a,b [--host h] [--scope project] [--update id] | search | list | verify | rm
```

Configuration: `~/.config/qwenlake/config.toml` (model, effort, base_url, api_key_env, shell,
sessions_dir, max_concurrency, compact_at, keep_recent_tokens). Model registry overrides: `~/.config/qwenlake/models.toml`
(same schema as `crates/ql-provider/registry.toml`; entries merge by id, `[roles.night]`
overrides apply 22:00–08:00 UTC+8).

Session logs (JSONL) go to `~/.local/share/qwenlake/sessions/` (`--no-save` to disable).

### File locations

Paths in this README are the Linux ones. `qwenlake config`, `qwenlake skill paths` and
`qwenlake history paths` print the actual paths on any system.

| | Linux | Windows | macOS |
|---|---|---|---|
| config (`config.toml`, `models.toml`, `registry.toml`, `mcp.json`, `mcp-trust.json`, `skills\`) | `~/.config/qwenlake` | `%APPDATA%\qwenlake` | `~/Library/Application Support/qwenlake` |
| data (`sessions`, `skill-packs`, `models`, `artifacts`, `knowledge`) | `~/.local/share/qwenlake` | `%LOCALAPPDATA%\qwenlake` | `~/Library/Application Support/qwenlake` |
| cache (`embeddings`, `history-index`) | `~/.cache/qwenlake` | `%LOCALAPPDATA%\qwenlake` (same folder as data) | `~/Library/Caches/qwenlake` |

### Keeping up to date

1. Update qwenlake: a new release, or `git pull` and rebuild as above. On Windows a running
   qwenlake's files can't be overwritten, but they can be renamed: rename every locked file
   (`qwenlake.exe`, and in the release folder also `DirectML.dll` and the four VC++ DLLs), put the
   new ones in place, and delete the old files once the open sessions are closed. Open sessions
   keep the old version until restarted. In PowerShell, in that folder (the timestamp keeps a
   second update from colliding with files still locked from the first):
   `$t = Get-Date -Format yyyyMMddHHmmss; Get-ChildItem qwenlake.exe, *.dll | Rename-Item -NewName { "$($_.Name).old-$t" }`;
   later `Remove-Item *.old-* -ErrorAction Ignore` (files still in use stay until next time).
2. `qwenlake skill sync`: update the skill packs.
3. `qwenlake models update`: the published model registry (`models refresh` compares it with
   what the providers list now).
4. `qwenlake models status`: after an update that changes the embedding model it shows it as
   missing; then `qwenlake models install`.
5. `qwenlake doctor`: version, system, endpoint and a quick request to the default model
   (`--probe` tests every model).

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
| `qwenlake models refresh [--probe] [--write]` | compare the registry with `/models` and the QwenCloud catalog; add new chat models to `models.toml` |
| `qwenlake models update` | fetch the published registry snapshot (`registry.toml`, used when newer than the built-in one) |
| `/sessions` | browse earlier sessions: type to filter, Enter switches to one, Tab puts its digest into your input |
| `/model [id]`, `/compact [focus]`, `/clear`, `/help`, `/quit` | commands |

## Tests

```sh
cargo test --workspace
# live API tests (uses a few plan credits)
QL_LIVE_MODEL=qwen4-max cargo test -p ql-core --test live -- --ignored --nocapture
# skill discovery: search → load → follow → unload (QL_HINTS=1 enables turn-start hints)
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

## Skills

Skill packs: `qwenlake skill sync` clones or updates the configured packs (default: the public
[qwenlake-skills](https://github.com/petrisi/qwenlake-skills) repo) into
`~/.local/share/qwenlake/skill-packs/`. Precedence: built-in < packs < user < project.
Skills can carry OS-specific parts (`platform/linux.md`, `platform/windows.md`; only the current
OS's part is used), `platforms`, `requires-bins`/`requires-env` (shown as "needs X") and
`verified-<os>` metadata; see the built-in `skill-authoring` skill.

Skills use the [Agent Skills](https://agentskills.io/specification) format: a folder named after
the skill with a `SKILL.md` (YAML frontmatter `name`, `description`, optional `metadata` with
`tags` and `pinned`) plus optional `scripts/`, `references/`, `assets/`.

Library layers, later wins on name clash: built-in (in the binary) → user (`skill_dirs`, default
`<config dir>/skills`) → project (`.qwenlake/skills`). The agent uses one `skill` tool:
`search`, `load`, `unload` (with an optional note kept in context), `list`. Loaded skills and their
size are shown in the status bar; unloading replaces the skill text in the context with a stub.
New or edited skills are picked up automatically. When a turn starts, qwenlake may suggest a skill
to the agent (`skill_hints = false` to disable): a skill named in the message, or one that matches
a message of 3+ content words clearly better than generic everyday tasks (`crates/ql-core/src/hints.rs`).

Search is hybrid: local embeddings (IBM granite-embedding-english-r2, int8 ONNX, CPU) lead, and
tantivy BM25 (code-aware tokenizer, stemming, stop words) is fused in with weight 0.5 (weighted
RRF). Without the model installed, search is BM25 only. Results on `eval/skills` (32 skills, 80
queries incl. 16 exact-token ones; i7-10610U):

| mode | hit@1 | hit@3 | MRR | ms/query |
|---|---|---|---|---|
| BM25 | 76.2% | 91.2% | 0.835 | 0.3 |
| dense (granite) | 97.5% | 98.8% | 0.981 | 15 |
| **dense + BM25 ×0.5 (default)** | 96.2% | 100% | 0.975 | 16 |
| equal-weight RRF | 87.5% | 97.5% | 0.926 | 15 |
| hybrid + Ettin-68m rerank | 92–94% | 97% | ~0.95 | 1800–2600 |

The reranker is optional (`models install --reranker`, `eval --compare`); it was slower and less
accurate here.

Skill hints are tuned with `qwenlake eval hints` (`eval/hints/messages.toml`: 63 messages modelled
on real sessions plus generic and clear skill requests; `heldout.toml`: 22 messages written after
tuning). A similarity threshold alone fails on short or generic messages ("commit and push",
"run security upgrades" score 0.72–0.79 against broad skill descriptions, like real matches), so a
skill must also beat the closest of ~23 generic task sentences by 0.02 cosine:

| rule (14 skills) | useful | missed | false hints | skills shown |
|---|---|---|---|---|
| cosine ≥ 0.74, up to 2 skills (old) | 21 / 22 | 1 | 19 / 34 | 71 |
| named, 3+ words, generic margin 0.02, 1 skill | 19 / 22 | 3 | 0 / 34 | 21 |
| held-out set, old | 9 / 10 | 0 (1 wrong skill) | 4 / 12 | 22 |
| held-out set, new | 7 / 10 | 2 (1 wrong skill) | 0 / 12 | 9 |

The duplicate check of `learn add` is tuned with `qwenlake eval dedup` (`eval/dedup/pairs.toml`:
restatements and distinct facts sharing subject and boilerplate). It compares the facts' meaning
(embedding cosine ≥ 0.89) after removing dates, versions and hashes, or word overlap (≥ 0.30)
without the model; subjects aren't compared. On 75 same-subject pairs from a real store: 1 false
alarm; the old keyword check flagged distinct facts that shared only boilerplate.

History hints are tuned with `qwenlake eval history` (synthetic corpus in `eval/history`: 40 digests,
12 learnings, 50 positive and 16 negative opening messages, including near-duplicate topics):

| history hint rule | useful hints | off-topic queries hinted | unrelated items per hint |
|---|---|---|---|
| cosine ≥ 0.75 per item (old) | 100% | 6/16 | 1.4 |
| **best ≥ 0.79, items within 0.03 of best** | 98% | 1/16 | 0.1 |
| keyword only, BM25 ≥ 10 (old) | 96% | 15/16 | 2.1 |
| **keyword only, BM25 ≥ 25** | 90% | 2/16 | 0.6 |

Ranking: dense + BM25 puts a useful item first for 96% of queries (BM25 alone 88%). Embeddings are cached by content hash
(`~/.cache/qwenlake/embeddings`); models live in `~/.local/share/qwenlake/models`
(`QWENLAKE_MODELS_DIR` overrides). ONNX Runtime is linked statically.

## Media and vision

All media models run on the same Token Plan key (DashScope-native endpoints on the Token Plan host):
images (qwen-image-3.0-pro, wan2.7-image/-pro; sync), video (wan3.0-video, happyhorse-1.1-t2v/i2v;
async task + polling), text-to-speech (qwen-audio-3.0-tts-plus) and speech recognition
(qwen-audio-3.0-asr-flash). Local inputs are sent as data URIs; results (24 h URLs) are downloaded
immediately into a per-session artifacts folder (`~/.local/share/qwenlake/artifacts/<session>`), and
the CLI prints `[artifact] <path>`. The agent uses them through built-in skills (`image-generation`,
`video-generation`, `speech-audio`). Media model defaults are registry roles `image`, `video`, `tts`,
`asr`.

Attaching images to your message: write `@path/to/image.png`, drag an image file into the terminal,
or press Alt+V (`/paste`) to attach an image from the clipboard (saved into the session folder).
Attachments appear as 📎 chips above the input and inline in the conversation; `/detach` clears them.

Vision: `read` on an image file shows it to the model (downscaled to ≤1280 px, JPEG). Models
without vision get a note instead. Generated and viewed images are drawn inline in the conversation
and in the side pane: kitty, sixel or iTerm2 graphics when the terminal supports them, coloured
half-blocks otherwise (`QWENLAKE_GRAPHICS=off` forces half-blocks).

## Proposed learnings

Each session digest lists durable facts under "Learned" (`- [subjects] fact`). These are offered as
proposed learnings: `/learnings` in the TUI, or `qwenlake learn proposed`, `qwenlake learn accept <key>… | --all`,
`qwenlake learn reject <key>… | --all`. Nothing is recorded without your choice. Proposals similar to an
existing learning are flagged and unchecked by default. Review state is kept in the knowledge folder
(`learnings-reviewed.txt`), so a proposal is not offered again on another machine. Digests older than
30 days are not mined.

## Web search

`qwenlake web search "<query>" [--recent day|week|month|year] [-n 8]`, `qwenlake web scrape <url>`
(page as markdown; long pages saved to the session folder) and `qwenlake web images "<query>"
[--download N]` use [serper.dev](https://serper.dev) (Google results; 2,500 free queries on signup).
Set `SERPER_API_KEY`; `qwenlake doctor` shows whether it is set. The built-in `web-search` skill
teaches the agent when to search, to read primary sources before answering, to cite URLs, and to
treat page content as untrusted. Cost: 1 credit per search, 2 or more per scrape (by page size).

## Background jobs

The agent can run any shell command as a background job (`"background": true`): long builds, test
suites, dev servers, `qwenlake gen video …`. It gets a job id immediately and keeps working; when the
job ends, its exit status and last output arrive as a message at the next step (or start a turn when
idle) — no polling. Up to 4 jobs run at once; output is logged to the session artifacts folder; jobs
are stopped when qwenlake exits. F3 shows the jobs with live output, `/jobs` lists them,
`/jobs cancel N` stops one. Background commands go through the safeguard like any other.

A dropped connection mid-response is retried (up to 2 times, with backoff); the partial output is
discarded.

## QwenCloud account

The built-in `qwencloud-account` skill uses the official QwenCloud CLI
(`npm install -g @qwencloud/qwencloud-cli`, browser login with `!qwencloud auth login`) for read-only
account information: Token Plan credits and reset date, subscription and credit packs, usage and
billing, the model catalog, and QwenCloud documentation search. When the CLI is installed and logged
in, the status bar shows `credits N% left · resets <date>` (refreshed every 10 minutes and after a
quota error). Support tickets, model calls and account changes are out of scope.

## Safeguard

Every shell command the agent (or a subagent) wants to run is parsed — quotes, `;`/`&&`/`|`,
`$(…)`, `sudo`/`env`/`xargs`/`bash -c`/`find -exec` — and checked before it runs:

| verdict | examples | what happens |
|---|---|---|
| block | `rm -rf` on `/`, `~`, `$HOME`, system folders, `..`; `--no-preserve-root`; `mkfs`, `wipefs`, `dd of=/dev/sdX`; recursive `chmod`/`chown` of `/`; `find / -delete`; fork bombs; PowerShell `Remove-Item -Recurse` on `C:\`, `Format-Volume`, `Clear-Disk` | not run; the agent is told not to work around it |
| confirm | `rm -rf` outside the project folder or of the project itself; `rm -rf $VAR/…` (unresolved variable); force-push/delete of main; `git clean -fdx`; `git reset --hard` with uncommitted changes; `DROP DATABASE`; stopping sshd/networking; reboot | a prompt: **y** allow once, **a** allow for the session, **n**/Esc deny (5 min timeout = deny) |
| allow | everything else, including `rm -rf` inside the project folder (`target`, `node_modules`, `build/*`) | runs |

`safety = "strict"` also confirms any recursive delete, `sudo` and package removal; `safety = "off"`
disables it; `safety_allow = ["rm -rf /scratch/*"]` adds exceptions; `safety_confirm = ["terraform
destroy*"]` adds your own confirmation rules (built-in rules confirm account-changing `qwencloud`
commands: payment methods, purchases, support tickets, logout, config/plugin changes). Your own `!cmd` commands are not
checked. This is a guard against accidents, not a sandbox: a script that deletes files internally
is not inspected — snapshots and git remain the real safety net.

## Voice

| | how | model |
|---|---|---|
| Dictation | F4 starts recording, F4 again stops; the transcript lands in the input box to review | qwen-audio-3.0-asr-flash |
| Spoken replies | `/speak` toggles; each final answer is read aloud as it streams (code blocks skipped); Esc stops | qwen-audio-3.0-tts-plus |
| Voice mode | `/voice` or F6: talk naturally; the realtime model chats and hands work to the agent with a `delegate` tool, then speaks a summary of the agent's result | qwen-audio-3.0-realtime-plus |

Voice mode is half-duplex by default (the microphone is muted while the assistant speaks, so it
does not hear itself); with headphones set `voice_full_duplex = true` to interrupt it by talking.
Transcripts appear in the conversation (🎙 you / 🔊 assistant). Audio uses cpal (ALSA/PipeWire on
Linux, WASAPI on Windows, CoreAudio on macOS); building on Linux needs `libasound2-dev`. Config:
`voice`, `voice_language`, `tts_voice`, `realtime_voice`, `voice_full_duplex`, `voice_turn_detection`.

## Subagents

The `agent` tool delegates a self-contained task to a child agent with a fresh context and the same
tools (no nested subagents). The parent receives only the child's final report, so exploration,
large logs and large skills (passed via `skills`) stay out of the parent's context. Several agent
calls in one step run in parallel. Children use the registry role `subagent` (default
deepseek-v4.1-flash-1017), have a step budget (`subagent_max_steps`, default 40), share the skill
library and embedder, are cancelled with Esc, and log to their own session (linked by
`parent_session`, excluded from digests). All model requests — parent and children — share one
in-flight cap (`max_concurrency`, default 3, matching the Token Plan Standard tier). In the UI each
agent call streams its child's activity; the side pane shows the activity and the report.

## Memory across sessions

| Kind | Where | Written |
|---|---|---|
| Session logs | `sessions_dir` (local JSONL) | always |
| Digests | `knowledge_dir/digests/YYYY/MM/` (markdown) | idle 10 min, on exit, catch-up of earlier sessions at start |
| Learnings | `knowledge_dir/learnings/` (one fact per file) | by the agent via `qwenlake learn add` |

`knowledge_dir` defaults to `~/.local/share/qwenlake/knowledge`; point it at a git clone of your
`qwenlake-knowledge` repo to share memory between machines (pull at start, commit, push on exit).
The search index is a local cache (`~/.cache/qwenlake/history-index`), updated incrementally.
Secrets are masked before anything is digested, indexed or committed.

On the first message of a session, matching learnings and the Outcome/Learned sections of the best
matching digests are put into the agent's context (`history_hints`). The built-in
`session-memory` skill teaches the agent to search history and record learnings. Exiting writes the
session digest (Ctrl+C skips it).

## Compaction

When the context reaches `compact_at` (default 160k tokens, at most 75% of the model window), at
the next step boundary the `compact` role model (default qwen3.8-flash) summarizes older steps into
fixed sections: Goal, Current state, Next steps, Key facts, Files, Decisions, Dead ends, Open
questions. The model then sees the summary, all user messages verbatim (budgeted), and the most
recent steps verbatim (`keep_recent_tokens`), and continues the turn. The split is always at a step
boundary; repeated compactions merge the earlier summary. A compaction that would not shrink the
context is discarded. `/compact [focus]` runs it manually. The full history stays in the session log.
