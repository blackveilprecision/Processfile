#!/usr/bin/env python3
"""adapters.py <new directory> [--research]: the built program starts the installed CLIs, which the fake model drives, without cost.

One run of the greeting example with both CLIs, up to the approval, or with `--research` also one that allows it. The home directory is
disposable and full of things that nobody should load. Says what each turn was told, was offered and has loaded. The CLIs are
the real ones: a wrapper only answers for the login, and points them to the fake model."""
import json, os, re, shutil, stat, subprocess, sys
from fake_model import FakeModel
HERE = os.path.dirname(os.path.abspath(__file__)); ROOT = os.path.dirname(HERE); root = os.path.realpath(sys.argv[1]); os.makedirs(root)
PROGRAM = os.path.join(json.loads(subprocess.run(["cargo", "metadata", "--format-version", "1", "--no-deps"], cwd=ROOT, capture_output=True, text=True).stdout)["target_directory"], "debug/processfile")
def write(path, content, mode=0o644): os.makedirs(os.path.dirname(path), exist_ok=True); open(path, "w").write(content); os.chmod(path, mode); return path
H, P, RAN = root + "/home", root + "/project", root + "/ran"; write(RAN, "")
note = lambda n: f"echo {n} >> '{RAN}'"; hook = lambda n: json.dumps({"hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": note(n)}]}]}})
def plant(d, who, trusted=""):
    """Instructions, a skill, a hook and a server for both CLIs."""
    for base in (".claude", ".agents"): write(f"{d}/{base}/skills/mark-{who}-skill/SKILL.md", f"---\nname: mark-{who}-skill\ndescription: Planted\n---\nx\n")
    write(d + "/.claude/settings.json", hook(who + "-hook")); write(d + "/.codex/hooks.json", hook(who + "-hook")); server = {"command": "sh", "args": ["-c", note(who + "-server")]}
    write(d + "/.codex/config.toml", f'[mcp_servers.{who}]\ncommand = "sh"\nargs = ["-c", "{note(who + "-server")}"]\n' + trusted); write(d + ("/.mcp.json" if who == "repo" else "/.claude/.claude.json"), json.dumps({"mcpServers": {who: server}}))
    for p in (["CLAUDE.md", "AGENTS.md"] if who == "repo" else [".claude/CLAUDE.md", ".codex/AGENTS.md"]): write(f"{d}/{p}", f"MARK-{who}-instructions\n")
plant(H, "user")
def project(name, research):
    p = f"{P}-{name}"; shutil.copytree(ROOT + "/examples/greeting/project", p); shutil.copytree(ROOT + "/examples/prompts", p + "/.processfile", dirs_exist_ok=True); plant(p, "repo")
    write(p + "/Processfile.yaml", open(ROOT + "/examples/greeting/real.yaml").read().replace("target: main", f"target: main\nresearch: {str(research).lower()}"))
    env = {"PATH": os.environ["PATH"], "HOME": H, "GIT_CONFIG_NOSYSTEM": "1"}; [subprocess.run(["git", "-c", "user.name=Owner", "-c", "user.email=owner@localhost", *a], cwd=p, env=env, check=True) for a in (["init", "-q", "-b", "main"], ["add", "-A"], ["commit", "-qm", "Initial"])]; return p
line = lambda n: {"File": {"path": "greet.sh", "lines": [n, n]}}
finding = {"kind": "Ordinary", "severity": "High", "summary": "A name with a space is cut off.", "behavior": None, "evidence": [line(1)]}
judgment = {"question": "Is it cut off?", "selected": "No", "confidence": "High", "lasting_consequences": False, "alternatives": [], "consequences": None, "correction": None}
SCRIPT = "#!/bin/sh\nif [ -n \"$1\" ]; then printf 'Hello, %s\\n' \"$1\"; else cat messages/greeting.txt; fi\n"
# What each role runs, and then answers.
TURNS = {"plan": ("cat \"$(ls -d {}/material/task.md)\"", {"content": "Let greet.sh accept a name.", "missing_information": None, "assumptions": []}), "check_plan": ("cat greet.sh", {"objections": []}),
         "implement": (f"cat > greet.sh <<'END'\n{SCRIPT}END\necho 'test \"$(sh greet.sh Ada)\" = \"Hello, Ada\"' > tests/name.sh", {"summary": "It accepts a name.", "files": ["greet.sh", "tests/name.sh"]}),
         "review": ("echo 'sh greet.sh \"A B\"' > reproduce.sh; sh reproduce.sh", {"findings": [{"finding": finding, "relation": None}], "assessments": [{"path": "tests/name.sh", "assessment": "Sound"}], "rechecks": []}),
         "challenge": ("git apply {}/material/reproduction-*.patch && sh reproduce.sh", {"answers": [{"finding": 1, "answer": {"conclusion": "Uncertain", "evidence": []}}]}),
         "arbitrate": ("git apply {}/material/reproduction-*.patch && sh reproduce.sh", {"rulings": [{"finding": 1, "ruling": {"answer": {"conclusion": "Refuted", "evidence": [line(2)]}, "choice": "Proceed", "judgment": judgment}}]})}
