#!/bin/sh
# Everything that has to pass before a change is merged. It needs Rust, Git and, on Linux, bubblewrap. As a check
# in a Processfile it only runs on Linux: macOS allows no boundary within another.
set -e
cd "$(dirname "$0")/.."
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
# The tests of recovery need points at which the program ends like in a crash. The demonstration uses it without them.
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-features
# Two executions at once go through the same events.
events=$(mktemp -d)
trap 'rm -rf "$events"' EXIT
sh examples/greeting/demo.sh "$events/first" >/dev/null &
first=$!
sh examples/greeting/demo.sh "$events/second" >/dev/null
wait "$first"
cmp "$events/first" "$events/second"
# Last, so that a warning is not lost in the output of the tests.
sh scripts/word-budget.sh
echo "All checks passed on $(uname -s)."
