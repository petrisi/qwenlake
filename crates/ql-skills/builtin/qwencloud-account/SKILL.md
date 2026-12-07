---
name: qwencloud-account
description: Check the QwenCloud account with the official QwenCloud CLI - Token Plan remaining credits and reset date, subscription status and credit packs, usage and billing (read-only), model catalog and model details, and search or read the official QwenCloud documentation. Use when the user asks about quota, credits, plan, usage, costs, which models exist or what a model supports, or needs QwenCloud documentation.
compatibility: Requires Node.js >= 20 and @qwencloud/qwencloud-cli >= 1.8 (npm). Account commands need a one-time browser login.
metadata:
  tags: qwencloud, account, quota, credits, token plan, subscription, usage, billing, models, documentation, docs, cli
  source: Command reference adapted from QwenCloud/qwencloud-ai and QwenCloud/qwencloud-cli (Apache-2.0)
---

# QwenCloud account (official CLI)

Read-only account information and documentation. Always pass `--format json` and present only
what the user asked for; never dump raw JSON. Never print API keys or tokens.

**Out of scope — do not run:** support tickets, model calls (`chat`, `image`, `video`, `audio`,
`task`; use `qwenlake gen|tts|asr` instead), and anything that changes the account: payment
methods, purchases, spending-limit changes, `config set/unset`, plugins, `auth logout`.

## 1. Is the CLI installed?

```sh
qwencloud version                # prints the version if installed
node -v                          # needs v20 or newer
```

## 2. Install (ask the user first)

```sh
npm install -g @qwencloud/qwencloud-cli
```

If npm reports a permission error, do not use sudo on your own: tell the user, and suggest a
user-level npm prefix (`npm config set prefix ~/.npm-global` and add `~/.npm-global/bin` to PATH)
or let them install it themselves. On Windows global packages already go to the user's
`%APPDATA%\npm` (on PATH after the Node.js install), so permission errors are rare there: if
`qwencloud` isn't found after installing, a new terminal or that folder on PATH fixes it.
Afterwards check with `qwencloud version`.

## 3. Authentication

```sh
qwencloud auth status --format json      # continue only if "authenticated" is true and not expired
```

Login is a browser (OAuth device) flow done by the user. Preferred: ask the user to run it in the
qwenlake prompt with `!qwencloud auth login` and follow the link. If they prefer you drive it:

```sh
qwencloud auth login --init-only --format json   # returns events[] with a device_code event and verification_url
xdg-open "<verification_url>"                     # Linux; macOS: open; Windows (PowerShell): Start-Process "<url>"
qwencloud auth login --complete --format json    # start immediately; keeps polling while "pending"
```

On `expired`, start again from `--init-only`; never re-run `--init-only` while a code is pending.
Credentials are stored in the OS keychain (encrypted file fallback). The CLI login is separate
from the Token Plan API key (`sk-sp-…`) qwenlake uses for model calls.

## 4. Token Plan and subscription

```sh
qwencloud subscription status --plan token --format json   # remaining quota: see below
```

Remaining Token Plan quota is in `subscription status`, per edition (`individual`, `team`):
`status` ("active" / "not_subscribed"), `tiers[]` with `windowType`, `usedPct`, `remainingPct`,
`resetAt` (UTC; convert to the user's local time), `monthlyCredits {usedPct, remainingPct,
resetTime}`, `period {start, end, remainingDays}`, `autoRenew`. Report the edition that is
active. Do **not** use the `token_plan` block of `usage summary` for this: for Individual plans it
reports `subscribed: false` with zeros (CLI 1.8.0).

```sh
qwencloud subscription tokenplan addons list --format json # credit packs and balances
qwencloud subscription tokenplan list --include-models --format json   # plans, prices and model allowlists
qwencloud subscription orders --format json                # order history (Token Plan)
```

Credits are decimal; show them with the returned precision. Credit packs are consumed separately
from the base quota — report them as supplementary balances. `null` fields mean unknown: do not
infer "not subscribed" or a renewal date from them. Quota resets per subscription month (from the
subscription date); unused credits do not carry over.

## 5. Usage and billing (read-only)

```sh
qwencloud usage summary --period month --format json       # presets: today yesterday week month last-month quarter year, or YYYY-MM
qwencloud usage payg --days 7 --format json
qwencloud usage breakdown --model <model-id> --days 7 --format json
qwencloud usage logs --format json                         # request logs (pay-as-you-go keys; Token Plan traffic is not included)
qwencloud billing overview --format json
qwencloud billing total-due --format json
qwencloud billing limit --format json                      # read the spending limit only; never change it
```

Validate dates before running (`YYYY-MM` or `YYYY-MM-DD`, from ≤ to). Use the currency returned;
never convert. When presenting money, add: "Final amounts are subject to the console billing
statement."

## 6. Models

```sh
qwencloud models list --all --format json
qwencloud models search <keyword> --format json
qwencloud models info <model-id> --format json        # modalities, pricing, free-tier quota
```

For what the current Token Plan key can actually call, `GET /compatible-mode/v1/models` on the
Token Plan host is authoritative (`qwenlake models` shows qwenlake's registry).

## 7. Documentation

```sh
qwencloud docs search "<keywords>" --limit 5 --format json
qwencloud docs search "<keywords>" --view 1 --format json   # read the first result
qwencloud docs view <path-or-url> --format json
```

Use the docs for exact API parameters, limits and error codes instead of guessing; cite the page.
