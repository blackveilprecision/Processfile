# probe.sh <directory>: how doctor can find missing permissions. A command writes to places that nobody has listed, and one is
# caught ignoring it. Linux: the home directory is an overlay, and the command succeeds. macOS: the system's log, followed meanwhile, names the refusals.
D=$(cd "$(dirname "$0")" && pwd); rm -rf "$1"; mkdir -p "$1"; E=$(cd "$1" && pwd -P); H=$E/home; mkdir -p $H/.cache $H/.unknown $H/state/runs/r1 $H/dev/repo $E/up $E/work; echo old > $H/.unknown/old
CMD='echo x > ok; echo x > ~/.cache/x; echo x > ~/.unknown/new || true; echo y >> ~/.unknown/old; mkdir -p ~/.newtool/a && echo x > ~/.newtool/a/b; echo x > ~/dev/repo/x; true'
cd $H/state/runs/r1; python3 - "$D" "$H" "$E" "$CMD" <<'P'
import subprocess, sys, time, os, uuid, re
sys.path.insert(0, sys.argv[1]); from boundary import Boundary
H, E, c = sys.argv[2:]; b = Boundary(H, H + "/state", [H + "/state/runs/r1"], [H + "/dev/repo"]); env = {**os.environ, "HOME": H}; t = time.time()
if sys.platform == "darwin":
    m = uuid.uuid4().hex; log = open(E + "/log", "w+")
    # Followed while it runs: a search afterwards has missed entries on a busy machine.
    s = subprocess.Popen(["/usr/bin/log", "stream", "--style", "compact", "--predicate", 'sender == "Sandbox" AND eventMessage CONTAINS "deny("'], stdout=log); time.sleep(1.5)
    r = subprocess.run(b.macos(m, m) + ["sh", "-c", c], env=env, capture_output=True); time.sleep(1); s.kill(); s.wait(); log.seek(0)
    found = {f"{k} {p}" for k, p in re.findall(r"deny\(\d+\) (file-write\S*) (.*)\n" + re.escape(m), log.read())}
else:
    r = subprocess.run(b.linux((E + "/up", E + "/work")) + ["sh", "-c", c], env=env, capture_output=True); found = {os.path.join(d, n) for d, ds, fs in os.walk(E + "/up") for n in fs}
print("exit", r.returncode, r.stderr.decode()[-400:].replace(H, "~")); print("found after", round(time.time() - t, 1), "s:"); [print("  ", f.replace(E + "/up", "~").replace(H, "~")) for f in sorted(found)]
P
echo "really changed:"; ls $H/dev/repo $H/.unknown $H/.newtool $H/.cache 2>&1 | sed "s|$H|~|"; cat $H/.unknown/old
