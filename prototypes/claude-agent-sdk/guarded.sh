#!/bin/sh
# Runs a command with `claude` and `codex` as refusal stubs, so that nothing it starts can reach a real one by name.
set -eu
root=$(cd "$(dirname "$0")/../.." && pwd)
stubs=$(mktemp -d)
trap 'rm -rf "$stubs"' EXIT
for name in claude codex; do
    cp "$root/tests/fakes/none.sh" "$stubs/$name"
    chmod 755 "$stubs/$name"
done
PATH=$stubs:$PATH
export PATH
for name in claude codex; do
    [ "$(command -v "$name")" = "$stubs/$name" ] || { echo "$name is not the stub" >&2; exit 1; }
done
# Keep user configuration out of npm and the SDK. The Linux engine allows
# writing /tmp even when the disposable HOME is inside it.
case "$*" in
    "npm ci"*|*"npm test"*|*"npm run compare"*)
        mkdir "$stubs/home"
        offline=true
        case "$*" in "npm ci"*) offline=false ;; esac
        env -i PATH="$PATH" HOME="$stubs/home" TMPDIR=/tmp \
            PROCESSFILE_BIN="${PROCESSFILE_BIN:-}" npm_config_offline="$offline" \
            npm_config_update_notifier=false npm_config_audit=false "$@"
        ;;
    *) "$@" ;;
esac
