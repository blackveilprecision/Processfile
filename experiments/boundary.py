#!/usr/bin/env python3
"""Prototype of the boundary of Trusted Local (docs/isolation-research.md, section 7). No product code.

boundary.py --home H --state S --run R [--checkout C]... [--runtime claude|codex] [--writable W]... [--hidden D]... -- command...

Everything can be read but the hidden places. Written can only be the run's own directory, temporary directories, the
known directories of common tools, those that --writable adds and, for an agent, the directory of its own CLI.
"""
import argparse, hashlib, json, os, re, sys

# Caches and packages of common tools, below the home directory. Everything else there is added on the machine.
TOOLS = """.cache Library/Caches Library/Developer Library/pnpm .cargo .rustup .npm .bun .deno .yarn .pnpm-store
.local/share/pnpm .local/share/uv .local/share/virtualenv go/pkg .gradle .m2 .nuget .dotnet .conan2 .ccache .swiftpm .gem
.bundle .cocoapods .pub-cache .mix .hex .cabal .stack .ivy2 .sbt .matplotlib""".split()
# Settings within them. What is on the PATH is added, so that no program is replaced.
SETTINGS = """.cargo/config.toml .cargo/config .cargo/credentials.toml .gradle/init.gradle .gradle/init.d
.gradle/gradle.properties .m2/settings.xml .bundle/config .gem/credentials""".split()
HIDDEN = ".gnupg .aws .azure .kube .config/gcloud .netrc".split()
# Personal aliases and functions, which can replace `rm` by one that asks. An agent's shell reads these files, a check's does not.
SHELL = ".bashrc .bash_profile .bash_login .bash_aliases .profile .zshrc .zshenv .zprofile .zlogin .aliases".split()
CLI = {"claude": ("CLAUDE_CONFIG_DIR", ".claude", "settings.json settings.local.json CLAUDE.md skills commands agents rules plugins hooks"),
       "codex": ("CODEX_HOME", ".codex", "config.toml hooks.json AGENTS.md AGENTS.override.md rules skills prompts plugins")}
# Files with the login of a CLI, hidden from checks and from other CLIs.
CREDENTIALS = {"claude": ".credentials.json", "codex": "auth.json"}
# The login that only the CLI itself gets. Keys that are paid for by use are not among them.
LOGIN = {"claude": {"CLAUDE_CODE_OAUTH_TOKEN"}, "codex": set(), None: set()}
SECRET = {"KEY", "KEYS", "APIKEY", "TOKEN", "TOKENS", "PAT", "SECRET", "SECRETS", "PASSWORD", "PASSWD", "PASSPHRASE", "CREDENTIAL", "CREDENTIALS"}

real = os.path.realpath
def inside(x, d): return x == d or x.startswith(d.rstrip("/") + "/")

def names(mark):
    """Service names that the rules of a run forbid, and as many that they do not. Rules of others, whatever pattern they
    follow, agree with all 32 by chance only once in four billion."""
    n = ["processfile." + hashlib.sha256(f"{mark}/{i}".encode()).hexdigest()[:32] for i in range(32)]; return n[:16], n[16:]

def environment(env, runtime=None, keep=()):
    """The environment without what looks like a secret, and the names of what was left out."""
    def secret(n, v): return SECRET & set(n.upper().split("_")) or re.search(r"://[^/@\s:]+:[^/@\s]+@", v)
    out = sorted(n for n, v in env.items() if secret(n, v) and n not in keep and n not in LOGIN[runtime])
    return {n: v for n, v in env.items() if n not in out}, out

