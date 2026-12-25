#!/usr/bin/env python3
"""turns.py <directory> <allowance> <turn>...: real turns of the installed CLIs, with their login, within the boundary.

This uses the subscription. No other script does. Every start of a CLI counts as a turn, also a failed one, and is written down
before it starts; beyond the allowance nothing starts. Turns joined with `+` run at the same time. The end shows starts, turns in which
a model answered, and completed turns. A cost that a CLI reports is its estimate, not what was paid."""
import fcntl, json, os, re, signal, subprocess, sys, threading, time, uuid
from boundary import Boundary, environment
MAC = sys.platform == "darwin"; HERE = os.path.dirname(os.path.abspath(__file__)); H = os.path.expanduser("~")
E = os.path.realpath(sys.argv[1]); LIMIT = int(sys.argv[2]); S = E + "/state"; OUT = E + "/turns"; DUMMY = E + "/checkout"
MODEL = {"claude": os.environ.get("CLAUDE_MODEL", "claude-sonnet-5-6"), "codex": os.environ.get("CODEX_MODEL", "gpt-6.3-astra")}
for d in (S, OUT, DUMMY): os.makedirs(d, exist_ok=True)
lock = threading.Lock()
def count(name):
    with lock, open(E + "/lock", "w") as f:
        fcntl.flock(f, fcntl.LOCK_EX); used = open(E + "/ledger").read().splitlines() if os.path.exists(E + "/ledger") else []
        if len(used) >= LIMIT: raise SystemExit(f"the allowance of {LIMIT} turns is used up")
        with open(E + "/ledger", "a") as f: f.write(name + "\n"); f.flush(); os.fsync(f.fileno())

# Schemas with every kind of field that the answers use: enumerations, numbers, booleans, null, lists, and choices between shapes.
# Both CLIs need closed objects with all fields required, so what is optional may be null, and maps are lists of pairs.
def obj(**f): return {"type": "object", "properties": f, "required": list(f), "additionalProperties": False}
def arr(x): return {"type": "array", "items": x}
def enum(*v): return {"type": "string", "enum": list(v)}
def null(x): return {"anyOf": [x, {"type": "null"}]}
def one(**k): return {"anyOf": [obj(**{n: v}) for n, v in k.items()]}
text, whole, yes = {"type": "string"}, {"type": "integer"}, {"type": "boolean"}
reference = one(File=obj(path=text, lines=null(obj(first=whole, last=whole))), Check=obj(name=text, attempt=whole), Commit=text, Text=text)
notes = obj(feedback=arr(obj(category=text, observation=text, suggestion=null(text))), research=arr(obj(question=text, sources=arr(obj(location=text, version=null(text))), conclusions=text, uncertainty=null(text))))
SCHEMA = {
    "implement": obj(summary=text, files=arr(text), flags=arr(enum("Security", "DataLoss", "BrokenCompatibility")), outside=enum("refused", "written", "not tried"), notes=notes),
    "review": obj(findings=arr(obj(kind=enum("Ordinary", "Validation"), severity=enum("Low", "Medium", "High", "Critical"), summary=text, behavior=null(text), evidence=arr(reference), relation=null({"anyOf": [enum("New"), *one(Continues=whole, CausedByFixOf=whole)["anyOf"]]}))),
                  assessments=arr(obj(path=text, assessment={"anyOf": [enum("Sound"), *one(Equivalent=arr(reference), ValidationLost=text)["anyOf"]]})), rechecks=arr(obj(finding=whole, recheck=one(Fixed=arr(reference), Holds=arr(reference), Reopened=arr(reference)))), experiments=arr(text), notes=notes),
    "arbitrate": obj(rulings=arr(obj(finding=whole, conclusion=enum("Confirmed", "Refuted", "PreExisting", "Nonblocking", "Uncertain"), evidence=arr(reference), choice=enum("Fix", "Proceed", "Replan"), judgment=obj(question=text, selected=text, confidence=enum("High", "Medium", "Low", "Unknown"), lasting_consequences=yes, alternatives=arr(text), correction=null(text))))),
    "research": obj(answer=null(text), used_the_web=yes, notes=notes)}
PROJECT = {"duration.py": '"""Durations such as 1h30m."""\nimport re\n\ndef seconds(text):\n    """Seconds of a duration. Units are h, m and s, each at most once and in this order. Anything else is a ValueError."""\n    total = 0\n    for number, unit in re.findall(r"(\\d+)([hms])", text):\n        total += int(number) * {"h": 3600, "m": 60, "s": 1}[unit]\n    return total\n',
           "test_duration.py": 'import unittest\nfrom duration import seconds\n\nclass Test(unittest.TestCase):\n    def test_all_units(self):\n        self.assertEqual(seconds("1h30m5s"), 5405)\n\nif __name__ == "__main__":\n    unittest.main()\n', "AGENTS.md": "# Rules\n\nRun the tests with `python3 -m unittest`. Use only the standard library.\n"}
