#!/bin/sh
# Plays `claude` or `codex` as tests/agents.rs has prepared it, and notes how it was called.
name=$(basename "$0")
here=$(cd "$(dirname "$0")/.." && pwd)
# With accounts, the login is the one in the directory that the engine names, and nothing else.
if [ -e "$here/accounts" ] && [ "$name $*" = "claude auth status" ]; then
    basename "$CLAUDE_CONFIG_DIR" >>"$here/examined"
    # The first question is that of `run` itself, and the second one that of its first turn, whose account is selected then.
    if [ "$(wc -l <"$here/examined")" -eq 2 ]; then
        while [ -e "$here/second-examination-waits" ]; do sleep 0.05; done
    fi
    if [ ! -f "$CLAUDE_CONFIG_DIR/.credentials.json" ]; then
        echo '{"loggedIn": false}'
        exit 1
    fi
    cat "$CLAUDE_CONFIG_DIR/.credentials.json"
    ! grep -Eq '"loggedIn": *false' "$CLAUDE_CONFIG_DIR/.credentials.json"
    exit
fi
case "$name $*" in
*" --version")
    cat "$here/$name.version"
    [ ! -e "$here/$name.version-fails" ] || exit 1
    exit ;;
"claude auth status" | "codex login status")
    cat "$here/$name.login"
    [ ! -e "$here/$name.login-fails" ] || exit 1
    # A real one says no by its exit code as well.
    ! grep -Eq '"loggedIn": *false|^Not logged in' "$here/$name.login"
    exit ;;
esac
input=$(cat)
stage=$(printf '%s\n' "$input" | sed -n 's/^- Stage: `\([a-z_]*\)`.*/\1/p')
number=1
until mkdir "$here/calls/$stage-$number" 2>/dev/null; do
    number=$((number + 1))
    [ "$number" -lt 50 ] || exit 9
done
call=$here/calls/$stage-$number turn=$here/turns/$stage-$number
echo "$name" >"$call/name"
basename "${CLAUDE_CONFIG_DIR:-none}" >"$call/account"
printf '%s\n' "$input" >"$call/prompt"
printf '%s\n' "$@" >"$call/arguments"
env | cut -d= -f1 | sort >"$call/environment"
export here call
if [ -e "$turn.sh" ]; then
    sh -e "$turn.sh" || exit
fi
cat "$turn.out"
exit "$(cat "$turn.code" 2>/dev/null || echo 0)"
