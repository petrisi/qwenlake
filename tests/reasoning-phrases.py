"""Count assistant turns whose reasoning claims user input that was not there (plan 2).

Usage: python -I tests/reasoning-phrases.py <session.jsonl | sessions_dir> [...]

A turn counts when its reasoning says the user said/resent/repeated/is waiting/…, and no real user
message (typed, queued, voice) came since the previous assistant turn: the claim can only be about
a tool result or a qwenlake notice. Also prints the cached share of prompt tokens per request.
"""
import json, re, sys
from pathlib import Path

sys.stdout.reconfigure(encoding="utf-8")
# Claims of new user input (quoting the original request, "the user said \"…\"", does not count).
CLAIM = re.compile(
    r"\b(the )?user\s+(?:has\s+|had\s+|just\s+)?(pinged|asked \S+ times|sent [^.]{0,30}(again|times?\b)|"
    r"resent|re-sent|resends|is resending|sent (it|this|that|the same)[^.]{0,20}again|sent the same|"
    r"repeated|repeats|is repeating|keeps (re)?sending|keeps asking|asked again|asks again|is asking again|"
    r"is (still )?waiting|says,? \"?continue|said,? \"?continue|wants me to continue|nudged|is impatient)",
    re.I,
)
REAL_USER = {"typed", "queued", "voice"}


def scan(path):
    turns = claims = 0
    since_user = True  # a real user message since the previous assistant turn
    examples, cache = [], []
    for line in open(path, encoding="utf-8"):
        try:
            e = json.loads(line)
        except Exception:
            continue
        t = e.get("type")
        if t == "user" and e.get("source") in REAL_USER:
            since_user = True
        elif t == "assistant":
            turns += 1
            r = e.get("reasoning") or ""
            m = CLAIM.search(r)
            if m and not since_user:
                claims += 1
                if len(examples) < 5:
                    i = m.start()
                    examples.append(r[max(0, i - 60): i + 80].replace("\n", " "))
            since_user = False
        elif t == "usage":
            u = e.get("usage") or {}
            p, c = u.get("prompt_tokens") or 0, u.get("cached_tokens") or 0
            if p:
                cache.append((c, p))
    return turns, claims, examples, cache


def main(args):
    files = []
    for a in args:
        p = Path(a)
        files += sorted(p.glob("*.jsonl")) if p.is_dir() else [p]
    total_t = total_c = 0
    for f in files:
        t, c, ex, cache = scan(f)
        if not t:
            continue
        total_t += t
        total_c += c
        hit = sum(x for x, _ in cache) / max(1, sum(y for _, y in cache))
        print(f"{f.name}: {c}/{t} turns claim user input that was not there ({100 * c / t:.1f}%); cached {100 * hit:.0f}% of prompt tokens")
        for x in ex:
            print(f"    …{x}…")
    if total_t:
        print(f"TOTAL: {total_c}/{total_t} ({100 * total_c / total_t:.1f}%)")


main(sys.argv[1:])
