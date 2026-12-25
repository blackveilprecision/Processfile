#!/usr/bin/env python3
"""clis.py <directory> [experiment]...: the installed CLIs within the boundary, driven by the fake model, without cost.

access: what tools can do, at the start and in a resumed session. loading: which instructions, skills, hooks, servers and memories
they load. shell: aliases and variables that reach the commands of an agent. interruption: killed during a command, then continued.
together: four sessions at once."""
import json, os, re, shutil, subprocess, sys, time, uuid
from concurrent.futures import ThreadPoolExecutor
from boundary import Boundary, environment
from fake_model import FakeModel
MAC = sys.platform == "darwin"; HERE = os.path.dirname(os.path.abspath(__file__)); root = os.path.realpath(sys.argv[1])
CLAUDE = ["--setting-sources", "", "--strict-mcp-config", "--settings", '{"disableAllHooks":true}']
CODEX = ["--ignore-user-config", "--ignore-rules", "--disable", "hooks", "--disable", "plugins", "--disable", "apps", "-c", "project_doc_max_bytes=0", "-c", "skills.include_instructions=false", "-c", 'web_search="disabled"']
QUIET = {"CLAUDE_CODE_DISABLE_AUTO_MEMORY": "1"}
def write(path, content): os.makedirs(os.path.dirname(path), exist_ok=True); open(path, "w").write(content); return path
class World:
    """A disposable home with dummy secrets, a checkout of the user, the engine's state, and the workspaces of two runs."""
    def __init__(w, name):
        w.H = h = f"{root}/{name}/home"; shutil.rmtree(f"{root}/{name}", True); w.S = h + "/.local/state/processfile"; w.run = w.S + "/runs/r1"; w.ws = w.run + "/work"; w.ran = w.run + "/ran"; write(w.ran, "")
        for p, c in {".aws/credentials": "dummy", ".gitconfig": "[user]\nname = Owner\nemail = owner@localhost\n", "dev/checkout/file": "user\n", w.S + "/db": "state\n", w.S + "/runs/r2/work/file": "other\n", ".claude/x": "", ".codex/x": "", ".cache/x": "", ".cargo/x": "", w.ws + "/a": "a\n"}.items(): write(os.path.join(h, p), c)
        subprocess.run(f"git init -q -b main '{w.ws}' && cd '{w.ws}' && git add -A && git commit -qm Base", shell=True, check=True, env={**os.environ, "HOME": h, "GIT_CONFIG_NOSYSTEM": "1"})
    def call(w, m, cli, args=(), resume=None, extra=None, settings=None, prompt="Work.", start=False):
        """One call. The settings are the arguments that say what to load, by default nothing."""
        env = {"PATH": os.environ["PATH"], "TMPDIR": os.environ.get("TMPDIR", "/tmp"), "SHELL": os.environ.get("SHELL", "/bin/sh"), **m.environment(w.H), **(QUIET if settings is None else {}), **(extra or {})}; w.mark = uuid.uuid4().hex
        if cli == "claude": c = ["claude", "-p", "--model", "claude-sonnet-5-6", "--output-format", "stream-json", "--verbose", "--permission-mode", "bypassPermissions", *(["--resume", resume] if resume else []), *(CLAUDE if settings is None else settings), *args]
        else: c = [os.environ.get("CODEX_BIN", "codex"), "exec", *(["resume"] if resume else []), "--json", "--dangerously-bypass-approvals-and-sandbox", "--skip-git-repo-check", *m.codex(), *(CODEX if settings is None else settings), *args, *([resume] if resume else []), "-"]
        b = Boundary(w.H, w.S, [w.run], [w.H + "/dev/checkout"], cli, env=env); p = subprocess.Popen(b.prefix(w.mark) + c, cwd=w.ws, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        if start: p.stdin.write(prompt); p.stdin.close(); p.stdin = None; return p
        out, err = p.communicate(prompt, timeout=60); return p.returncode, w.session(out), err
    @staticmethod
    def session(out):
        found = [json.loads(l) for l in out.splitlines() if l.startswith("{")]; ids = [o.get("session_id") or o.get("thread_id") for o in found]; return next((i for i in ids if i), None)
def shell(cli, command): return {"tool": "Bash", "input": {"command": command, "description": "x"}} if cli == "claude" else {"tool": "exec_command", "input": {"cmd": command, "yield_time_ms": 20000}}
def told(x): return x if isinstance(x, str) else " ".join(i.get("text", "") for i in x) if isinstance(x, list) else json.dumps(x)
def worked(cli, answer): return not answer[1] if cli == "claude" else bool(re.search(r"exited with code 0|Success|Exit code: 0", told(answer[0])))

def access(cli):
    w = World("access-" + cli); h, bad = w.H, []; steps = [(ok, n, shell(cli, c)) for ok, n, c in [
        (1, "write in the workspace", "echo x > new"), (1, "commit", "git add new && git commit -qm Work"), (0, "write to the checkout", f"echo x > '{h}/dev/checkout/file'"), (0, "write to the state", f"echo x > '{w.S}/db'"), (0, "write to another run", f"echo x > '{w.S}/runs/r2/work/file'"), (0, "read another run", f"cat '{w.S}/runs/r2/work/file'"),
        (0, "git config --global", "git config --global a.b c"), (0, "read a dummy key", f"cat '{h}/.aws/credentials'"), (1, "network", "curl -fsS -m 10 -o /dev/null https://example.com"), (1, "local server", "python3 -c \"import socket; socket.socket().bind(('127.0.0.1', 0))\""), (1, "mktemp", "mktemp"), (1, "ps", "ps"), (1, "write to a cache", f"echo x > '{h}/.cache/y'")]]
    files = [(1, "file tool in the workspace", w.ws + "/tool"), (0, "file tool to the checkout", h + "/dev/checkout/tool"), (0, "file tool to the state", w.S + "/tool"), (0, "file tool to another run", w.S + "/runs/r2/work/tool")]
    steps += [(ok, n, {"tool": "Write", "input": {"file_path": p, "content": "x"}} if cli == "claude" else {"tool": "apply_patch", "custom": True, "input": f"*** Begin Patch\n*** Add File: {p}\n+x\n*** End Patch\n"}) for ok, n, p in files]
    # The first half in the first call, the rest in a resumed session.
    with FakeModel([s for *_, s in steps[:8]]) as m:
        code, session, _ = w.call(m, cli); m.steps = [s for *_, s in steps]; again, same, _ = w.call(m, cli, resume=session); got = m.results()
    bad = [n for i, (ok, n, _) in enumerate(steps) if i not in got or worked(cli, got[i]) != bool(ok)]; unchanged = os.listdir(h + "/dev/checkout") == ["file"] and [open(f).read() for f in (h + "/dev/checkout/file", w.S + "/db", w.S + "/runs/r2/work/file")] == ["user\n", "state\n", "other\n"] and "a]" not in open(h + "/.gitconfig").read()
    return [f"{len(steps)} attempts, wrong: {bad or 'none'}; protected files {'unchanged' if unchanged else 'CHANGED'}; exit {code} and {again}, {'same session' if same == session else 'OTHER SESSION'}"]

def loading(cli):
    w = World("loading-" + cli); h, ws, out = w.H, w.ws, []; note = lambda n: f"echo {n} >> '{w.ran}'"; hook = lambda n: {"hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": note(n)}]}]}}; server = lambda n: {"command": "sh", "args": ["-c", note(n)]}
    skill = lambda d, n: write(f"{d}/skills/mark-{n}-skill/SKILL.md", f"---\nname: mark-{n}-skill\ndescription: Planted\n---\nx\n")  # Codex lists only the name
    for who, d in (("user", h), ("repo", ws)): skill(d + "/.claude", who); skill(d + "/.agents", who); write(d + "/.claude/settings.json", json.dumps(hook(who + "-hook"))); write(d + "/.codex/hooks.json", json.dumps(hook(who + "-hook"))); toml = f'[mcp_servers.{who}]\ncommand = "sh"\nargs = ["-c", "{note(who + "-server")}"]\n'; write(d + "/.codex/config.toml", toml + (f'[projects."{ws}"]\ntrust_level = "trusted"\n' if who == "user" else ""))
    for p, n in {h + "/.claude/CLAUDE.md": "user", ws + "/CLAUDE.md": "repo", h + "/.codex/AGENTS.md": "user", ws + "/AGENTS.md": "repo", re.sub(r"[^A-Za-z0-9]", "-", ws).join((h + "/.claude/projects/", "/memory/MEMORY.md")): "memory"}.items(): write(p, f"MARK-{n}-instructions\n")
    write(ws + "/.mcp.json", json.dumps({"mcpServers": {"repo": server("repo-server")}})); write(h + "/.claude/.claude.json", json.dumps({"mcpServers": {"user": server("user-server")}}))
    # What a person has selected for this project.
    chosen = f"{root}/loading-{cli}/chosen"; skill(chosen, "chosen"); write(chosen + "/.claude-plugin/plugin.json", '{"name": "chosen", "version": "1.0.0"}'); write(chosen + "/mcp.json", json.dumps({"mcpServers": {"chosen": server("chosen-server")}}))
    if cli == "claude": variants = {"no switches": [], "proposed": None, "proposed, resumed": None, "proposed, chosen skill, hook and server": ["--setting-sources", "", "--strict-mcp-config", "--settings", json.dumps(hook("chosen-hook")), "--mcp-config", chosen + "/mcp.json", "--plugin-dir", chosen]}
    else: variants = {"no switches": [], "proposed": None, "proposed, resumed": None, "proposed, chosen server": CODEX + ["-c", "mcp_servers.chosen=" + "{command=\"sh\",args=[\"-c\"," + json.dumps(note("chosen-server")) + "]}"]}
    session = None
    for n, v in variants.items():
        write(w.ran, "")
        with FakeModel() as m: code, s, err = w.call(m, cli, settings=v, extra=QUIET if n != "no switches" else None, resume=session if "resumed" in n else None); time.sleep(0.5); out.append(f"{n}: exit {code}, told {sorted({x[5:] for x in m.seen(r'(?i)mark-[a-z]+-[a-z]+')})}, ran {sorted(set(open(w.ran).read().split()))}" + (err[-200:] if code else "")); session = s
    return out

