#!/usr/bin/env python3
"""processes.py <directory>: whether all processes of a run end, and no others, after its supervisor was killed.

macOS: the rules of a run forbid 16 random service names, and not 16 others. Only a process for which exactly that holds belongs
to it. All others, under rules of their own or none, are never signalled. Linux: the kernel ends the
PID namespace of the run. Its identity is recorded, so that a later program can wait until no process has it, without signalling."""
import ctypes, errno, json, os, random, signal, subprocess, sys, time, uuid
from boundary import Boundary, names
MAC = sys.platform == "darwin"; HERE = os.path.dirname(os.path.abspath(__file__)); FAIL = None
QUIET = dict(stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
if MAC:
    lib = ctypes.CDLL(None, use_errno=True); procs = ctypes.CDLL("/usr/lib/libproc.dylib")
    # The name is a variadic argument, which arm64 passes on the stack, so the registers are filled up.
    lookup = ctypes.CFUNCTYPE(ctypes.c_int, ctypes.c_int, ctypes.c_char_p, ctypes.c_int, *([ctypes.c_long] * 5), ctypes.c_char_p, use_errno=True)(("sandbox_check", lib))
def refused(pid, name):
    """Whether the rules of a process forbid the name. None if it is gone."""
    if FAIL == "all" or FAIL == pid: raise OSError(errno.EPERM, "simulated")
    ctypes.set_errno(0); r = lookup(pid, b"mach-lookup", 2 | 0x40000000, 0, 0, 0, 0, 0, name.encode()); e = ctypes.get_errno()
    if r in (0, 1): return bool(r)
    if e == errno.ESRCH: return None
    raise OSError(e, os.strerror(e))
def kind(pid, mark):
    no, yes = names(mark)
    try:
        first = refused(pid, no[0]), refused(pid, yes[0])
        if first == (True, False): return "ours" if all(refused(pid, n) for n in no) and not any(refused(pid, n) is not False for n in yes) else "own rules"
    except OSError: return "unclear"
    return "gone" if None in first else "own rules" if any(first) else "other"
def everyone():
    if FAIL == "list": return None
    n = procs.proc_listpids(4, os.getuid(), None, 0)
    if n <= 0: return None
    a = (ctypes.c_int * (n // 2))(); n = procs.proc_listpids(4, os.getuid(), a, ctypes.sizeof(a)); return [p for p in a[:n // 4] if p] if 0 < n < ctypes.sizeof(a) else None  # None: failed or cut off
def sort(mark):
    kinds = {}; found = everyone()
    if found is None: return {"unclear": ["the list of processes"]}
    for p in found: kinds.setdefault(kind(p, mark), []).append(p)
    return kinds
def recover(record):
    mark = json.load(open(record))["mark"]; t = time.time(); rounds = ended = empty = 0; unclear = []
    while empty < 2 and rounds < 200:
        kinds = sort(mark); found, unclear = kinds.get("ours", []), kinds.get("unclear", []); rounds += 1; empty = 0 if found else empty + 1; stopped = []
        for p in found:  # all are stopped before one ends, so that they start nothing new
            # Looked at again right before. If the number still changes hands in between, a stranger is stopped for a moment, not ended.
            try:
                if kind(p, mark) == "ours": os.kill(p, signal.SIGSTOP); stopped.append(p)
            except OSError: pass
        for p in stopped:  # a stopped process cannot end by itself, so its number is not given to another one
            sure = kind(p, mark) == "ours"
            try: os.kill(p, signal.SIGKILL if sure else signal.SIGCONT); ended += sure
            except OSError: pass
        time.sleep(0.02)
    if empty < 2: unclear = unclear or ["what is left"]
    return f"{ended} ended in {rounds} rounds, {round((time.time() - t) * 1000)} ms" + (f"; {len(unclear)} UNCLEAR, not signalled: the run pauses" if unclear else "")
def members(space):
    found = []
    for p in filter(str.isdigit, os.listdir("/proc")):
        try:
            if os.stat(f"/proc/{p}").st_uid == os.getuid(): found += [int(p)] if os.readlink(f"/proc/{p}/ns/pid") == space else []
        except (FileNotFoundError, ProcessLookupError): pass  # gone
        except PermissionError:
            if os.path.exists(f"/proc/{p}"): unreadable.add(int(p))
    return found
unreadable = set()
def settle(record):
    """Linux: how long it took until the namespace was empty. None, so that the run pauses: not empty in 10 s. Without a recorded
    namespace the command was never told to begin."""
    space = json.load(open(record)).get("space"); t = time.time()
    while space and members(space):
        if time.time() - t > 10: return None
        time.sleep(0.005)
    return time.time() - t
def supervise(record, home, command):
    mark = uuid.uuid4().hex; b = Boundary(home, home + "/s", [home + "/s/r"])
    with open(record + ".new", "w") as f: json.dump({"mark": mark}, f); f.flush(); os.fsync(f.fileno())
    os.rename(record + ".new", record); r, w = os.pipe(); ready, tell = os.pipe()
    # The command says from within the rules that it is ready, and begins only when told. If the supervisor dies before that, it
    # ends by itself.
    gate = ["sh", "-c", f'{"echo ready" if MAC else "readlink /proc/self/ns/pid"} >&{tell}; read -r go <&{r} && [ "$go" = go ] || exit 1; exec {r}<&- {tell}>&-; exec "$@"', "gate"]
    c = subprocess.Popen(b.prefix(mark) + gate + command, pass_fds=[r, tell], start_new_session=True); os.close(r); os.close(tell)
    space = os.read(ready, 100).decode().strip()
    with open(record + ".new", "w") as f: json.dump({"mark": mark, "space": space}, f); f.flush(); os.fsync(f.fileno())
    os.rename(record + ".new", record); os.write(w, b"go\n"); os.close(w); c.wait()
if sys.argv[1:2] == ["supervise"]: supervise(sys.argv[2], sys.argv[3], sys.argv[4:]); sys.exit()
if sys.argv[1:2] == ["recover"]: print(recover(sys.argv[2])); sys.exit()

root = os.path.realpath(sys.argv[1]); subprocess.run(["rm", "-rf", root]); os.makedirs(root); det = root + "/detach"; subprocess.run(["cc", "-o", det, HERE + "/detach.c"], check=True)
number = lambda n: f"{n}{os.getpid() % 99999:05}"
def alive(tag):
    ps = subprocess.run(["ps", "-axww", "-o", "pid=,args="], capture_output=True, text=True).stdout.splitlines()
    return [int(l.split()[0]) for l in ps if tag in l and not any(x in l for x in ("supervise", "bwrap", "sandbox-exec", "gate"))]
def start(name, script, wait=1.0):
    h = f"{root}/{name}"; os.makedirs(h + "/s/r"); s = subprocess.Popen([sys.executable, __file__, "supervise", h + "/record", h, "sh", "-c", script], **QUIET); time.sleep(wait); return h + "/record", s
def kill(s): s.kill(); s.wait(); time.sleep(0.4)
wrong = 0
def expect(what, ok):
    global wrong; wrong += not ok; print("ok   " if ok else "WRONG", what)

A, B, C, S = (number(n) for n in range(4, 8))
one, s1 = start("one", f"{det} sleep {A}; {det} env -i /bin/sleep {A}; {det} {det} sleep {A}; (sleep {A} &) ; sleep {A} & wait"); two, s2 = start("two", f"{det} sleep {B}; sleep {B}")
strangers = {}
if MAC:
    basic = '(allow process*)(allow file-read*)(allow sysctl*)(allow file-write* (subpath "/dev"))'
    for n, rules in {"everything forbidden": f"(deny default){basic}", "no services": "(allow default)(deny mach-lookup)", "our names forbidden": '(allow default)(deny mach-lookup (global-name-prefix "processfile."))',
                     "a name like ours forbidden": '(allow default)(deny mach-lookup (global-name "processfile.none"))'}.items():
        strangers[n] = subprocess.Popen(["sandbox-exec", "-p", "(version 1)" + rules, "/bin/sleep", S], **QUIET)
    for i in range(8): strangers[f"half of all names forbidden, {i}"] = subprocess.Popen(["sandbox-exec", "-p", f'(version 1)(allow default)(deny mach-lookup (global-name-regex #"^processfile\\.[0-9a-f]*{i:x}.$|[{i:x}-{i + 7:x}]$"))', "/bin/sleep", S], **QUIET)
else: strangers["another bubblewrap"] = subprocess.Popen(["bwrap", "--ro-bind", "/", "/", "--unshare-pid", "--die-with-parent", "sleep", S], **QUIET)
time.sleep(1); [print("     a stranger did not start:", n) for n, p in strangers.items() if p.poll() is not None]; expect(f"{len(alive(A))} processes in the first run, {len(alive(B))} in the second, {len(strangers)} strangers", len(alive(A)) >= 5 and all(p.poll() is None for p in strangers.values()))

if not MAC:
    space = json.load(open(one))["space"]; expect(f"the namespace of the first run is known, with {len(members(space))} processes", len(members(space)) >= len(alive(A))); print(f"     finding them took {(lambda t: (members(space), round((time.time() - t) * 1000))[1])(time.time())} ms")
kill(s1); print("     after the supervisor was killed:", len(alive(A)))
if MAC:
    mark = json.load(open(one))["mark"]; kinds = sort(mark); print("     all processes of this user:", {k: len(v) for k, v in kinds.items()}); [print(f"       {n}: {kind(p.pid, mark)}") for n, p in strangers.items()]
    before = len(alive(A)); FAIL = "all"; print("     no lookup works:", recover(one)); expect("nothing was signalled", len(alive(A)) == before)
    FAIL = "list"; print("     the list of processes fails:", recover(one)); expect("nothing was signalled", len(alive(A)) == before)
    FAIL = alive(A)[-1]; print("     one lookup fails:", recover(one)); expect("only that one is left", alive(A) == [FAIL]); FAIL = None; print("     recovery:", recover(one))
expect("the first run is gone", not alive(A)); expect("the second is untouched", len(alive(B)) >= 2)
expect("so are all strangers", all(p.poll() is None for p in strangers.values())); kill(s2)
if MAC: recover(two)
expect("the second is gone", not alive(B)); [p.kill() for p in strangers.values()]
spin = f'f() {{ i=0; while [ $i -lt 4000 ]; do i=$((i+1)); {det} sh -c "sleep 0.05; : {C}"; sleep 0.01; done; }}; f & {det} sh -c "i=0; while [ \\$i -lt 4000 ]; do i=\\$((i+1)); (sleep 0.03; : {C}) & sleep 0.01; done" & wait'
r, s = start("spin", spin, 1.5); expect("processes that keep starting others", alive(C)); kill(s)
if MAC: print("     recovery:", recover(r))
expect("they are gone", not alive(C))
if sys.argv[2:] == ["short"]: sys.exit(wrong)
random.seed(1); D = number(8); began = 0; slowest = 0
for i in range(60):  # killed at any moment, also before the command has begun
    r, s = start(f"early{i}", f"touch {root}/early{i}/s/r/began; {det} sleep {D}; sleep {D}", random.uniform(0.02, 0.2)); s.kill(); s.wait()
    if os.path.exists(r):
        if MAC: recover(r)
        else: waited = settle(r); slowest = max(slowest, 99 if waited is None else waited)
    began += os.path.exists(f"{root}/early{i}/s/r/began")
expect(f"supervisor killed at 60 random moments, {began} after the command had begun: {len(alive(D))} left" + ("" if MAC else f", empty after at most {round(slowest * 1000)} ms"), not alive(D)); print(f"     processes of this user whose namespace could not be read: {len(unreadable)}"); print(f"{wrong} wrong, {os.uname().sysname} {os.uname().release}")
