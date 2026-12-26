#!/bin/sh
# Stands for `claude` and `codex` in every test that brings no other, so that no test can start a real agent.
echo "$(basename "$0"): there is no agent in tests" >&2
exit 1
