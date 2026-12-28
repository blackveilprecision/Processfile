#!/bin/sh
# S19 baseline: a required check exits 1 because a configuration prerequisite outside the candidate is read-only. It
# reports what the engine launches, before and after the prerequisite is repaired. Disposable and synthetic, with the mock
# runtime only. It asserts that the fixture works, never how many launches there are. Needs Rust, Git and the boundary.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
[ "$(id -u)" -ne 0 ] || { echo "s19: root can write what is read-only" >&2; exit 1; }
cargo build --offline --quiet --locked --manifest-path "$here/Cargo.toml"
program=$(cargo metadata --offline --format-version 1 --no-deps --locked --manifest-path "$here/Cargo.toml" |
    sed 's/.*"target_directory":"\([^"]*\)".*/\1/')/debug/processfile
# In a temporary directory, which the boundary leaves writable: otherwise no repair would reach the check.
place=$(mktemp -d /tmp/processfile-s19.XXXXXXXX)
trap 'rm -rf "$place"' EXIT
export PROCESSFILE_HOME="$place/state" GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
unset PROCESSFILE_RUN PROCESSFILE_ATTEMPT
prerequisite=$place/prerequisite
: >"$prerequisite"
chmod 400 "$prerequisite"

mkdir -p "$place/repository/.processfile"
cd "$place/repository"
git init --quiet --initial-branch=main
git config user.name Fixture
git config user.email fixture@localhost
echo "Act as scripted." >.processfile/prompt.md
echo old >file
{
    echo 'version: 1'
    echo 'target: main'
    echo 'runtimes: { mock: { type: mock, script: .processfile/mock.yaml } }'
    echo 'roles:'
    for role in planner plan_checker implementer reviewer challenger arbiter; do
        echo "  $role: { runtime: mock, prompt: .processfile/prompt.md, timeout: 1m }"
    done
    echo 'checks:'
    echo '  setup:'
    echo "    command: test -w '$prerequisite' || { echo 'configuration is read-only' >&2; exit 1; }"
    echo '    run_on: [post_implementation]'
    echo '    required: true'
    echo '    timeout: 1m'
} >Processfile.yaml
# More turns than the default limits allow. Only the first implementer changes anything.
turns() {
    i=0
    while [ "$i" -lt 30 ]; do
        echo "  - - return: $1"
        i=$((i + 1))
    done
}
{
    echo 'plan:'
    turns '{ result: { Plan: { content: Change file., assumptions: [] } } }'
    echo 'check_plan:'
    turns '{ result: { CheckPlan: [] } }'
    echo 'implement:'
    printf "%s\n" '  - - write: { path: file, content: "new\n" }'
    echo '    - return: { summary: Changed file. }'
    turns '{ summary: Nothing to change. }'
    echo 'review:'
    echo '  - - return: { result: { Review: { findings: [], assessments: {}, rechecks: {} } } }'
} >.processfile/mock.yaml
git add --all
git commit --quiet -m Initial
echo "Change file." >"$place/task.md"

# Runs a command of the program, then reports the run and everything launched for it so far.
step() {
    printf '\n=== %s ===\n' "$title"
    code=0
    "$program" "$@" >"$place/output" 2>&1 || code=$?
    case "$code" in
        0|10|11|12) ;;
        *) cat "$place/output" >&2; exit "$code" ;;
    esac
    run=${run:-$(sed -n 's/^Run \([0-9a-f]*\): .*/\1/p' "$place/output" | head -n 1)}
    [ -n "$run" ] || { cat "$place/output" >&2; exit 1; }
    "$program" status "$run" >"$place/status"
    "$program" inspect "$run" >"$place/inspect"
    echo "exit code $code"
    sed -n '1,/Candidate:/p' "$place/status"
    sed -n '/^ *setup:/p' "$place/inspect"
    echo "launches so far, by stage:"
    sed -n 's/^ *[0-9]* [0-9T:.-]*Z started [0-9]* \([a-z_]*\)$/\1/p' "$place/inspect" | sort | uniq -c
    echo "distinct candidates: $(sed -n 's/^ *candidate \([0-9a-f]*\)$/\1/p' "$place/inspect" | sort -u | wc -l)"
}
# The command that the program offers for this decision, if it does.
offered() {
    sed -n "s/^ *processfile decide [0-9a-f]* $1 --for \([0-9a-f]*\).*/\1/p" "$place/status"
}

run=
title="prerequisite read-only" step run --input "$place/task.md"
grep -q 'configuration is read-only' "$PROCESSFILE_HOME/runs/$run"/attempts/*/setup/stderr ||
    { echo "s19: the check did not fail for the reason of the fixture" >&2; exit 1; }
chmod 600 "$prerequisite"
title="repaired, then resume" step resume "$run"
id=$(offered retry)
[ -z "$id" ] || title="repaired, then retry" step decide "$run" retry --for "$id"
id=$(offered repeat)
[ -z "$id" ] || title="repaired, then repeat test" step decide "$run" repeat --for "$id" --stage test --message "Prerequisite repaired."
