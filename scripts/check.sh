#!/bin/sh
# Everything that has to pass before a change is merged. It needs Rust, Git and nothing else, so it runs the same way by
# hand, on another machine or as a check in a Processfile.
set -e
cd "$(dirname "$0")/.."
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
sh examples/greeting/demo.sh >/dev/null
echo "All checks passed on $(uname -s)."
