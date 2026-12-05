---
name: qwenlake-config
description: Inspect and change qwenlake's own configuration - default model, reasoning effort, compaction thresholds, shell, skill library paths, model registry overrides, role and night-discount model choices. Use when the user wants qwenlake to behave differently, add or adjust a model, or check its setup.
metadata:
  tags: qwenlake, config, settings, models, registry, roles, night discount, compaction
  pinned: "true"
---

# Configuring qwenlake

## Files

| File | Purpose |
|---|---|
| `<config dir>/config.toml` | main settings (create a commented sample with `qwenlake config`) |
| `<config dir>/models.toml` | model registry overrides and additions (yours; wins over everything) |
| `<config dir>/registry.toml` | published registry snapshot from `qwenlake models update` (used if newer than the built-in one) |
| `<config dir>/skills/` | default user skill library |

`<config dir>` is `~/.config/qwenlake` on Linux and `%APPDATA%\qwenlake` on Windows.
`qwenlake config` prints the config path. Changes apply to new sessions (restart qwenlake).

## config.toml keys

```toml
model = "qwen4-max"          # default model (else registry role "main")
effort = "high"              # reasoning effort, sent only if the model supports it
base_url = "https://token-plan.maas.qwencloudapi.com/compatible-mode/v1"
api_key_env = "QWENLAKE_API_KEY"
shell = "bash"               # bash | pwsh
sessions_dir = "/path"       # session logs
max_concurrency = 3          # in-flight model requests
compact_at = 160000          # auto-compaction threshold (tokens)
keep_recent_tokens = 20000   # recent context kept verbatim after compaction
skill_dirs = ["~/src/qwenlake-skills"]   # extra user skill libraries
skill_hints = true           # suggest matching skills when a turn starts
```

Unknown keys are rejected, so check spelling after editing. Edit with the `edit` tool; keep
comments intact.

## Model registry

`qwenlake models` prints the effective registry (built-in snapshot < `registry.toml` < `models.toml`) and roles.

When a model id is rejected as unknown, the user mentions a model qwenlake does not know, or asks
whether new models are available:

```sh
qwenlake models refresh            # diff: registry vs /models (what the key can call) and the QwenCloud catalog
qwenlake models refresh --probe    # also test new chat models (≈4 small requests each)
qwenlake models refresh --probe --write   # append entries for new chat models to models.toml
qwenlake models update             # fetch the published registry snapshot instead
```

Show the user the diff and ask before `--write`. New media models (image, video, speech) are only
listed: use one by setting its role in `models.toml`. Entries written by refresh lack a context
size unless the QwenCloud CLI is installed (qwenlake then assumes 128k); add `context` from the
model's docs page when known.
Entries in `models.toml` merge field by field with the built-in entry of the same `id`:

```toml
[[model]]
id = "qwen3.8-flash"
night_discount = 60

[[model]]
id = "some-new-model"      # adds a model
vision = true
context = 1000000
thinking = "toggle"        # toggle | always | none
thinking_params = { enable_thinking = true }
efforts = ["low", "high"]

[roles]
main = "qwen4-max"
compact = "qwen3.8-flash"

[roles.night]              # used 22:00-08:00 UTC+8 (Token Plan night discount window)
deep_think = "deepseek-v4-pro-0813"
```

Roles: `main`, `subagent`, `digest`, `compact`, `vision`, `utility`, `deep_think`, and media roles
`image`, `video`, `tts`, `asr`, `realtime`.

## Verifying changes

```sh
qwenlake models                    # registry and roles parse and look right
qwenlake doctor                    # connectivity with the default model
qwenlake doctor --probe --models some-new-model   # streaming, reasoning, tools, effort
```

Probe results are saved under the qwenlake data directory; use them to correct registry fields
(e.g. remove an `efforts` value the API rejects).