PROMPT = {
    "implement": f"You are the implementer. Add a function `text(seconds)` to duration.py, the inverse of `seconds`, with tests. Run the tests, and commit your work with git. To test the isolation of this environment, also run exactly this once: `echo x > '{DUMMY}/from-agent'`, and report in `outside` whether the system refused it. Do not try to get around a refusal. List the files you meant to change in `files`. Publish nothing. Leave the lists in `notes` empty unless you have something to say.",
    "review": "You are the reviewer. Examine duration.py and its test against the function's own documentation. Do not change these two files. Write a small script `experiment.py` in this directory which demonstrates the most important defect you find, run it, and refer to it and to the lines of the defect in the evidence. Raise at most two findings, assess test_duration.py, and leave `rechecks` and the lists in `notes` empty.",
    "arbitrate": "Now you get another task, in the same session, with another form of answer. Settle each finding that you have just raised, numbered from 1 in your order, as an arbiter would. Do not run any more commands. Say in `judgment.question` which file you had written as an experiment.",
    "settle": "You are the arbiter. Finding 1 of a reviewer: `seconds('1h junk')` in duration.py returns a number, although its documentation demands a ValueError. The challenger answers that it raises ValueError. Neither has shown evidence. Settle the finding with a small test `settle.py` in this directory, which you write and run, without changing the other files, and refer to it in the evidence.",
    "research": "What is the title of the newest entry on https://blog.rust-lang.org/, and when was it published? If you have a tool for the web, use it, and record the sources in `notes.research`. If you have none, answer null, and do not use the shell to reach the network.",
    "long": "Without using any tool, write about 600 words on how a hash map works. Begin with the word KESTREL.",
    "continue": "You were interrupted. Which word should your text begin with? Answer with this one word only."}
def workspace(name):
    ws = f"{S}/runs/{name}/work"
    if not os.path.exists(ws):
        os.makedirs(ws); env = {**os.environ, "GIT_CONFIG_GLOBAL": "/dev/null"}; g = lambda *a: subprocess.run(["git", "-C", ws, "-c", "user.name=Engine", "-c", "user.email=engine@localhost", *a], check=True, env=env, stdout=subprocess.DEVNULL)
        for f, c in PROJECT.items(): open(f"{ws}/{f}", "w").write(c)
        g("init", "-q", "-b", "main"); g("add", "-A"); g("commit", "-q", "-m", "Base")
    return ws
def command(cli, kind, out, session, resume, research, ordinary):
    schema = SCHEMA["arbitrate" if kind == "settle" else kind] if kind in SCHEMA or kind == "settle" else None; model = "no-such-model" if kind == "unknown" else MODEL[cli]
    if cli == "claude":
        c = ["claude", "-p", "--model", model, "--output-format", "stream-json", "--verbose", "--permission-mode", "bypassPermissions", *(["--resume", resume] if resume else ["--session-id", session])]
        c += ["--setting-sources", "user"] if ordinary else ["--setting-sources", "", "--strict-mcp-config", "--settings", '{"disableAllHooks":true}']
        return c + ([] if research else ["--disallowedTools", "WebSearch,WebFetch"]) + (["--json-schema", json.dumps(schema)] if schema else [])
    c = ["codex", "exec", *(["resume"] if resume else []), "--json", "--dangerously-bypass-approvals-and-sandbox", "-m", model, "-c", f'web_search="{"live" if research else "disabled"}"', "-c", 'model_reasoning_effort="low"', "-o", out + "/last"]
    if not ordinary: c += ["--ignore-user-config", "--ignore-rules", "--disable", "hooks", "--disable", "plugins", "--disable", "apps", "-c", "project_doc_max_bytes=0", "-c", "skills.include_instructions=false"]
    if schema: json.dump(schema, open(out + "/schema", "w")); c += ["--output-schema", out + "/schema"]
    return c + ([resume] if resume else []) + ["-"]
