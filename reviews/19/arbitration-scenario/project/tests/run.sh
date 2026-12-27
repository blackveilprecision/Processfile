#!/bin/sh
# Every test is a script in this directory that fails if something is wrong.
set -e
cd "$(dirname "$0")/.."
for test in tests/test_*.sh; do [ ! -e "$test" ] || sh "$test"; done
