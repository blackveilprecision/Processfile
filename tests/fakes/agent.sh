#!/bin/sh
# Plays `claude` or `codex` as tests/agents.rs has prepared it, and notes how it was called.
name=$(basename "$0")
here=$(cd "$(dirname "$0")/.." && pwd)
case "$*" in
--version)
    cat "$here/$name.version"
    exit ;;
"auth status" | "login status")
    cat "$here/$name.login"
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
printf '%s\n' "$input" >"$call/prompt"
printf '%s\n' "$@" >"$call/arguments"
env | cut -d= -f1 | sort >"$call/environment"
export here call
if [ -e "$turn.sh" ]; then
    sh -e "$turn.sh" || exit
fi
cat "$turn.out"
exit "$(cat "$turn.code" 2>/dev/null || echo 0)"
