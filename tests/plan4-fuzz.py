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
if shell == "bash":
    prelude = "qwenlake() { :; }; echo() { printf 'RAN-INJ\\n'; }; "
    run = lambda cmd: ["bash", "-c", prelude + cmd]
else:
    prelude = "function qwenlake {}; function Write-Output { 'RAN-INJ' }; "
    run = lambda cmd: ["pwsh", "-NoProfile", "-NonInteractive", "-Command", prelude + cmd]
n = holes = 0
for _ in range(iterations):
    cmd = "qwenlake gen image " + "".join(random.choice(pieces) for _ in range(random.randint(1, 9)))
    if not classify({"command": cmd})[0]:
        continue
    n += 1
    r = subprocess.run(run(cmd), capture_output=True, text=True, timeout=20)
    if "RAN-INJ" in r.stdout:
        holes += 1
        print("HOLE:", repr(cmd))
print(f"{shell}: classified parallel {n}, holes {holes}")