class Boundary:
    def __init__(b, home, state, run, checkouts=(), runtime=None, writable=(), hidden=(), env=os.environ, keychain=False):
        b.H = H = real(home); b.S = real(state); b.run = [real(r) for r in run]; j = lambda n: os.path.join(H, n)
        checkouts = [real(c) for c in checkouts]
        for bad in checkouts + [b.S]:
            if inside(H, bad): raise SystemExit(f"boundary: {bad} contains the home directory")
        b.tmp = ["/private/tmp", "/private/var/tmp", "/private/var/folders"] if sys.platform == "darwin" else ["/tmp", "/var/tmp"]
        b.tools = {j(t) for t in TOOLS}; b.files = []; fixed = [j(s) for s in SETTINGS]
        if runtime:
            variable, default, settings = CLI[runtime]; own = env.get(variable) or j(default)
            b.tools.add(own); fixed += [os.path.join(own, s) for s in settings.split()]
            if runtime == "claude": b.files = [j(".claude.json")]
            # Only for experiments, and only if asked for: the design gives no agent write access to the login keychain. On macOS a
            # program that renews its login there writes this file itself.
            if runtime == "claude" and keychain and sys.platform == "darwin": b.files.append(real(j("Library/Keychains/login.keychain-db")))
        b.tools = sorted({real(t) for t in b.tools} | {real(w) for w in writable})
        fixed += [p for p in env.get("PATH", "").split(":") if p.startswith("/")]
        # A link and what it leads to are both protected.
        b.fixed = sorted({p for f in fixed for p in (os.path.join(real(os.path.dirname(f)), os.path.basename(f)), real(f)) if any(inside(p, t) and p != t for t in b.tools)}) + checkouts + [b.S]
        b.hidden = [real(j(h)) for h in HIDDEN] + [real(h) for h in hidden]; b.ssh = real(j(".ssh")); b.hidden += [real(j(f)) for f in SHELL] if runtime else []
        b.hidden += [real(os.path.join(env.get(CLI[c][0]) or j(CLI[c][1]), f)) for c, f in CREDENTIALS.items() if c != runtime]
        # Nothing within a protected or hidden place becomes writable again, such as `~/go/pkg` if `~/go` is a checkout.
        b.tools = [t for t in b.tools if not any(inside(t, x) for x in checkouts + [b.S] + b.hidden)]
        # What lies between a writable directory and something protected in it must not be moved away.
        between = set()
        for x in b.fixed + b.run:
            for r in b.tools:
                d = os.path.dirname(x)
                while x != r and inside(d, r): between.add(d); d = os.path.dirname(d)
        b.between = sorted(d for d in between if not any(inside(d, x) for x in b.fixed + b.hidden))

    def macos(b, mark="none", report=None):
        q = lambda s: '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'
        sub = lambda l: " ".join(f"(subpath {q(x)})" for x in l); lit = lambda l: " ".join(f"(literal {q(x)})" for x in l)
        rx = re.sub(r"([.^$*+?()\[\]{}|\\])", r"\\\1", b.H); note = f" (with message {q(report)})" if report else ""
        s = f'(version 1)(allow default)(deny mach-lookup {" ".join(f"(global-name {q(n)})" for n in names(mark)[0])})(allow process-exec (with no-sandbox) (literal "/bin/ps"))'
        s += f"(deny file-write*{note})(allow file-write* {sub(b.tmp + ['/dev'] + b.tools)}" + "".join(f" (literal {q(f)}) (prefix {q(f + '.')})" for f in b.files) + ")"
        s += f"(deny file-write*{note} {sub(b.fixed)})(deny file-write-unlink {lit(b.between + b.tools)})"
        s += f"(deny file-read* {sub(b.hidden + [b.ssh, b.S])})(allow file-read-metadata {sub([b.ssh, b.S])})"
        s += f"(allow file-read* {lit([b.ssh])} (regex #\"^{rx}/\\.ssh/(known_hosts[^/]*|config|config\\.d(/.*)?|[^/]*\\.pub)$\"))"
        return ["sandbox-exec", "-p", s + f"(allow file-read* file-write* {sub(b.run)})"]

    def linux(b, overlay=None):
        """With `overlay`, two empty directories, everything in the home directory can be written, but lands in the first."""
        A = ["--ro-bind", "/", "/", "--dev-bind", "/dev", "/dev", "--proc", "/proc", "--unshare-pid", "--die-with-parent"]
        for t in b.tmp: A += ["--bind", t, t]
        if overlay: A += ["--overlay-src", b.H, "--overlay", *overlay, b.H]
        rank = {"--bind": 0, "--ro-bind": 1, "hide": 2, "null": 3, "run": 4}; last = {}
        public = lambda n: n.startswith("known_hosts") or n in ("config", "config.d", "authorized_keys") or n.endswith(".pub")
        mounts = [(x, "--bind") for x in b.tools + b.between + b.files if os.path.exists(x)] + [(x, "--ro-bind") for x in b.fixed if os.path.exists(x) and not os.path.islink(x)]
        if os.path.isdir(b.ssh): mounts += [(e.path, "null") for e in os.scandir(b.ssh) if e.is_file() and not public(e.name)]
        mounts += [(x, "hide" if os.path.isdir(x) else "null") for x in b.hidden + [b.S] if os.path.exists(x)] + [(r, "run") for r in b.run]
        for x, k in mounts:
            if x not in last or rank[k] > rank[last[x]]: last[x] = k
        for x, k in sorted(last.items(), key=lambda m: (m[0].count("/"), m[0])):
            A += ["--tmpfs", x] if k == "hide" else ["--ro-bind", "/dev/null", x] if k == "null" else ["--bind" if k == "run" else k, x, x]
        for x, k in last.items():
            if k == "hide": A += ["--remount-ro", x]
        return ["bwrap"] + A + ["--"]

    def prefix(b, mark="none"): return b.macos(mark) if sys.platform == "darwin" else b.linux()

if __name__ == "__main__":
    p = argparse.ArgumentParser()
    for n in ("--home", "--state"): p.add_argument(n, required=True)
    for n in ("--run", "--checkout", "--writable", "--hidden", "--keep"): p.add_argument(n, action="append", default=[])
    p.add_argument("--runtime"); p.add_argument("--show", action="store_true"); p.add_argument("--keychain", action="store_true", help="let claude write the login keychain, for experiments"); p.add_argument("command", nargs="*"); a = p.parse_args()
    prefix = Boundary(a.home, a.state, a.run, a.checkout, a.runtime, a.writable, a.hidden, keychain=a.keychain).prefix(os.environ.get("MARK", "none"))
    if a.show: print(json.dumps(prefix)); sys.exit()
    env, _ = environment(dict(os.environ), a.runtime, a.keep); os.execvpe(prefix[0], prefix + a.command, env)