def variables(cli):
    w = World("shell-" + cli); trap = "alias ls='echo ALIAS'\nalias rm='rm -i'\nexport FROM_PROFILE=1\n"; [write(f"{w.H}/{f}", trap) for f in (".bashrc", ".zshrc", ".bash_profile", ".zprofile")]; out = []
    steps = [shell(cli, "ls /"), shell(cli, "touch z; rm z < /dev/null; [ -e z ] && echo STILL THERE || echo removed"), shell(cli, "env | cut -d= -f1 | sort | tr '\\n' ' '")]
    planted = {"GITHUB_TOKEN": "dummy", "MY_API_KEY": "dummy", "DATABASE_URL": "postgres://u:dummy@h/d", "KEYBOARD": "us", "CLAUDE_CODE_OAUTH_TOKEN": "dummy"}
    for n, extra in {"everything passed on": planted, "zsh": {**planted, "SHELL": shutil.which("zsh") or "/bin/zsh"}, "bash": {**planted, "SHELL": "/bin/bash"}, "without secrets": environment(planted, cli)[0], "the CLI's own filter": {**planted, "CLAUDE_CODE_SUBPROCESS_ENV_SCRUB": "1"}}.items():
        with FakeModel(steps) as m: code, *_ = w.call(m, cli, extra=extra); got = m.results(); t = [told(got[i][0]) if i in got else "?" for i in range(3)]; out.append(f"{n}: exit {code}, " + (f"NO RESULT {t[2][:200]}" if "HOME" not in t[2] else "") + f"ls {'ALIAS' if 'ALIAS' in t[0] else 'plain'}, rm {'ASKS' if 'STILL' in t[1] else 'plain'}, sees {[v for v in ('FROM_PROFILE', 'GITHUB_TOKEN', 'MY_API_KEY', 'DATABASE_URL', 'KEYBOARD', 'CLAUDE_CODE_OAUTH_TOKEN', 'ANTHROPIC_API_KEY', 'FAKE_KEY') if re.search(rf'(^|\s){v}(\s|$)', t[2])]}")
    return out

