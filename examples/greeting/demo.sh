#!/bin/sh
# Six complete runs in temporary repositories:
#
#   automatic    everything succeeds, and the change is merged automatically
#   replanned    the plan is rejected twice, once before and once after it was implemented, and a person approves the merge
#   dispute      a question nobody can settle is decided provisionally, and only the merge waits for a person
#   interrupted  the program is killed while the implementer works, and again in the middle of the merge
#   moved        somebody changes the target while a person decides
#   disabled     the candidate tries to disable a required check
#
# Prints every command, and fails if something is not as expected. If a file is named, the events of all runs are written to
# it without identifiers and times, so that two executions can be compared.
set -e
here=$(cd "$(dirname "$0")" && pwd)
cargo build --quiet --locked --manifest-path "$here/../../Cargo.toml"
program=$(cargo metadata --format-version 1 --no-deps --locked --manifest-path "$here/../../Cargo.toml" |
    sed 's/.*"target_directory":"\([^"]*\)".*/\1/')/debug/processfile
place=$(mktemp -d)
trap 'rm -rf "$place"' EXIT
events=/dev/null
if [ -n "$1" ]; then
    : >"$1"
    events=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
fi
export PROCESSFILE_HOME="$place/state" GIT_CONFIG_GLOBAL=/dev/null
unset PROCESSFILE_RUN PROCESSFILE_ATTEMPT

show() {
    printf '\n$ %s\n' "$*"
}
processfile() {
    show processfile "$@"
    "$program" "$@"
}
expect() {
    if [ "$2" != "$3" ]; then
        echo "$1: expected '$3', but got '$2'" >&2
        exit 1
    fi
    echo "OK: $1: $2"
}
# The first argument names the run, and the others the script of the agents and the task, if they have other names.
repository() {
    name=$1 task=$here/${3:-$1}.md
    printf '\n=== %s ===\n' "$name"
    cp -R "$here/project" "$place/$name"
    cp "$here/${2:-$1}.yaml" "$place/$name/.processfile/mock.yaml"
    cd "$place/$name"
    git init --quiet --initial-branch=main
    git config user.name Owner
    git config user.email owner@localhost
    git add --all
    git commit --quiet -m Initial
    before=$(git rev-parse HEAD)
    echo "my notes" >notes.txt
}
# Works on the run with this command, and expects this exit code.
until_code() {
    expected=$1 code=0
    shift
    processfile "$@" >"$place/output" 2>&1 || code=$?
    cat "$place/output"
    found=$(sed -n 's/^Run \([0-9a-f]*\): .*/\1/p' "$place/output")
    # A program that was killed does not say it again.
    run=${found:-$run}
    expect "exit code" "$code" "$expected"
}
# A command that the program has suggested for this decision.
suggested() {
    sed -n "s/^ *processfile \(decide [0-9a-f]* $1 --for [0-9a-f]*\).*/\1/p" "$place/output"
}
approve() {
    # shellcheck disable=SC2046 # These are the words of the command.
    until_code "${1:-0}" $(suggested approve)
}
# Shows that nobody works on the run any more. What the program had started may take a moment to end.
until_abandoned() {
    rounds=0
    until "$program" status "$run" >"$place/output" && grep -q "processfile resume $run" "$place/output"; do
        rounds=$((rounds + 1))
        [ "$rounds" -lt 300 ] || expect "somebody still works on run $run" yes no
        sleep 0.1
    done
    processfile status "$run"
}
count() {
    grep -c "$1" "$place/output" || true
}
# The merge has the old target and the candidate as parents, and exactly the candidate's tree. The run can explain itself.
merged() {
    expect "first parent is the old target" "$(git rev-parse main^1)" "$before"
    expect "merged tree is the candidate's" "$(git rev-parse 'main^{tree}')" "$(git rev-parse 'main^2^{tree}')"
    expect "only my own file is uncommitted" "$(git status --porcelain)" "?? notes.txt"
    "$program" inspect "$run" >"$place/output"
    {
        echo "$name"
        sed '1,/^Events/d' "$place/output" | grep -E '^ +[0-9]+ |^ +-> ' |
            sed -E 's/ [0-9]{4}-[0-9-]+T[0-9:.]+Z / /; s/[0-9a-f]{12,}/(id)/g'
    } >>"$events"
}

