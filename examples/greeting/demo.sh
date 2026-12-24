#!/bin/sh
# Two complete runs in temporary repositories: a change that is merged automatically, and one that a person approves.
# Prints every command, and fails if the merged program does not do what the task asked for.
set -e
here=$(cd "$(dirname "$0")" && pwd)
cargo build --quiet --locked --manifest-path "$here/../../Cargo.toml"
program=$(cargo metadata --format-version 1 --no-deps --locked --manifest-path "$here/../../Cargo.toml" |
    sed 's/.*"target_directory":"\([^"]*\)".*/\1/')/debug/processfile
place=$(mktemp -d)
trap 'rm -rf "$place"' EXIT
export PROCESSFILE_HOME="$place/state" GIT_CONFIG_GLOBAL=/dev/null
unset PROCESSFILE_RUN PROCESSFILE_ATTEMPT

processfile() {
    printf '\n$ processfile %s\n' "$*"
    "$program" "$@"
}
expect() {
    if [ "$2" != "$3" ]; then
        echo "$1: expected '$3', but got '$2'" >&2
        exit 1
    fi
    echo "OK: $1: $2"
}
repository() {
    printf '\n=== %s ===\n' "$1"
    cp -R "$here/project" "$place/$1"
    cp "$here/$1.yaml" "$place/$1/.processfile/mock.yaml"
    cd "$place/$1"
    git init --quiet --initial-branch=main
    git config user.name Owner
    git config user.email owner@localhost
    git add --all
    git commit --quiet -m Initial
    before=$(git rev-parse HEAD)
    echo "my notes" >notes.txt
}
# The merge has the old target and the candidate as parents, and exactly the candidate's tree.
merged() {
    expect "first parent is the old target" "$(git rev-parse main^1)" "$before"
    expect "merged tree is the candidate's" "$(git rev-parse 'main^{tree}')" "$(git rev-parse 'main^2^{tree}')"
    expect "only my own file is uncommitted" "$(git status --porcelain)" "?? notes.txt"
}

repository automatic
processfile validate
processfile run --input "$here/automatic.md"
merged
expect "greet.sh" "$(sh greet.sh)" "Hello, everyone"

repository approval
processfile run --input "$here/approval.md" | tee "$place/output" || true
run=$(sed -n 's/^Run \([0-9a-f]*\) on.*/\1/p' "$place/output")
approve=$(sed -n 's/^ *processfile \(decide .* approve .*\)$/\1/p' "$place/output")
expect "target before the approval" "$(git rev-parse main)" "$before"
processfile inspect "$run"
# shellcheck disable=SC2086 # These are the words of the command that `run` suggested.
processfile $approve
merged
expect "greet.sh Ada" "$(sh greet.sh Ada)" "Hello, Ada"
expect "greet.sh" "$(sh greet.sh)" "Hello"
