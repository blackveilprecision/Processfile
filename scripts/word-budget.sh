#!/bin/sh
# Keeps docs/architecture.md short enough to be read. A word is what `wc -w` counts in the complete Markdown source.
# Takes another file as an argument, for the tests.
set -e
target=2800 warning=3200 maximum=3500
file=${1:-"$(dirname "$0")/../docs/architecture.md"}
words=$(LC_ALL=C wc -w <"$file")
words=$((words)) # Some systems pad the number
budget="$words words (target $target, warning above $warning, maximum $maximum)"
if [ "$words" -eq 0 ]; then
    echo "ERROR: architecture: $file is empty." >&2
    exit 1
elif [ "$words" -gt "$maximum" ]; then
    echo "ERROR: architecture: $budget. Condense it without losing a requirement, or let a person decide." >&2
    exit 1
elif [ "$words" -gt "$warning" ]; then
    echo "WARNING: architecture: $budget. Review whether what is new belongs there." >&2
else
    echo "Architecture: $budget."
fi
