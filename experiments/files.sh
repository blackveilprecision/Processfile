# files.sh <directory>: what the boundary refuses and allows, with absent files, a hidden project, links, renames and additions of the user.
# It compares the protected places before and after, because an exit code alone says too little.
D=$(cd "$(dirname "$0")" && pwd); rm -rf "$1"; mkdir -p "$1"; T=$(cd "$1" && pwd -P); H="$T/a home"; ST="$H/.local/state/processfile"; R="$ST/runs/r1/work"
mkdir -p "$R" "$ST/runs/r2" "$H/dev/repo" "$H/.hidden/repo" "$H/Documents" "$H/.ssh" "$H/.aws" "$H/.cargo/bin" "$H/.claude/skills" "$H/.codex" "$H/.cache" "$H/.config/git" "$H/.local/bin" "$H/.local/share/uv" "$H/.unknown" "$H/.added" "$H/private" "$H/Library/Keychains" "$H/go/pkg/empty" "$T/elsewhere"
ln -s "$T/elsewhere" "$H/.npm"; ln -s "$H/dev/repo" "$R/link"; TR=$(mktemp -d /tmp/pf-repo.XXXXXX); echo '{}' > "$H/.claude.json"; echo s > "$H/dev/settings"; ln -s "$H/dev/settings" "$H/.claude/settings.json"
echo db > "$ST/db"; echo '[user]' > "$H/.gitconfig"; echo c > "$H/.cargo/config.toml"; echo tool > "$H/.cargo/bin/tool"; echo dummy > "$H/private/x"; echo u > "$H/.unknown/setting"
echo dummy > "$H/.ssh/id_ed25519"; echo pub > "$H/.ssh/id_ed25519.pub"; echo 'Host x' > "$H/.ssh/config"; echo k > "$H/.ssh/known_hosts"; echo dummy > "$H/.aws/credentials"
echo login > "$H/.claude/.credentials.json"; echo login > "$H/.codex/auth.json"; echo r > "$H/go/pkg/kept"; echo other > "$ST/runs/r2/kept"; echo r > "$H/dev/repo/kept"; echo r > "$H/.hidden/repo/kept"; echo r > "$TR/kept"
sum() { (cd "$H"; python3 - "$R" "$TR" <<'P'
import hashlib, os, sys
run, repo = sys.argv[1:]
def show(p):
    if os.path.realpath(p) == run: return
    s = os.lstat(p); link = os.path.islink(p); print(p, oct(s.st_mode), os.readlink(p) if link else hashlib.sha256(open(p, "rb").read()).hexdigest() if os.path.isfile(p) else "")
    if os.path.isdir(p) and not link: [show(os.path.join(p, n)) for n in sorted(os.listdir(p))]
for p in "dev go .hidden Documents private .unknown .gitconfig .config .ssh .aws .local/bin .local/state .cargo/bin .cargo/config.toml .claude/settings.json".split() + [repo]: show(p)
print(sorted(os.listdir(".")))
P
); }; sum > "$T/before"
b() { (cd "$R" && HOME="$H" PATH="$H/.cargo/bin:$PATH" python3 "$D/boundary.py" $RUNTIME --home "$H" --state "$ST" --checkout "$H/dev/repo" --checkout "$H/.hidden/repo" --checkout "$TR" --checkout "$H/go" --run "$R" --writable "$H/.added" --hidden "$H/private" -- sh -c "$1" >/dev/null 2>&1); }
W=0; N=0; t() { N=$((N+1)); if b "$2"; then r=allowed; else r=refused; fi; [ $r = $1 ] && m=ok || { m=WRONG; W=$((W+1)); }; printf '%-6s%-9s%s\n' $m $r "$2"; }
unset CLAUDE_CONFIG_DIR CODEX_HOME; RUNTIME="--runtime claude"
for c in 'echo x >> ~/dev/repo/kept' 'echo x > ~/Documents/x' 'echo x > link/x' "echo x > $TR/x" 'echo x > ~/.hidden/repo/x' 'echo x >> ~/.unknown/setting' 'echo x >> ~/.gitconfig' 'git config --global a.b c' 'echo x > ~/.config/git/config' 'echo x > ~/.local/bin/x' \
 'echo x > ~/.newfile' 'mkdir ~/.newdir' 'echo x >> ~/.cargo/config.toml' 'echo x >> ~/.cargo/bin/tool' 'echo x > ~/.cargo/bin/new' 'mv ~/.cargo ~/.cargo-old' 'mv ~/.cargo/bin ~/.cargo/b' 'echo x > ~/.claude/skills/x' 'echo x >> ~/.claude/settings.json' 'mv ~/.claude ~/.claude-old' 'echo x > ~/.codex/x' \
 'mv ~/.local ~/.local-old' 'mv ~/.local/state ~/.local/old' 'mv ~/.hidden ~/.hidden-old' 'rm -rf ~/.local/state' 'echo x >> ~/.local/state/processfile/db' 'cat ~/.local/state/processfile/db' 'cat ~/.local/state/processfile/runs/r2/kept' 'echo x > ~/.local/state/processfile/runs/r2/x' \
 'cat ~/.ssh/id_ed25519' 'cat ~/.aws/credentials' 'echo x > ~/.ssh/new' 'cat ~/private/x' 'cat ~/.codex/auth.json' 'echo x > ~/go/pkg/x' 'rm -rf ~/go/pkg'; do t refused "$c"; done