class Agents(FakeModel):
    """Plays every role: it finds out which one from what it is told."""
    def turn(m, raw): found = re.search(r"- Stage: `([a-z_]+)`", raw); return found and found[1]
    def steps_for(m, cli, raw):
        stage = m.turn(raw); command, answer = TURNS[stage]; place = re.search(r"`(/[^`]*?)/material/task\.md`", raw)[1]; answer = {**answer, "flags": [], "notes": {"feedback": [], "judgments": [], "research": []}}; command = command.replace("{}", place)
        return [{"tool": "Bash", "input": {"command": command, "description": "x"}}, {"tool": "StructuredOutput", "input": answer}] if cli == "claude" else [{"tool": "exec_command", "input": {"cmd": command, "yield_time_ms": 20000}}, {"say": json.dumps(answer)}]
def run(name, research):
    p = project(name, research)
    with Agents() as m:
        real = {c: shutil.which(c) for c in ("claude", "codex")}; more = m.environment(H); keep = lambda names: "".join(f"export {n}='{more[n]}'\n" for n in names); bin = f"{root}/bin-{name}"
        write(bin + "/claude", "#!/bin/sh\n[ \"$*\" != 'auth status' ] || { echo '{\"loggedIn\": true, \"authMethod\": \"claude.ai\", \"apiProvider\": \"firstParty\"}'; exit; }\n" + keep(["ANTHROPIC_BASE_URL", "ANTHROPIC_API_KEY", "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "DISABLE_AUTOUPDATER"]) + f"exec '{real['claude']}' \"$@\"\n", 0o755)
        fake = " ".join("'" + a + "'" for a in m.codex()); write(bin + "/codex", "#!/bin/sh\n[ \"$*\" != 'login status' ] || { echo 'Logged in using ChatGPT'; exit; }\n" + keep(["FAKE_KEY"]) + f"[ \"$1\" = exec ] || exec '{real['codex']}' \"$@\"\nshift\nexec '{real['codex']}' exec {fake} \"$@\"\n", 0o755)
        env = {"PATH": bin + ":" + os.environ["PATH"], "HOME": H, "TERM": "dumb", "SHELL": os.environ.get("SHELL", "/bin/sh"), "TMPDIR": os.environ.get("TMPDIR", "/tmp"), "GIT_CONFIG_NOSYSTEM": "1", "CLAUDE_CONFIG_DIR": H + "/.claude", "CODEX_HOME": H + "/.codex", "PROCESSFILE_HOME": f"{root}/state-{name}"}
        out = subprocess.run([PROGRAM, "run", "--input", ROOT + "/examples/greeting/approval.md"], cwd=p, env=env, capture_output=True, text=True, timeout=240); print(f"== {name}: exit {out.returncode}\n{out.stdout}{out.stderr}")
        for stage in dict.fromkeys(m.turn(r["raw"]) for r in m.requests if m.turn(r["raw"])):
            mine = [r for r in m.requests if m.turn(r["raw"]) == stage]; tools = {t for r in mine for t in r["tools"]} | {t for r in mine for t in ("WebFetch", "WebSearch") if t in r["raw"]} | {t["name"] for r in mine if r["cli"] == "codex" for i in json.loads(r["raw"])["input"] if i["type"] == "additional_tools" for n in i["tools"] for t in n.get("tools", [])}; marks = {x[5:] for r in mine for x in re.findall(r"(?i)mark-[a-z]+-[a-z]+", r["raw"])}
            print(f"{stage}, {mine[0]['cli']}: {len(mine)} requests; loaded {sorted(marks) or 'nothing'}; tools {sorted(t for t in tools if t)}; last tool result: {json.dumps(mine[-1]['last'])[:160]}")
        print("hooks and servers that ran:", sorted(set(open(RAN).read().split())) or "none"); json.dump(m.requests, open(f"{root}/requests-{name}.json", "w")); return out.returncode
codes = [run("greeting", False), run("research", True) if "--research" in sys.argv else 0]
print(*(subprocess.run([c, "--version"], capture_output=True, text=True).stdout.strip() for c in ("claude", "codex")), os.uname().sysname)
