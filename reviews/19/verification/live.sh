# live.sh <processfile> <new directory> [differ]: a real conflict through the program with mock agents, then garbage collection.
# With `differ`, the engine's clone writes conflicts in another style between the implementer and the review, like another Git.
# GREETING names the directory examples/greeting of the repository. EXTERNAL=1 also tries diff.external.
set -eu
program=$1 place=$2 mode=${3:-same}
mkdir "$place"; place=$(cd "$place" && pwd -P); export PROCESSFILE_HOME="$place/state" GIT_CONFIG_GLOBAL=/dev/null
src=${GREETING:?}; cp -R "$src/project" "$place/p"; cd "$place/p"
cat >.processfile/mock.yaml <<'M'
plan:
  - - return: { result: { Plan: { content: Greet all., assumptions: [] } } }
check_plan:
  - - return: { result: { CheckPlan: [] } }
  - - return: { result: { CheckPlan: [] } }
implement:
  - - write: { path: messages/greeting.txt, content: "Hello, everyone\n" }
    - write: { path: extra.txt, content: "x\n" }
    - return: { summary: Greets everyone. }
  - - run: "git rev-parse 'HEAD^{tree}' >seen-tree.txt; git show 'HEAD:messages/greeting.txt' | cmp - messages/greeting.txt; cat messages/greeting.txt >seen-greeting.txt; sleep 4"
    - write: { path: messages/greeting.txt, content: "Hello, all of you\n" }
    - return: { summary: Both. }
review:
  - - return: { result: { Review: { findings: [], assessments: {}, rechecks: {} } } }
  - - return: { result: { Review: { findings: [], assessments: {}, rechecks: {} } } }
M
g() { git -c user.name=Owner -c user.email=owner@localhost "$@"; }
g init -q -b main; g add -A; g commit -qm Initial
"$program" run --input "$src/approval.md" >"$place/1.log" || true
run=$("$program" status | sed -n 's/^Run \([0-9a-f]*\).*/\1/p')
echo 'Hello, you' >messages/greeting.txt; g commit -qam 'Somebody else'
id=$("$program" status | sed -n 's/.*approve --for \([0-9a-f]*\).*/\1/p')
"$program" decide "$run" approve --for "$id" >"$place/2.log" & engine=$!
clone=$(echo "$place"/state/repositories/*.git)
n=0; until git --git-dir="$clone" for-each-ref | grep -q "/conflict-"; do sleep 0.05; n=$((n+1)); [ $n -lt 400 ]; done
[ "$mode" = same ] || git --git-dir="$clone" config merge.conflictStyle diff3
wait $engine || true
command=$("$program" inspect "$run" | sed -n 's/.*what the implementer decided: //p' | tail -1)
compared=$(echo "$command" | sed "s/.* diff //; s/ .*//") candidate=${command##* }
of_clone() { git --git-dir="$clone" "$@"; }
kept=$(of_clone rev-parse "$(of_clone for-each-ref --format='%(refname)' | grep /conflict-)^{tree}")
seen=$(of_clone show "$candidate:seen-tree.txt") # written by the implementer in its workspace, before it changed anything
echo "tree in the implementer's workspace: $seen"
echo "tree that the reference keeps:       $kept"
echo "tree that inspect compares with:     $compared"
of_clone show "$candidate:seen-greeting.txt" >"$place/seen"; of_clone show "$compared:messages/greeting.txt" >"$place/compared" 
cmp -s "$place/seen" "$place/compared" && echo "the conflict that inspect shows is what the implementer had on disk" || echo "the conflict that inspect shows is NOT what the implementer had on disk"
sh -c "$command -- messages" >"$place/before.diff"
grep '^-' "$place/before.diff"
git --git-dir="$clone" gc --quiet --prune=now
if sh -c "$command -- messages" >"$place/after.diff" 2>"$place/after.err"; then cmp "$place/before.diff" "$place/after.diff" && echo "same output after gc"; else echo "FAILS after gc: $(cat "$place/after.err")"; fi
if [ -n "${EXTERNAL:-}" ]; then
    printf '[diff]\n external = echo EXTERNAL-TOOL\n' >"$place/config"
    echo "with diff.external, the same command prints:"; GIT_CONFIG_GLOBAL="$place/config" sh -c "$command -- messages" | cut -c1-40 || true
fi