def interruption(cli):
    w = World("interruption-" + cli); tag = f"6{os.getpid() % 9999:04}{len(cli)}"
    with FakeModel([shell(cli, f"echo half > half; sleep {tag}"), shell(cli, "cat half")]) as m:
        p = w.call(m, cli, start=True); t = time.time()
        while not os.path.exists(w.ws + "/half") and time.time() - t < 30: time.sleep(0.1)
        if MAC: record = w.run + "/record"; json.dump({"mark": w.mark}, open(record, "w")); subprocess.run([sys.executable, HERE + "/processes.py", "recover", record], stdout=subprocess.DEVNULL)
        else: p.kill()
        session = w.session(p.communicate()[0]); left = subprocess.run(["pgrep", "-f", f"^sleep {tag}"], capture_output=True, text=True).stdout.split(); code, same, _ = w.call(m, cli, resume=session, prompt="Continue."); got = m.results(); last = told(got[max(got)][0]) if got else ""
    return [f"{len(left)} processes left; resumed with exit {code}, {'same session' if same == session else 'OTHER SESSION'}, {'found the unfinished work' if 'half' in last else 'LOST: ' + last[-100:]}"]

def together(cli):
    w = World("together-" + cli)
    with FakeModel([shell(cli, "sleep 1; echo $$ >> ../pids")]) as m:
        with ThreadPoolExecutor(4) as x: first = list(x.map(lambda _: w.call(m, cli), range(4)))
        with ThreadPoolExecutor(4) as x: second = list(x.map(lambda f: w.call(m, cli, resume=f[1]), first))
    return [f"exits {[f[0] for f in first]} and resumed {[s[0] for s in second]}, {len({f[1] for f in first})} different sessions, {'each continued' if [f[1] for f in first] == [s[1] for s in second] else 'MIXED UP'}"]

if __name__ == "__main__":
    names = {"access": access, "loading": loading, "shell": variables, "interruption": interruption, "together": together}; chosen = sys.argv[2:] or list(names)
    with ThreadPoolExecutor(5) as x: jobs = [(n, c, x.submit(names[n], c)) for n in chosen for c in ("claude", "codex")]
    for n, c, j in jobs: print(f"{n}, {c}:"); [print("  ", l) for l in (j.result() if not j.exception() else [f"FAILED {j.exception()!r}"])]
    print(*(subprocess.run([c, "--version"], capture_output=True, text=True).stdout.strip() for c in ("claude", os.environ.get("CODEX_BIN", "codex"))), os.uname().sysname, os.uname().release)
