#!/usr/bin/env python3
"""cache.py <directory> [sccache|kache]: two builds at the same time that share the service of a compiler cache. One is cancelled.

The service belongs to whoever starts it: the first run, each run its own, or nobody (started before, outside of the boundary).
Afterwards a third build from the filled cache shows whether the cache is still correct. All with its own port, socket and cache."""
import json, os, re, shutil, signal, subprocess, sys, time, uuid
from boundary import Boundary
MAC = sys.platform == "darwin"; root = os.path.realpath(sys.argv[1]); tool = sys.argv[2] if len(sys.argv) > 2 else "sccache"; N = 10
QUIET = dict(stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
def source(ws, who):
    os.makedirs(ws + "/src")
    for i in range(N):  # half of the files are the same in all builds
        k = i if i % 2 else i + {"a": 100, "b": 200, "c": 200}[who]
        open(f"{ws}/src/f{i}.cpp", "w").write(f"#include <map>\n#include <regex>\n#include <string>\nint f{i}() {{ std::map<int, std::string> m; m[1] = \"{k}\"; return std::regex_match(m[1], std::regex(\"[0-9]+\")) ? std::stoi(m[1]) : -1; }}\n")
    decl = "".join(f"int f{i}();" for i in range(N)); open(ws + "/src/main.cpp", "w").write(f"#include <cstdio>\n{decl}\nint main() {{ printf(\"%d\\n\", {'+'.join(f'f{i}()' for i in range(N))}); }}\n")
    # The paths are relative, so that builds in different workspaces can share results.
    open(ws + "/Makefile", "w").write("O = $(patsubst src/%.cpp,%.o,$(wildcard src/*.cpp))\np: $O\n\tc++ -o $@ $O\n%.o: src/%.cpp\n\t$(CACHE) c++ -O2 -c $< -o $@\n")
    return sum(i if i % 2 else i + {"a": 100, "b": 200, "c": 200}[who] for i in range(N))
def variables(h, who, owner, n):
    mine = owner == "each its own"; ws = f"{h}/s/{who}"
    if tool == "sccache": return {"SCCACHE_DIR": h + "/.cache/sccache", "SCCACHE_IDLE_TIMEOUT": "60", **({"SCCACHE_SERVER_UDS": f"/tmp/pf-{os.getpid()}-{n}-{who}"} if mine else {"SCCACHE_SERVER_PORT": str(4300 + os.getpid() % 500 * 4 + n)})}
    return {"KACHE_CACHE_DIR": h + "/.cache/kache", "KACHE_LOCAL_ONLY": "1", "KACHE_CONFIG": "/dev/null", "KACHE_RUNTIME_DIR": f"/tmp/pf-{os.getpid()}-{n}-{who if mine else 'all'}"}
def build(h, who, owner, n):
    ws = f"{h}/s/{who}"; want = source(ws, who); mark = uuid.uuid4().hex; env = {**os.environ, "HOME": h, "CACHE": shutil.which(tool), **variables(h, who, owner, n)}
    for v in ("KACHE_RUNTIME_DIR",):
        if v in env: os.makedirs(env[v], exist_ok=True)
    p = subprocess.Popen(Boundary(h, h + "/s", [ws]).prefix(mark) + ["make", "-k", "-j2", "p"], cwd=ws, env=env, stdin=subprocess.DEVNULL, stdout=open(f"{h}/{who}.log", "w"), stderr=subprocess.STDOUT); p.mark, p.ws, p.want, p.log, p.t = mark, ws, want, f"{h}/{who}.log", time.time(); return p
def cancel(p, h):
    if MAC:
        record = p.log + ".record"; json.dump({"mark": p.mark}, open(record, "w")); subprocess.run([sys.executable, os.path.dirname(os.path.abspath(__file__)) + "/processes.py", "recover", record], stdout=subprocess.DEVNULL, check=True)
    else: p.kill()
def result(p):
    c = p.wait(); o = subprocess.run([p.ws + "/p"], capture_output=True, text=True).stdout.strip() if os.path.exists(p.ws + "/p") else "no program"; text = open(p.log).read()
    say = [l for l in text.splitlines() if any(w in l.lower() for w in ("error", "denied", "not permitted", "read-only", "warn", "failed"))]
    return c == 0 and o == str(p.want), f"exit {c}, {'right' if o == str(p.want) else o}, {len([f for f in os.listdir(p.ws) if f.endswith('.o')])}/{N + 1} objects, {time.time() - p.t:.1f} s" + (f" | {len(say)} complaints, first: {say[0][:150].replace(root, '')}" if say else "")
def case(n, owner, cancelled):
    h = f"{root}/{n}"; shutil.rmtree(h, True); os.makedirs(h + "/s"); os.makedirs(h + "/.cache"); s = None; env = {**os.environ, "HOME": h, **variables(h, "x", "all", n)}
    if owner == "nobody":
        os.makedirs(env.get("KACHE_RUNTIME_DIR", h), exist_ok=True)
        s = subprocess.Popen([tool, "daemon", "run"] if tool == "kache" else [tool], env={**env, **({} if tool == "kache" else {"SCCACHE_START_SERVER": "1", "SCCACHE_NO_DAEMON": "1"})}, **QUIET); time.sleep(1)
    a = build(h, "a", owner, n); time.sleep(0.7); b = build(h, "b", owner, n); out = [f"service of {owner}, " + ("first run cancelled" if cancelled else "both finish")]
    if cancelled:
        while b.poll() is None and len([f for f in os.listdir(b.ws) if f.endswith(".o")]) < 3: time.sleep(0.05)
        early = b.poll() is not None; cancel(a, h); a.wait(); out.append(f"  second had {'ALREADY ended' if early else 'not ended yet'}, {len([f for f in os.listdir(b.ws) if f.endswith('.o')])} objects")
    else: out.append("  first:  " + result(a)[1])
    ok, text = result(b); out.append("  second: " + text)
    if not ok: shutil.rmtree(b.ws); b2 = build(h, "b", owner, n); out.append("  second, repeated: " + result(b2)[1]); cancel(b2, h) if MAC else None
    c = build(h, "c", owner, n); text = result(c)[1]
    if tool == "sccache": text += " | hits of its service so far: " + next((l.split()[-1] for l in subprocess.run([tool, "--show-stats"], env={**os.environ, "HOME": h, **variables(h, "c", owner, n)}, capture_output=True, text=True).stdout.splitlines() if re.match(r"Cache hits +\d", l)), "?")
    out.append("  third: " + text)
    for p in (a, b, c): cancel(p, h) if MAC else None
    if s: s.kill(); s.wait()
    return "\n".join(out)
from concurrent.futures import ThreadPoolExecutor
os.makedirs(root, exist_ok=True); print(subprocess.run([tool, "--version"], capture_output=True, text=True).stdout.strip(), os.uname().sysname)
cases = [(0, "the first run", False), (1, "the first run", True), (2, "each its own", True), (3, "nobody", True)]
with ThreadPoolExecutor(4) as x: print("\n".join(x.map(lambda c: case(*c), cases)))
