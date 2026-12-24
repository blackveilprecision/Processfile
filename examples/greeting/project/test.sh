# The greeting is one line, and every file in tests passes.
set -e
greeting=$(sh greet.sh)
test -n "$greeting"
test "$(printf '%s\n' "$greeting" | wc -l)" -eq 1
for file in tests/*.sh; do
    sh "$file"
done
