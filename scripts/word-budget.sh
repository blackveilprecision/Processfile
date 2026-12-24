#!/bin/sh
# Keeps docs/architecture.md short enough to be read. A word is what `wc -w` counts in the complete Markdown source.
# Takes another file as an argument, for the tests.
set -e
target=2400 warning=2500 maximum=2650
file=${1:-"$(dirname "$0")/../docs/architecture.md"}
words=$(LC_ALL=C wc -w <"$file")
words=$((words)) # Some systems pad the number
budget="$words words (target $target, warning above $warning, maximum $maximum)"
if [ "$words" -gt "$maximum" ]; then
    echo "ERROR: architecture: $budget. Condense it without losing a requirement, or let a person decide." >&2
    exit 1
elif [ "$words" -gt "$warning" ]; then
    echo "WARNING: architecture: $budget. Condense it before adding more." >&2
else
    echo "Architecture: $budget."
fi