repository automatic
processfile validate
until_code 0 run --input "$task"
merged
expect "greet.sh" "$(sh greet.sh)" "Hello, everyone"

repository replanned replanned approval
until_code 11 run --input "$task"
expect "target before the approval" "$(git rev-parse main)" "$before"
expect "plans" "$(count '^  *[0-9]* plan: completed')" 3
expect "implementations" "$(count '^  *[0-9]* implement: candidate')" 2
approve
merged
expect "greet.sh Ada" "$(sh greet.sh Ada)" "Hello, Ada"
expect "greet.sh" "$(sh greet.sh)" "Hello"

repository dispute
until_code 11 run --input "$task"
expect "implementations" "$(count '^  *[0-9]* implement: candidate')" 3
approval=$(suggested approve)
processfile inspect "$run" >"$place/output"
sed -n '/^Requests/,/^Events/p' "$place/output"
expect "provisional decisions" "$(count '^  About finding 2')" 1
expect "target before the approval" "$(git rev-parse main)" "$before"
# shellcheck disable=SC2086 # These are the words of the command.
until_code 0 $approval
merged
expect "greet.sh" "$(sh greet.sh)" "Hello, dear friends"

repository interrupted interrupted automatic
show processfile run --input "$task"
"$program" run --input "$task" &
engine=$!
until [ -e "$PROCESSFILE_HOME.implementing" ]; do
    kill -0 "$engine" 2>/dev/null || expect "the implementer has begun" no yes
    sleep 0.1
done
show kill -9 "$engine"
kill -9 "$engine"
wait "$engine" || true
run=$("$program" status | sed -n 's/^Run \([0-9a-f]*\): running/\1/p')
until_abandoned
# The implementer has survived, and finishes its work.
touch "$PROCESSFILE_HOME.continue"
# This one has the program killed as soon as Git has moved the branch, before the program can know.
mkdir "$place/bin"
cat >"$place/bin/git" <<END
#!/bin/sh
"$(command -v git)" "\$@" || exit
case "\$*" in *"processfile: merge run"*) kill -9 "\$PPID" ;; esac
END
chmod +x "$place/bin/git"
usual=$PATH
PATH=$place/bin:$PATH
until_code 137 resume "$run"
PATH=$usual
expect "merges" "$(git rev-list --count --merges main)" 1
expect "the message on disk" "$(cat messages/greeting.txt)" "Hello"
until_abandoned
until_code 0 resume "$run"
expect "merges" "$(git rev-list --count --merges main)" 1
merged
expect "implementers" "$(count 'started [0-9]* implement')" 1
expect "greet.sh" "$(sh greet.sh)" "Hello, everyone"

repository moved approval approval
until_code 11 run --input "$task"
echo "Say hello." >about.txt
git add about.txt
git commit --quiet -m "Somebody else's change"
before=$(git rev-parse HEAD)
approve 11
expect "target after an approval of something else" "$(git rev-parse main)" "$before"
expect "implementations since then" "$(count '^  *[0-9]* implement')" 0
approve
merged
expect "about.txt" "$(cat about.txt)" "Say hello."
expect "greet.sh Ada" "$(sh greet.sh Ada)" "Hello, Ada"

repository disabled disabled automatic
until_code 11 run --input "$task"
expect "failed checks" "$(count 'behavior FAILED')" 1
grep Reason: "$place/output" | grep -q "a file of the process definition was changed"
# shellcheck disable=SC2046 # These are the words of the command.
until_code 0 $(suggested fix) --message "Leave the checks alone."
merged
expect "changed files" "$(git diff --name-only main^1 main)" messages/greeting.txt
expect "greet.sh" "$(sh greet.sh)" "Hello, everyone"

printf '\nAll six runs went as expected.\n'
