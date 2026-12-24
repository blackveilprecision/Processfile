#!/bin/sh
# Everything that has to pass before a change is merged. It needs Rust, Git and nothing else, so it runs the same way by
# hand, on another machine or as a check in a Processfile.
set -e
cd "$(dirname "$0")/.."
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
# The tests of recovery need points at which the program ends like in a crash. The demonstration uses it without them.
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-features
sh examples/greeting/demo.sh >/dev/null
# Last, so that a warning is not lost in the output of the tests.
sh scripts/word-budget.sh
echo "All checks passed on $(uname -s)."
