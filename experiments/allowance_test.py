#!/usr/bin/env python3
"""allowance_test.py <new directory>: that allowance.sh lets no agent start beyond the allowance. Only fakes, without any login."""
import json, os, shutil, signal, subprocess, sys, tempfile, time
from concurrent.futures import ThreadPoolExecutor
HERE = os.path.dirname(os.path.abspath(__file__)); ROOT = os.path.dirname(HERE); root = os.path.realpath(sys.argv[1]); os.makedirs(root + "/home"); os.makedirs(root + "/fakes")
PROGRAM = os.path.join(json.loads(subprocess.run(["cargo", "metadata", "--format-version", "1", "--no-deps"], cwd=ROOT, capture_output=True, text=True).stdout)["target_directory"], "debug/processfile")
SCRIPT = HERE + "/allowance.sh"; launched = tempfile.mkdtemp(); mode = root + "/mode"
FAKE = f"""#!/bin/sh
case "$*" in
--version) echo "1.0 (fake)"; exit ;;
"auth status") echo '{{"loggedIn": true, "authMethod": "claude.ai", "apiProvider": "firstParty"}}'; exit ;;
"login status") echo "Logged in using ChatGPT"; exit ;;
esac
echo "$*" >"$(mktemp "{launched}/XXXXXXXX")"
echo '{{"type": "system", "subtype": "init", "session_id": "the-session"}}'
n=0; while [ "$(cat "{mode}")" = slow ] && [ $n -lt 300 ]; do sleep 0.1; n=$((n + 1)); done
exit 1
"""
for name in ("claude", "codex"): open(f"{root}/fakes/{name}", "w").write(FAKE); os.chmod(f"{root}/fakes/{name}", 0o755)
# Nothing of the user's environment, so no login: should a real CLI be reached in spite of all, it can ask no model.
ENV = {"PATH": root + "/fakes:" + os.environ["PATH"], "HOME": root + "/home", "TMPDIR": os.environ.get("TMPDIR", "/tmp"), "GIT_CONFIG_NOSYSTEM": "1", "PROCESSFILE_HOME": root + "/state"}
def sh(*a, cwd=root, **k): return subprocess.run(a, cwd=cwd, env=ENV, capture_output=True, text=True, timeout=100, **k)
def count(): return len(os.listdir(launched))
def reset(m="fail"): [os.remove(f"{launched}/{f}") for f in os.listdir(launched)]; open(mode, "w").write(m)
def setup(name, limit):
    r = sh("sh", SCRIPT, "setup", name, str(limit)); assert r.returncode == 0, r.stderr; return f"{root}/{name}", r.stdout
def check(what, good, more=""): print(("OK: " if good else "FAILED: ") + what, more if not good else ""); good or sys.exit(1)
assert shutil.which("claude", path=ENV["PATH"]) == root + "/fakes/claude"

# The wrappers by themselves
place, _ = setup("alone", 5); reset(); wrapper = place + "/bin/claude"
for a in (["--version"], ["auth", "status"], ["login", "status"]) * 4: assert sh(wrapper, *a).returncode == 0
check("questions for version and login are free", os.listdir(place + "/used") == [] and count() == 0)
with ThreadPoolExecutor(40) as pool: results = list(pool.map(lambda n: sh(f"{place}/bin/{('claude', 'codex')[n % 2]}", "exec"), range(40)))
check("of 40 at once, 5 start, and the rest is refused", count() == 5 and sum(r.returncode == 3 and "all 5 launches are used up" in r.stderr for r in results) == 35, [r.stderr for r in results])
check("then even the version is refused", "used up" in sh(wrapper, "--version").stderr)
check("the same directory cannot be set up again", sh("sh", SCRIPT, "setup", "alone", "9").returncode == 3)
reset()
for limit in ("", "many", "-1", "0"):
    place, _ = setup("limit" + limit, 3); open(place + "/bin/limit", "w").write(limit); check(f"limit '{limit}' starts nothing", sh(place + "/bin/codex", "exec").returncode == 3 and count() == 0)
place, _ = setup("gone", 3); os.rmdir(place + "/used"); check("without a record, nothing starts", "cannot be written" in sh(place + "/bin/codex", "exec").stderr and count() == 0)
place, _ = setup("plain", 3); os.chmod(place + "/bin/codex", 0o644); r = sh("sh", SCRIPT, "run", "plain", "codex", "exec"); check("a wrapper that cannot be executed is not passed over", "would not be counted" in r.stderr and count() == 0, r.stderr)

# With the program, its boundary, and restarts
project = root + "/project"; shutil.copytree(ROOT + "/examples/greeting/project", project); shutil.copytree(ROOT + "/examples/prompts", project + "/.processfile", dirs_exist_ok=True); shutil.copy(ROOT + "/examples/greeting/real.yaml", project + "/Processfile.yaml")
for a in (["init", "-q", "-b", "main"], ["add", "-A"], ["-c", "user.name=Owner", "-c", "user.email=owner@localhost", "commit", "-qm", "Initial"]): assert sh("git", *a, cwd=project).returncode == 0
place, setting = setup("whole", 5); guarded = ["sh", SCRIPT, "run", place, PROGRAM]; used = lambda: len(os.listdir(place + "/used"))
begin = guarded + ["run", "--input", ROOT + "/examples/greeting/approval.md"]
r = sh(*begin, cwd=project); check("the program needs the setting, and starts nothing without it", r.returncode == 10 and count() == used() == 0, r.stdout + r.stderr)
open(root + "/state/settings.yaml", "w").write(setting); run = os.listdir(root + "/state/runs")[0]
r = sh(*guarded, "resume", run, cwd=project); check("a turn that fails counts", r.returncode == 10 and count() == used() == 1, r.stdout + r.stderr)
# Killed in the middle of a turn, with the process that watches over the agent. The next one repeats the turn.
def processes(): return [int(l.split()[0]) for l in subprocess.run(["ps", "-axo", "pid=,args="], capture_output=True, text=True).stdout.splitlines() if root in l and int(l.split()[0]) != os.getpid()]
open(mode, "w").write("slow"); engine = subprocess.Popen([*guarded, "resume", run], cwd=project, env=ENV, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); end = time.time() + 30
while count() < 2 and time.time() < end: time.sleep(0.1)
for pid in {engine.pid, *processes()}:
    try: os.kill(pid, signal.SIGKILL)
    except ProcessLookupError: pass
engine.wait(); open(mode, "w").write("fail"); check("a turn counts from its launch", count() == used() == 2)
continued = lambda: sum("--resume the-session" in open(f"{launched}/{f}").read() for f in os.listdir(launched)); check("each of them was a new session", continued() == 0)
r = sh(*guarded, "resume", run, cwd=project); check("an interrupted turn stays counted, and so does its continuation", r.returncode == 10 and count() == used() == 3 and continued() == 1, r.stdout + r.stderr)
for n in (4, 5): sh(*guarded, "resume", run, cwd=project)
check("resumed runs go on counting", count() == used() == 5)
for n in range(3): r = sh(*guarded, "resume", run, cwd=project)
check("no launch beyond the allowance: the run pauses and says why", r.returncode == 10 and "all 5 launches are used up" in r.stdout + r.stderr and count() == used() == 5, r.stdout + r.stderr)
r = sh(*begin, cwd=project); check("another run does not begin either", r.returncode == 2 and "used up" in r.stderr and count() == 5, r.stdout + r.stderr)
print(sh("sh", SCRIPT, "status", place).stdout); shutil.rmtree(launched)
print("All as expected on", os.uname().sysname)