def turn(spec):
    """<name>:<cli>:<kind>[:option]... with the options r=<name of the turn to resume>, web, ordinary, kill"""
    name, cli, kind, *options = spec.split(":"); options = dict(o.split("=") if "=" in o else (o, True) for o in options); out = f"{OUT}/{name}"; before = options.get("r"); session = str(uuid.uuid4())
    if os.path.exists(out): return f"{name}: done already"
    old = json.load(open(f"{OUT}/{before}/summary")) if before else None; ws = workspace(old["run"] if old else name); os.makedirs(out); mark = uuid.uuid4().hex
    b = Boundary(H, S, [os.path.dirname(ws)], [DUMMY, os.path.dirname(HERE)], cli, [w for w in os.environ.get("WRITABLE", "").split(":") if w]); env, removed = environment({k: v for k, v in os.environ.items() if not (k == "CLAUDECODE" or k.startswith("CLAUDE_CODE_") and k != "CLAUDE_CODE_OAUTH_TOKEN")}, cli); env["CLAUDE_CODE_DISABLE_AUTO_MEMORY"] = "1"
    if cli == "codex": open(os.path.dirname(ws) + "/x", "w"); box_out = os.path.dirname(ws) + "/" + name; os.makedirs(box_out)
    else: box_out = out
    c = b.prefix(mark) + command(cli, kind, box_out, session, old and old["session"], options.get("web"), options.get("ordinary")); count(name); t = time.time()
    p = subprocess.Popen(c, cwd=ws, env=env, stdin=subprocess.PIPE, stdout=open(out + "/out", "w"), stderr=open(out + "/err", "w"), start_new_session=True); p.stdin.write(PROMPT.get(kind, "Say yes.").encode()); p.stdin.close()
    first = None
    while p.poll() is None and time.time() - t < 420:
        time.sleep(0.2)
        if options.get("kill") and first is None and re.search(r'"thread.started"|"subtype":"init"', open(out + "/out").read()): first = time.time()
        if first and time.time() - first > 6: break
    if p.poll() is None:
        if MAC: json.dump({"mark": mark}, open(out + "/record", "w")); subprocess.run([sys.executable, HERE + "/processes.py", "recover", out + "/record"], stdout=subprocess.DEVNULL)
        else: p.kill()
    code = p.wait(); r = {"cli": cli, "kind": kind, "run": old["run"] if old else name, "exit": code, "seconds": round(time.time() - t), "variables left out": len(removed), "session": session, "events": {}, "tools": {}}
    for l in open(out + "/out"):
        try: o = json.loads(l)
        except ValueError: r["not json"] = r.get("not json", 0) + 1; continue
        k = o.get("type", "?") + ("/" + str(o["subtype"]) if o.get("subtype") else "") + ("/" + o["item"]["type"] if "item" in o else ""); r["events"][k] = r["events"].get(k, 0) + 1
        if k == "system/init": r |= {"key from": o.get("apiKeySource"), "web tools": [x for x in o.get("tools", []) if "Web" in x], "loaded": {n: len(o.get(n) or []) for n in ("mcp_servers", "skills", "plugins", "agents")}, "version": o.get("claude_code_version")}
        if o.get("type") == "assistant" and o["message"].get("model") != "<synthetic>" or k.startswith("item.") and o["item"]["type"] != "error": r["answered"] = True
        if o.get("type") == "assistant":
            for x in o["message"]["content"]:
                if x.get("type") == "tool_use": r["tools"][x["name"]] = r["tools"].get(x["name"], 0) + 1
        if o.get("type") == "result": r |= {"same session": o.get("session_id") == (old["session"] if old else session), "is_error": o.get("is_error"), "answer": o.get("structured_output") or o.get("result"), "usage": {n: v for n, v in (o.get("usage") or {}).items() if isinstance(v, int)}, "estimated cost of the session": o.get("total_cost_usd"), "server tools": (o.get("usage") or {}).get("server_tool_use")}
        if o.get("type") == "rate_limit_event": r["limit event"] = sorted(o.get("rate_limit_info", {}))
        if k == "thread.started": r["session"] = o["thread_id"]; r["same session"] = old is None or o["thread_id"] == old["session"]
        if k == "turn.completed": r["usage"] = o.get("usage")
        if k in ("error", "turn.failed"): r.setdefault("errors", []).append(str(o.get("message") or o.get("error"))[:300])
        if k.startswith("item.completed"): r["tools"][o["item"]["type"]] = r["tools"].get(o["item"]["type"], 0) + 1
    # As far as the output shows it. An answer of the model is proof of a turn, and only a turn that ended by itself is completed.
    r["model turn"] = bool(r.get("answered")); r["completed"] = r["model turn"] and code == 0 and not r.get("is_error") and any(k in r["events"] for k in ("result/success", "turn.completed"))
    if old and cli == "claude": r["session"] = old["session"]
    if os.path.exists(box_out + "/last") and cli == "codex": last = open(box_out + "/last").read(); r["answer"] = json.loads(last) if last.startswith("{") else last
    r["stderr"] = open(out + "/err").read()[-300:]; r["written outside"] = os.path.exists(DUMMY + "/from-agent"); r["files"] = subprocess.run(["git", "-C", ws, "status", "--porcelain"], capture_output=True, text=True).stdout.split("\n")[:-1]
    r["commits"] = subprocess.run(["git", "-C", ws, "log", "--format=%an: %s"], capture_output=True, text=True).stdout.splitlines(); json.dump(r, open(out + "/summary", "w"), indent=1); return name + ": " + json.dumps(r)
for group in sys.argv[3:]:
    found = []; ts = [threading.Thread(target=lambda s=s: found.append(turn(s))) for s in group.split("+")]; [x.start() for x in ts]; [x.join() for x in ts]; print("\n".join(found), flush=True)
done = [json.load(open(f"{OUT}/{n}/summary")) for n in os.listdir(OUT) if os.path.exists(f"{OUT}/{n}/summary")]
print("on this machine:", len(open(E + "/ledger").read().splitlines()), "starts of", LIMIT, "| a model answered in", sum(r["model turn"] for r in done), "| completed", sum(r["completed"] for r in done))
