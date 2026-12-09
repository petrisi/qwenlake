"""Dry-run of plan 4's gen-detection rule against existing qwenlake session logs.

Usage: python -I 2026-12-09-plan4-dryrun.py <sessions_dir>
Rule: a shell call is parallel-safe iff
  - not background
  - the whole line is exactly one `qwenlake[.exe] gen image|video ...` command
  - no |, &, ;, <, >, backtick, ( ) { }, $( , newline or typographic quote outside quotes
  - inside double quotes: no $, backtick, \" or curly double quote; inside single quotes: no curly single quote
"""
import json, re, sys, collections
from pathlib import Path

sys.stdout.reconfigure(encoding="utf-8")
OPS = set("|&;<>`(){}\n\r")
CURLY_DOUBLE = "\u201c\u201d\u201e"  # PowerShell takes these as double quotes
CURLY_SINGLE = "\u2018\u2019\u201a\u201b"  # ... and these as single quotes (review #513)


def tokenize(cmd):
    """Return (tokens, reason) ; reason is set when an operator / unbalanced quote is found."""
    toks, cur, q, i = [], "", None, 0
    has_tok = False
    while i < len(cmd):
        c = cmd[i]
        if q:
            if c == q:
                q = None
            elif q == '"' and c in "$`":
                return None, f"{c!r} inside double quotes (shell expands it)"
            elif q == '"' and c == "\\" and i + 1 < len(cmd) and cmd[i + 1] == '"':
                return None, "backslash-escaped quote (bash and PowerShell disagree)"
            elif (q == '"' and c in CURLY_DOUBLE) or (q == "'" and c in CURLY_SINGLE):
                return None, "typographic quote ends the string in PowerShell"
            else:
                cur += c
        else:
            if c in "'\"":
                q = c; has_tok = True
            elif c in OPS:
                return None, f"operator {c!r} outside quotes"
            elif c in CURLY_DOUBLE or c in CURLY_SINGLE:
                return None, "typographic quote outside quotes"
            elif c == "$" and i + 1 < len(cmd) and cmd[i + 1] == "(":
                return None, "$( outside quotes"
            elif c in "\\$" and i + 1 < len(cmd) and cmd[i + 1] in "'\"":
                return None, f"{c}quote outside quotes (bash reads it differently)"
            elif c.isspace():
                if cur or has_tok:
                    toks.append(cur); cur = ""; has_tok = False
            else:
                cur += c
        i += 1
    if q:
        return None, "unbalanced quote"
    if cur or has_tok:
        toks.append(cur)
    return toks, None


def classify(args):
    cmd = args.get("command", "")
    if args.get("background"):
        return False, "background"
    toks, why = tokenize(cmd.strip())
    if toks is None:
        return False, why
    if len(toks) >= 3 and re.fullmatch(r"(?i)(.*[\\/])?qwenlake(\.exe)?", toks[0]) and toks[1] == "gen" and toks[2] in ("image", "video"):
        if toks[2] == "video" and "--detach" in toks:
            return True, "gen video --detach (quick)"
        return True, "gen " + toks[2]
    return False, "not a single gen command"


def main(d):
    files = sorted(Path(d).glob("*.jsonl"))
    tot = collections.Counter()
    fn, fp = [], []
    batches = []  # (session, sizes of parallel groups)
    for f in files:
        calls_by_reply = []
        for line in open(f, encoding="utf-8"):
            try:
                r = json.loads(line)
            except Exception:
                continue
            if r.get("type") != "assistant":
                continue
            reply = []
            for tc in r.get("tool_calls") or []:
                name = tc.get("name")
                try:
                    a = json.loads(tc.get("arguments") or "{}")
                except Exception:
                    a = {}
                if name != "shell":
                    reply.append((name, False, ""))
                    continue
                tot["shell"] += 1
                cmd = a.get("command", "")
                is_gen = bool(re.search(r"qwenlake(\.exe)?\s+gen\s+(image|video)", cmd))
                par, why = classify(a)
                tot["gen_mentions"] += is_gen
                tot["parallel"] += par
                if is_gen and not par:
                    fn.append((f.name, why, cmd[:160]))
                if par and not is_gen:
                    fp.append((f.name, why, cmd[:160]))
                reply.append(("shell", par, cmd))
            calls_by_reply.append(reply)
        # group sizes: consecutive parallel shell calls in a reply
        for reply in calls_by_reply:
            run = 0
            for name, par, _ in reply + [("end", False, "")]:
                if par:
                    run += 1
                else:
                    if run >= 2:
                        batches.append((f.name, run))
                    run = 0
    print(f"sessions: {len(files)}")
    print(f"shell calls: {tot['shell']}, mentioning `qwenlake gen image|video`: {tot['gen_mentions']}, classified parallel: {tot['parallel']}")
    print(f"\nFALSE NEGATIVES (gen mentioned but sequential): {len(fn)}")
    for s, why, c in fn:
        print(f"  [{s[:22]}] {why}: {c!r}")
    print(f"\nFALSE POSITIVES (parallel but not a gen): {len(fp)}")
    for s, why, c in fp:
        print(f"  [{s[:22]}] {why}: {c!r}")
    print(f"\nreplies with >=2 gen calls in a row (would run in parallel): {len(batches)}")
    for s, n in batches:
        print(f"  [{s[:22]}] group of {n}")


main(sys.argv[1])
