# qwenlake

Interactive terminal agent harness for QwenCloud (coding + system maintenance). See
[docs/DESIGN.md](docs/DESIGN.md) for the design and decisions.

Status: **prototype P2**: streaming agent loop with reasoning; tools `shell`, `read`, `edit`, `write`;
message queue injected at step boundaries; cancel; markdown rendering; diffs in the side pane;
TOML config + model registry; session resume; `doctor --probe`.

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
sessions_dir, max_concurrency). Model registry overrides: `~/.config/qwenlake/models.toml`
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
| Ctrl+R | show / hide reasoning |
| Ctrl+C | clear input → cancel → quit (press twice) |
| `/model [id]`, `/clear`, `/help`, `/quit` | commands |

## Tests

```sh
cargo test --workspace
# live API tests (uses a few plan credits)
QL_LIVE_MODEL=qwen4-max cargo test -p ql-core --test live -- --ignored --nocapture
```
