#!/bin/sh
# A temporary allowance for real agents, until experience shows whether Processfile needs one of its own:
#
#   allowance.sh setup <new directory> <launches>   wrappers for `claude` and `codex` in <directory>/bin
#   allowance.sh run <directory> <command> ...      runs a command, such as `processfile`, that finds them first
#   allowance.sh status <directory>                 what was launched
#
# Each launch takes one of the numbered places in <directory>/used before the CLI begins, and nothing gives it back: not a
# failure, an interruption or a restart. `mkdir` lets only one process have a place. Without a free one, or in doubt, nothing
# starts. Only the questions for version and login are free, and even they are refused once no place is left, so that a run
# pauses before the next turn, with the reason. Processfile runs the wrappers within its boundary, which protects
# <directory>/bin, but needs `writable: [<directory>/used]` in its settings.yaml. Without that, nothing starts either.
#
# It counts launches, not requests to a model. What agents a CLI starts by itself within a turn is not seen. A CLI that is
# called by its full path, or without `allowance.sh run`, is not counted, and an agent could delete what is in `used`.
# So compare the number with the attempts of the run afterwards.
set -eu
fail() {
    echo "allowance: $*" >&2
    exit 3
}
command=${1:-} place=${2:-}
[ -n "$command" ] && [ -n "$place" ] || fail "see the beginning of $0"
shift 2
case $command in
setup)
    limit=${1:-}
    case $limit in '' | *[!0-9]*) fail "how many launches?" ;; esac
    mkdir "$place" || fail "$place has to be new, because what was used is never forgotten"
    place=$(cd "$place" && pwd -P)
    case $place in *\'*) fail "no quotation marks in the path" ;; esac
    mkdir "$place/bin" "$place/used"
    echo "$limit" >"$place/bin/limit"
    for name in claude codex; do
        real=$(command -v "$name") || fail "\`$name\` is not on the PATH"
        case $real in /*) ;; *) fail "\`$name\` is no program: $real" ;; esac
        cat >"$place/bin/$name" <<END
#!/bin/sh
# Made by allowance.sh
name='$name' place='$place' real='$real'
END
        cat >>"$place/bin/$name" <<'END'
refuse() {
    echo "allowance: $*, so $name does not start" >&2
    exit 3
}
limit=$(cat "$place/bin/limit") || limit=
case $limit in '' | *[!0-9]*) refuse "the limit is not known" ;; esac
case "$*" in
--version | "auth status" | "login status")
    [ "$(ls "$place/used" | wc -l)" -lt "$limit" ] || refuse "all $limit launches are used up"
    exec "$real" "$@" ;;
esac
number=1
while [ "$number" -le "$limit" ]; do
    if mkdir "$place/used/$number" 2>/dev/null; then
        echo "$(date -u +%Y-%m-%dT%H:%M:%SZ) $name, run ${PROCESSFILE_RUN:-none}, attempt ${PROCESSFILE_ATTEMPT:-none}" \
            >"$place/used/$number/launch" || refuse "the launch cannot be recorded"
        exec "$real" "$@"
    fi
    number=$((number + 1))
done
[ "$(ls "$place/used" | wc -l)" -lt "$limit" ] || refuse "all $limit launches are used up"
refuse "$place/used cannot be written"
END
        chmod 755 "$place/bin/$name"
    done
    echo "writable: ['$place/used']" ;;
run)
    place=$(cd "$place" && pwd -P)
    PATH=$place/bin:$PATH
    export PATH
    # If they were not found, the real ones would be.
    for name in claude codex; do
        [ "$(command -v "$name")" = "$place/bin/$name" ] || fail "\`$name\` would not be counted"
    done
    exec "$@" ;;
status)
    echo "$(ls "$place/used" | wc -l | tr -d ' ') of $(cat "$place/bin/limit") launches"
    for number in $(ls "$place/used" | sort -n); do
        echo "$number: $(cat "$place/used/$number/launch" 2>/dev/null || echo "not known")"
    done ;;
*) fail "see the beginning of $0" ;;
esac
