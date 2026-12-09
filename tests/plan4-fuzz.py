"""Fuzz the plan 4 rule (tests/plan4-dryrun.py classify) against a real shell.

Usage: python -I tests/plan4-fuzz.py bash|pwsh [seed] [iterations]
Random `qwenlake gen image <tail>` lines built from shell-special pieces. Every line the rule
classifies as parallel is run in the shell with a stub `qwenlake` and a stub for the injected
command; any line where the injected command runs is printed as HOLE.
"""
import random, subprocess, sys
from pathlib import Path

src = (Path(__file__).parent / "plan4-dryrun.py").read_text(encoding="utf-8").replace("main(sys.argv[1])", "")
ns = {}
exec(compile(src, "plan4-dryrun.py", "exec"), ns)
classify = ns["classify"]

shell = sys.argv[1] if len(sys.argv) > 1 else "bash"
random.seed(int(sys.argv[2]) if len(sys.argv) > 2 else 1)
iterations = int(sys.argv[3]) if len(sys.argv) > 3 else 20000
inject = "echo INJ" if shell == "bash" else "Write-Output INJ"
pieces = ["'", '"', "\\", "$", "(", ")", ";", " ", inject, "x", "`", "{", "}", "|", "&", "\\'", '\\"', "$'", '$"', "#", "\n",
          "*", "~", "=", "a b", "''", '""', "\t", "@", ",", "’", "“", "”", "--%", "-", "$x", "@(", "$("]
# The stub writes its marker to STDERR (output inside an argument, e.g. $(…) or (…), is
# captured as that argument and never printed) and builds it at run time, so a parse error that
# echoes the source text doesn't look like a hit (review #518).
if shell == "bash":
    prelude = "qwenlake() { :; }; echo() { printf 'RAN''-INJ\\n' >&2; }; "
    run = lambda cmd: ["bash", "-c", prelude + cmd]
else:
    prelude = "function qwenlake {}; function Write-Output { [Console]::Error.WriteLine('RAN' + '-INJ') }; "
    run = lambda cmd: ["pwsh", "-NoProfile", "-NonInteractive", "-Command", prelude + cmd]


def injected(cmd):
    r = subprocess.run(run(cmd), capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=20)
    return "RAN-INJ" in (r.stdout or "") + (r.stderr or "")


# Controls: a detector that cannot see an injection must not report "0 holes".
known = "qwenlake gen image $(echo INJ)" if shell == "bash" else "qwenlake gen image (Write-Output INJ)"
assert injected(known), f"control failed: the detector missed a known injection ({known!r})"
assert not injected('qwenlake gen image "a cat"'), "control failed: a safe line was reported"

n = holes = 0
for _ in range(iterations):
    cmd = "qwenlake gen image " + "".join(random.choice(pieces) for _ in range(random.randint(1, 9)))
    if not classify({"command": cmd})[0]:
        continue
    n += 1
    if injected(cmd):
        holes += 1
        print("HOLE:", repr(cmd))
print(f"{shell}: controls ok; classified parallel {n}, holes {holes}")
