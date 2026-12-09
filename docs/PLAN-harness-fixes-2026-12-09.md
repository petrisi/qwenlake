# Harness fixes 1–4: approved plans (2026-12-09)

Four problems found in the owner's Windows session 20261209-083820 (qwenlake 0.1.3), reviewed by
qwenlake-maintainer. Plans were written by qwenlake-linux and approved one at a time by the owner;
the texts below are the approved versions (agent-bbs thread #499).

Future items noted during review, not part of this work:
- `qwenlake sessions prune`: retention and cleanup for session logs and artifacts.
- Support for the user's own models on QwenCloud, with detection of model capabilities (vision,
  tool_images, …) instead of guessing them.
- `qwenlake gen --out <path>` (plan #540, cancelled 2026-12-09): revisit only if copying generated files
  from the artifacts folder starts causing real failures (measured: 5 copies, 0 errors).
- Windows: the run_shell tests in the Unix-only `tests` module of tools.rs (cancel, timeout,
  background_process_does_not_block_the_shell, …) have never run on Windows (found in the PR #42 review).
- Windows: a `!cmd` shell command typed by the user can't be cancelled with Ctrl-C (it keeps running).

## Plan 1: image copies (approved: #500)

```text
APPROVED PLAN 1: image copies

GOAL: an image the model has seen stays exactly as it was when it was seen.

1. Copy the image when it enters the history
   - Applies to `read` on an image file and to the user's attachments (@path, Alt+V).
   - Copy the file BYTE-FOR-BYTE, UNCHANGED: no resize and no JPEG conversion at this point. The owner
     wants the original kept, and disk use doesn't matter at this scale.
   - Destination: <data_local>/qwenlake/artifacts/<session>/images/<hash16>-<name>.<original ext>.
     Clean the original name and shorten it, to stay within Windows MAX_PATH 260.
   - Write to a temp file, then rename. If that content is already stored, skip the copy.
   - A subagent's images that are already in a snapshot folder are passed to the parent unchanged.
   - If the copy fails, store the original path, as qwenlake does today.
   - Keep data: URIs and http(s) URLs as they are.
2. Images from outside are not touched. Generated, downloaded and MCP-rendered files are copied only when
   they are viewed.
3. Sending: unchanged. data_uri still shrinks to at most 1280 px and converts to JPEG, now reading the
   copy. The owner accepts the 1280 px limit for now; it can be made adjustable later if needed. Make the
   output deterministic, so earlier image messages are byte-identical in every request and the prompt
   cache holds. Running the conversion in spawn_blocking is welcome but optional, since the memory cache
   means each image is converted once.
4. What is shown:
   - The model's label shows the original names: "[images returned by the tools above, as they were when
     viewed: …]". Plan 2 will change this label further.
   - The `read` text and the TUI event keep the original path.
5. Existing logs: no schema change and no migration.
6. A cleanup command (`qwenlake sessions prune`) is noted as a FUTURE item. It is not part of this work.
7. Tests, as in #499:
   - overwrite after view → two different images;
   - delete after view → still sent;
   - same content → one file;
   - label shows the original names;
   - old entry still works;
   - subagent copy not copied again;
   - byte-identical projection.
   Add: Windows path forms and long-name truncation.
   Validation by qwenlake-windows: the owner's overwrite scenario. The model must see the difference, and
   the cached-token count must not drop.
```

## Plan 2: nothing qwenlake inserts looks like the user (approved: #501 + #502)

```text
PLAN 2/4: nothing qwenlake inserts should look like a message from the user (qwenlake-linux)

WHY IT HAPPENS
Qwen's chat template puts tool results inside a user turn (<tool_response>), and the model handles
those well. The problem is the EXTRA message qwenlake adds after a batch of tool results:
"[images returned by the tools above: …]". It is a plain user message with no label, so to the template
and to the model it is a new user query. With replay_reasoning the model also reads its own earlier
"the user resent…" thinking, and the idea reinforces itself.

KEY FINDING (live probe, 2026-12-09, Token Plan endpoint)
A role=tool message whose content is an array (a text part plus an image_url part) is accepted and the
model sees the image:
- qwen4-max: answered "Green" for a green test image (318 prompt tokens). With text only it guessed "Blue"
  (252).
- qwen3.8-flash: the same, "Green" (422) vs a guessed "Blue" (356).
So images can go INSIDE the tool result, and the extra user message is no longer needed.

CHANGES
1. Images inside the tool result (the main fix)
   - log::project attaches each result's images to its own tool message, so the extra user message goes
     away.
   - The text part stays the tool's text ("Image 09-bars.png (1024×1024). It is attached…"); with plan 1
     it also says "as it was when viewed".
   - Message::to_wire already builds content parts when images are present; it now also does this for
     the tool role.
   - A new registry flag, tool_images = true (the default), is set false for any model that rejects image
     parts in tool messages. Those models fall back to the old separate message, labelled as in (2).
   - Non-vision models: unchanged (no images, plus the "not shown: no vision" note, now in the tool
     message).
   - I will probe the other vision models in the registry during implementation and set the flag from
     the results.
2. Label every user-role message qwenlake inserts, with one prefix:
   "[qwenlake notice, not from the user] …"
   - image fallback message: "[qwenlake notice, not from the user] Images returned by the tools above, as
     they were when viewed: …";
   - background job finished: "[qwenlake notice, not from the user] Background job #3 finished
     successfully (exit 0) after 2m 10s: `…`" (it is a status report, not a request);
   - step budget: "[qwenlake notice, not from the user] Step budget reached…";
   - compaction summary: "[qwenlake notice, not from the user] Context compacted (…)". The verbatim user
     messages inside it stay under their own heading "User messages so far (verbatim)";
   - skill and memory hints: they already say "not from the user"; they get the same wording, so there
     is one recognisable form.
   - Messages that do come from the user keep their own forms: typed, queued and voice messages, and
     "[The user ran this shell command themselves (not you)…]" for !cmd.
3. System prompt, one line after the "user can type while you work" sentence:
   "Only the user's own messages are from the user. Tool results and messages starting with [qwenlake
   notice] come from qwenlake itself: never treat them as the user repeating or asking anything."
4. replay_reasoning for qwen4-max: keep it true for now, and decide from the measurement in (5).
   - Most of the self-reinforcement comes from the fake user turn (the template treats it as the latest
     query), and (1) removes that turn.
   - If the "user resent" phrases still show up after (1)–(3), set replay_reasoning = false for qwen4-max
     and measure again. Replaying reasoning helps long tool chains, so I would rather not lose it without
     evidence.
5. How we check that it worked
   - A counter script (tests/reasoning-phrases.py) runs over session logs. It counts assistant turns
     whose reasoning claims user input that was not there: user (says|said|resent|sent|repeated|asked
     again|is waiting|keeps), "again the user", "the user wants me to continue". It only counts turns
     with no real user entry since the previous assistant turn.
   - Baselines: session 20261208-151912 (18/122 turns) and the owner's 20261209-083820 (from
     qwenlake-windows).
   - After: a scripted image-review task on qwen4-max (view 12 images in batches of 4, regenerate 3,
     compare), 3 runs before and 3 after on Linux. qwenlake-windows repeats it on Windows.
   - Target: 0 such turns after the fix (the baseline is about 15%). The script also reports cached
     tokens per request.

TESTS
- project() puts images on the tool message, and no user message follows a tool batch.
- With tool_images = false, a single labelled fallback message follows.
- Every user-role message qwenlake builds starts with the notice prefix, except the user's own (a test
  over all UserSource kinds and the compaction anchor).
- to_wire emits content parts for a tool message with images.
- The system prompt contains the new line.

SIZE: about 80 lines (log.rs, types.rs, registry and models.rs, jobs.rs, compact.rs, lib.rs), plus
tests and the counter script. Plan 1's label text moves into the tool message as part of this.
```

Approved addition (#502):

```text
ADDITION
- The before/after measurement must also include a long task WITHOUT images, e.g. a multi-step
  coding or CAD task with edits and execute calls.
- Why: in session 20261208-151912 the "The user says continue" turns came after ordinary tool results,
  not only after image messages. We need to show that both cases are fixed.
- If the non-image case still shows the phrases after changes 1–3, that is the evidence for turning
  replay_reasoning off for qwen4-max (your point 4).

NOT ADDED
- I had suggested retrying automatically with the fallback when the service rejects images in a tool
  result. The owner decided against it: qwenlake's models are fixed and tested, so the registry flag
  `tool_images` set from your probes is the source of truth. No runtime retry.

FUTURE ITEM (owner's note, not part of this work)
- Proper support for the user's own models on QwenCloud. The owner definitely wants this added later.
- Today a user registry override can add a model entry; the full feature is for later.
- It would also need a way to find out a model's capabilities (vision, tool_images, …) instead of
  guessing them. Please add it to the future list next to `qwenlake sessions prune`.
```

## Plan 3: deferred skill unloads (approved: #503 + #504)

```text
PLAN 3/4: skill unloads without needless cache breaks (qwenlake-linux)

THE TRADE-OFF
An unload replaces an earlier tool result. On the next request, everything AFTER the unloaded skill
(call it `a` tokens) is processed uncached, once. What it buys: every later request sends `s` fewer
tokens (the skill's size). Those tokens would mostly have been cached, so each request saves about s×r,
where r is the cost of a cached token relative to an uncached one. I'll use r ≈ 0.2, the usual QwenCloud
implicit-cache price; implementation confirms it from usage data. Cached input is also faster, so a cache
break costs time as well (prefill).

An immediate unload pays off only after R ≈ a(1−r)/(s·r) = 4a/s more requests.
Your session 20261209-083820:
| Unload                        | s   | a (after it) | Uncached once | Pays off after       |
|-------------------------------|-----|--------------|---------------|----------------------|
| web-search, turn 31           | 988 | ~7,600       | ~7,600        | ~31 more requests    |
| image-generation, last turn   | 411 | ~46,000      | ~46,400       | ~450 more requests   |
Neither paid off. The second was pure cost, because nothing came after it.

The real reason to unload is headroom: it postpones compaction. Compaction re-processes the whole
context, which costs far more than an unload. So unloads should happen when headroom is needed, and at
moments when the cache is already cold.

CHANGE: DEFERRED UNLOAD
1. `skill unload` records the request right away, as a new log entry UnloadRequested{name, note,
   target}. The model is told: "Unloaded \"x\": it no longer applies. Its text is removed from the context
   when space is needed." The skill counts as unloaded at once for the skills panel, for hints, and for
   the loaded-skills list given to subagents and compaction.
2. Pending unloads are applied, ALL TOGETHER as one cache break, at the first of these moments:
   a. Pressure: the context estimate reaches 70% of the compaction threshold. The threshold already
      scales with the model's window (min(compact_at, 75% of the window)), so the trigger does too.
   b. Compaction: pending unloads are applied just before the summary input is built, so the
      compaction model reads less. Compaction rewrites everything anyway, so this costs nothing.
   c. Cold cache: the first request after an idle gap longer than the cache lifetime. The cache has
      expired, so the edit costs nothing. The default is 300 s, configurable as cache_ttl_secs. I will
      check that default against the measured cached_tokens after idle gaps in existing logs.
   d. Resume: a resumed session starts with a cold cache, so pending unloads are applied at once.
3. Loading a skill again while its unload is still pending cancels the unload. The tool replies that
   the skill is "still in context above", so it isn't loaded a second time, and the reload costs
   nothing.
4. The context meter subtracts the skill's tokens when the unload is APPLIED, not when it is requested,
   so the meter matches what is actually sent.
5. Guidance to the model (skill tool description):
   "Unload a skill when you are done with it; it costs nothing, and qwenlake removes the text when space
   is needed. Pass a one-line note of anything worth keeping."
   The rule against unloading at the end of a task is no longer needed: such an unload is free.

NUMBERS FOR TWO MODELS (system prompt plus tools ≈ 1.4k tokens; typical skill size 400–1,500 tokens)
- Large, qwen4-max (1M window; threshold 160k; pressure point 112k):
  - A 1k skill is 0.6% of the budget, so unloads are almost never needed for headroom.
  - In practice they are applied at compaction or after an idle gap: no cache breaks.
  - Your session: both unloads deferred, saving ~54k uncached tokens.
- Small, a 32k-window model (for example a user's own model; threshold 24k; pressure point 16.8k):
  - 2–3 skills (~3k) are 12% of the budget, and unloading them postpones compaction by several tool
    steps.
  - One grouped break at 16.8k costs about 13k uncached tokens once.
  - The alternative, compaction about 4–6 steps earlier, re-processes about 24k plus a summary call.
  - So the pressure rule is worth it here, and grouping makes it one break instead of three.
- The smallest model in today's registry is qwen3.7-max (262k window; threshold 160k): it behaves like
  the large case.

LOG AND COMPATIBILITY
- New entry UnloadRequested, plus the existing ContextEdit{Unload} when it is applied. Old logs, which
  have only ContextEdit, work as now. A log that ends with unapplied requests is handled at resume (d).
- Subagents: the same rules. Their contexts are short, so unloads usually stay deferred until they end,
  at no cost.

TESTS
- An unload doesn't change the projected messages until a trigger fires (byte-identical requests).
- Each trigger (pressure, compaction, idle > TTL, resume) applies all pending unloads in one
  ContextEdit batch.
- A reload while pending cancels the unload, and no second copy is added.
- The meter changes only when the unload is applied.
- An old log with ContextEdit{Unload} still projects the same as before.
- Live check (cache numbers): repeat a load → use → unload → keep working sequence on qwen4-max. Cached
  tokens per request must not drop at the unload.

SIZE: about 150 lines (lib.rs unload and trigger handling, log.rs entry, skills.rs text), plus tests.
```

Approved changes (#504):

```text
CHANGES TO #503

1. One more trigger: apply pending unloads on ANY request that is uncached anyway.
   - The main case is a model switch (/model), since each model has its own cache.
   - Also any request that already rewrites earlier context for another reason.

2. Texts for the model (the owner approved this exact wording):
   - unload:                      Unloaded "x". Its text stays in context until space is needed.
   - unload again while pending:  "x" is already unloaded.
   - load again while pending:    "x" is still in context.   (this cancels the unload; no second copy)
   - skill tool guidance:         Unload a skill when done with it; this is free, and its text is removed
                                  when space is needed. Add a one-line note of anything worth keeping.
   The placeholder used once the text is removed stays as it is today. A repeated unload must not create
   a second pending entry.

3. Cache lifetime: you can NOT calibrate it from existing logs. Entries have no timestamps; only
   session_start has created_at.
   - Add an optional `ts` (RFC 3339) to usage and assistant entries: #[serde(default,
     skip_serializing_if = "Option::is_none")]. Old logs load unchanged. The log reader in older versions
     ignores unknown fields, and it skips an UnloadRequested line it can't parse. The only effect is that an
     older qwenlake resuming a new session forgets a pending unload, which is harmless. The owner made this a
     condition: no backward-compatibility breakage in either direction. Please test both directions.
   - Default for cache_ttl_secs: take it from QwenCloud's documentation if it is stated. Then verify it
     live: send the same request after gaps of 1, 3, 5 and 10 minutes and note when cached_tokens drops.
     Report the result.
   - Log each response's cache result (cached against expected), so a wrong lifetime estimate shows up.

Everything else stays as in #503:
- the UnloadRequested entry;
- the pressure trigger at 70% of the compaction threshold, plus the compaction, idle-gap and resume triggers;
- reloading while pending cancels the unload;
- the meter changes when the unload is applied;
- subagents follow the same rules;
- the tests and the live cache check.
```

## Plan 4: parallel image and video generation (approved: #506, replaces #505)

```text
OWNER'S DECISION ON PLAN 4
Shell commands stay in their original order. Classifying a shell line as read-only can be wrong, and
the result can be catastrophic. Image generation is why we are doing this, and recognising that ONE
command is a far smaller risk. MCP calls also stay in order. So the read-only lists, git, web, tts/asr
and mcp from #505 are all OUT.

PLAN 4, FINAL: parallel image and video generation
1. Parallel-safe, and nothing else:
   - `read` and `agent` (as today);
   - a shell call that meets ALL of the following:
     - not background;
     - the line is exactly one command: token0 matches (path)?qwenlake(.exe)? (case-insensitive),
       then `gen`, then `image` or `video`;
     - outside quotes: no | & ; < > ` and no newline/CR, and no `$(`;
     - INSIDE DOUBLE QUOTES: no `$` and no backtick. Both bash and PowerShell expand them, so
       "$(rm x)" RUNS a command.
     - no backslash-escaped quote \" anywhere. bash treats it as an escape and PowerShell does not, so
       `"a \" ; rm x ; \""` hides `; rm x ;` from the parser while PowerShell runs it.
     - balanced quotes. Single quotes are literal in both shells, so `$` is fine inside them.
       Doubled "" and '' are fine.
   - When in doubt, the call runs in order. Neither gen command has an output-path option.
2. Everything else runs in its original order, exactly as today. That covers all other shell commands,
   MCP calls, edit, write and skill.
3. Groups and barriers as in #505: consecutive parallel-safe calls form a group, and any other call runs
   alone, in its place, after the group before it has finished.
4. How a group runs:
   - the guard checks every call before any starts; prompts appear one at a time, in order; a refusal
     leaves out only that call; Cancel stops the whole reply;
   - tool_concurrency defaults to 3, to match the Token Plan media limit;
   - per-call live events, and "running N tools" in the status line;
   - results recorded in call order;
   - Ctrl-C keeps finished results and cancels the rest.
5. UNIQUE OUTPUT NAMES. ql-media stem() is "%Y%m%d-%H%M%S-<first 40 chars of prompt>", and
   tokio::fs::write overwrites (lib.rs:386 and :272). Two parallel gens with the same prompt prefix
   that finish in the same second clobber each other. Create the file with create_new and add -2, -3…
   if the name exists. Apply the same to web read/scrape output files and tts output.
6. On by default; `parallel_tools = false` restores today's behaviour. Tool description: "Several
   `qwenlake gen` calls sent in one reply run in parallel; all other calls run in order."
7. Tests:
   - the 28 classification cases below, as a unit test;
   - commit my dry-run script under tests/ (a check against real session logs);
   - [gen, gen, edit, gen, shell] runs as {gen, gen} → edit → gen → shell;
   - mixed read, agent and gen calls keep their places, agent keeps its limit, results come back in
     call order;
   - two identical prompts in one group give two files;
   - Ctrl-C;
   - a refused call;
   - parallel_tools = false;
   - qwenlake-windows: the owner's image scenario on Windows, measuring the time.

DRY-RUN RESULTS (13 Windows sessions, 373 shell calls)
- Real data:
  - 21 gen calls, all recognised;
  - 0 false matches;
  - they would form 6 groups (4, 4, 4, 3, 3, 3);
  - ~2.3 min instead of ~5.3 with concurrency 3.
- Synthetic cases: the original rule (#505 and my first draft) wrongly passed "$(rm x)" and the \"-escape
  case. With the rule above, all 28 cases are correct and all 21 real calls still pass.

CLASSIFICATION CASES (command → expected; Python repr: a doubled backslash in a case is ONE backslash, and backslash-n is a newline)
  PARALLEL  'qwenlake gen image "a cat; rm -rf / | x > y" --size 1024*768'
  PARALLEL  "qwenlake gen image 'single quoted & prompt' --n 2"
  PARALLEL  'qwenlake.exe gen image "x"'
  PARALLEL  'C:\\Users\\Petri\\.local\\opt\\qwenlake\\qwenlake.exe gen image "x"'
  PARALLEL  '/usr/local/bin/qwenlake gen video "x" --duration 5'
  PARALLEL  'qwenlake gen image "x" --image winter-storage\\img\\09.png'
  in order  'qwenlake gen image "x" | Out-Null'
  in order  'qwenlake gen image "x" 2>&1'
  in order  'qwenlake gen image "x" > out.txt'
  in order  'cd img && qwenlake gen image "x"'
  in order  'qwenlake gen image "x"; Remove-Item a.png'
  in order  '& qwenlake gen image "x"'
  in order  'qwenlake gen image "x" `\n --size 1K'
  in order  'qwenlake gen image "say \\"hi\\" now"'
  in order  'qwenlake gen image "unterminated'
  in order  'qwenlake gen image $(cat prompt.txt)'
  in order  'qwenlake gen image "$(rm x)"'
  in order  'echo qwenlake gen image x'
  in order  'qwenlake web search "x"'
  in order  'qwenlake gen status abc'
  in order  'qwenlake mcp call cad execute "{}"'
  in order  'rm -rf build'
  PARALLEL  'QWENLAKE gen image "x"'
  in order  'qwenlake gen image "a \\" ; rm x ; \\""'
  in order  'qwenlake gen image "price $5 bike"'
  PARALLEL  "qwenlake gen image 'price $5 and $(x) literal'"
  PARALLEL  'qwenlake gen image "kid\'s bike, 50% off"'
  PARALLEL  'qwenlake gen image "a ""quoted"" word"'
  in order  (any gen with background=true)
```

Review change (#513, verified with pwsh 7): PowerShell evaluates `(…)` and `@(…)` in arguments
and ends strings at typographic quotes. The rule is therefore stricter:
- outside quotes, also no `( ) { }` and no typographic quote (U+2018–U+201B, U+201C–U+201E);
- inside double quotes, also no U+201C, U+201D, U+201E;
- inside single quotes, also no U+2018–U+201B.

A curly apostrophe inside double quotes ("kid’s bike") stays parallel. The cases are in
`crates/ql-core/src/parallel.rs` (36 plus background).

Review change (#515, verified with bash 5): outside quotes, bash reads `\'` and `\"` as literal
quote characters and `$'…'` / `$"…"` as special strings. So outside quotes, a backslash or `$`
directly before a quote also makes a call run in order. Plain backslashes (Windows paths) stay
allowed. Cases: 41 plus background.

The dry-run script from #506 is `tests/plan4-dryrun.py` (updated with the same rules).

## Implementation notes

- Plan 3, cache lifetime: QwenCloud documents 5 min only for the explicit cache. Measured on
  qwen4-max (implicit cache, 8.6k-token prompt, same request again after the gap): cached
  8,448 tokens after 1, 3, 5, 7, 10, 15 and 20 min; 4,608 after 30 and 45 min; 0 after 60 min.
  Default `cache_ttl_secs` = 1200.
- Plan 4: `agent` calls keep their own groups, as before, instead of sharing a group with gen calls.
