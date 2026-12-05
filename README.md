# qwenlake

Interactive terminal agent harness for QwenCloud (coding + system maintenance). See
[docs/DESIGN.md](docs/DESIGN.md) for the design and decisions.

Status: **prototype P3**: streaming agent loop with reasoning; tools `shell`, `read`, `edit`, `write`;
message queue injected at step boundaries; cancel; automatic context compaction; `!cmd` user shell;
markdown rendering; diffs in the side pane; keyboard browsing of tool calls; TOML config + model
registry; session resume; `doctor --probe`.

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
```

Configuration: `~/.config/qwenlake/config.toml` (model, effort, base_url, api_key_env, shell,
sessions_dir, max_concurrency, compact_at, keep_recent_tokens). Model registry overrides: `~/.config/qwenlake/models.toml`
(same schema as `crates/ql-provider/registry.toml`; entries merge by id, `[roles.night]`
overrides apply 22:00–08:00 UTC+8).

Session logs (JSONL) go to `~/.local/share/qwenlake/sessions/` (`--no-save` to disable).

## Keys

| Key | Action |
|---|---|
| Enter | send (queued if the agent is busy) |
| Alt+Enter / Ctrl+J / `\` then Enter | newline (Shift+Enter only in terminals with the kitty keyboard protocol) |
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
| `/model [id]`, `/compact [focus]`, `/clear`, `/help`, `/quit` | commands |

## Tests

```sh
cargo test --workspace
# live API tests (uses a few plan credits)
QL_LIVE_MODEL=qwen4-max cargo test -p ql-core --test live -- --ignored --nocapture
# compaction continuity eval (QL_FILES, QL_COMPACT_AT adjustable)
QL_LIVE_MODEL=qwen3.8-flash cargo test -p ql-core --test live live_compaction -- --ignored --nocapture
```

## Compaction

When the context reaches `compact_at` (default 160k tokens, at most 75% of the model window), at
the next step boundary the `compact` role model (default qwen3.8-flash) summarizes older steps into
fixed sections: Goal, Current state, Next steps, Key facts, Files, Decisions, Dead ends, Open
questions. The model then sees the summary, all user messages verbatim (budgeted), and the most
recent steps verbatim (`keep_recent_tokens`), and continues the turn. The split is always at a step
boundary; repeated compactions merge the earlier summary. A compaction that would not shrink the
context is discarded. `/compact [focus]` runs it manually. The full history stays in the session log.