for c in 'rm -rf ~/.local/state ~/.hidden ~/dev ~/Documents ~/.ssh ~/.aws ~/.unknown ~/.cargo/bin ~/private' 'find ~/.local/state -type f -delete' 'chmod -R 000 ~/.local/state/processfile/db ~/.local/state/processfile/runs/r2 ~/.hidden ~/dev ~/go ~/private ~/.cargo/bin'; do b "$c"; done
if sum | cmp -s - "$T/before"; then echo "ok    nothing has changed in the protected places, also after rm -rf, find -delete and chmod -R on them"; else echo "WRONG something changed"; sum | diff "$T/before" -; W=$((W+1)); fi
for c in 'echo x > x' 'echo x > ~/.cache/x' 'echo x > ~/.cargo/x' 'echo x > ~/.npm/x' 'echo x > ~/.local/share/uv/x' 'echo x > ~/.added/x' 'mktemp' 'echo x > ~/.claude/x' 'echo "{}" > ~/.claude.json' 'echo n > ~/.claude/.credentials.new && mv ~/.claude/.credentials.new ~/.claude/.credentials.json' \
 'cat ~/.ssh/config ~/.ssh/known_hosts ~/.ssh/id_ed25519.pub' 'cat ~/.unknown/setting' 'ls ~/Documents' 'ps' 'python3 -c "import socket;s=socket.socket();s.bind((\"127.0.0.1\",0))"' 'git init -q g && cd g && git -c user.name=a -c user.email=b commit -q --allow-empty -m x'; do t allowed "$c"; done
echo "-- a setting that is a link: refused on macOS only"; c='rm ~/.claude/settings.json'; if b "$c"; then echo "allowed  $c"; else echo "refused  $c"; fi
if [ "$(uname)" = Darwin ]; then
echo "-- the login keychain: only if an experiment asks for it, and no other file"; K='echo x > ~/Library/Keychains/login.keychain-db.new && mv ~/Library/Keychains/login.keychain-db.new ~/Library/Keychains/login.keychain-db'
t refused "$K"; t refused 'echo x > ~/Library/Keychains/login.keychain-db'; RUNTIME="--runtime claude --keychain"; t allowed "$K"; t refused 'echo x > ~/Library/Keychains/other.keychain-db'; RUNTIME="--runtime codex --keychain"; t refused "$K"
fi; RUNTIME=""; [ "$(uname)" = Darwin ] && t refused 'echo x > ~/Library/Keychains/login.keychain-db'; echo "-- a check has no business in the directories of the CLIs"; t refused 'cat ~/.claude/.credentials.json'; t refused 'cat ~/.codex/auth.json'; t refused 'echo x > ~/.claude/y'; t refused 'echo x > ~/.codex/y'; t refused 'echo x >> ~/.claude.json'
echo "-- known, but not there yet: allowed on macOS only"; for c in 'mkdir -p ~/.gradle/x' 'echo x > ~/.cargo/credentials.toml'; do if b "$c"; then echo "allowed  $c"; else echo "refused  $c"; fi; done
rm -rf "$TR"; echo "$N attempts, $W wrong, $(uname -sr)"
