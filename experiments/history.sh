# history.sh <directory> <bare repository> [branch]: what workspaces cost in a repository with a long history. One measurement each,
# after the files have been read once. `small` as the repository makes one whose history is in three packs and some loose objects, to
# check that all of it, and nothing of another run, gets into a workspace.
if [ "$2" = small ]; then
    rm -rf "$1"; mkdir -p "$1/source"; D=$(cd "$1" && pwd -P); set -- "$D" "$D/small.git"; git init -q --bare -b main "$2"; git init -q -b main "$1/source"
    for p in 1 2 3 4; do
        for i in 1 2 3; do echo $p$i | tee "$1/source/README.md" >"$1/source/f$p$i"; git -C "$1/source" add -A; git -C "$1/source" -c user.name=E -c user.email=e commit -qm $p$i; done
        git -C "$2" fetch -q --no-auto-gc "$1/source" main:main; [ $p = 4 ] || git -C "$2" repack -dq
    done; echo "packs before: $(ls "$2"/objects/pack/*.pack | wc -l)"
fi
B=$(cd "$2" && pwd -P) && mkdir -p "$1" && cd "$1" || exit 1; R=${3:-main}; export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
# Git would otherwise put small packs together by itself, also in a new workspace.
export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=maintenance.auto GIT_CONFIG_VALUE_0=false
now() { python3 -c 'import time; print(time.time())'; }
free() { sync; python3 -c 'import os; s = os.statvfs("."); print(s.f_bavail * s.f_frsize)'; }
m() { n=$1; shift; f=$(free); a=$(now); "$@" >/dev/null 2>err || { echo "$n FAILED $(head -1 err)"; return; }; z=$(now); python3 -c "print(f'{\"$n\":<52}{$z - $a:6.1f} s {($f - $(free)) / 1e6:8.0f} MB')"; }
copy() { if [ "$(uname)" = Darwin ]; then cp -c "$@"; else cp --reflink=always "$@"; fi; }
full() { git init -q $1 && git -C $1 fetch -q --no-tags "file://$B" $C && git -C $1 checkout -q --detach $C; }
flat() { git init -q $1 && git -C $1 fetch -q --no-tags --depth 1 "file://$B" $C && git -C $1 checkout -q --detach $C; }
# The packs that the engine has marked to be kept as they are: the target's history, and nothing of any run. The fetch adds the examined commit; the reference spares it a walk
# through the whole history.
packs() { git init -q $1 && for k in "$B"/objects/pack/*.keep; do copy "${k%.keep}.pack" "${k%.keep}.idx" $1/.git/objects/pack/ || return 1; done && git -C $1 update-ref refs/base $T && git -C $1 fetch -q --no-tags "$B" $C && git -C $1 checkout -q --detach $C; }
tree() { git -C "$B" worktree add -q --detach "$PWD/$1" $C; }
commit() { rm -f idx; GIT_INDEX_FILE=$PWD/idx git --git-dir="$B" --work-tree=$1 read-tree $C && GIT_INDEX_FILE=$PWD/idx git --git-dir="$B" --work-tree=$1 add -A && GIT_INDEX_FILE=$PWD/idx git --git-dir="$B" write-tree; }
T=$(git -C "$B" rev-parse "$R"); export GIT_AUTHOR_NAME=E GIT_AUTHOR_EMAIL=e GIT_COMMITTER_NAME=E GIT_COMMITTER_EMAIL=e
[ -z "$(git -C "$B" for-each-ref refs/runs)" ] || { echo "$2 has refs/runs of an earlier attempt, so it is unknown which packs hold only the target's history"; exit 1; }
# Everything is the target's until the first object of a run exists, so every pack is marked before that.
git -C "$B" repack -dq; P=0; for p in "$B"/objects/pack/*.pack; do touch "${p%.pack}.keep"; P=$((P+1)); done
run() { export GIT_INDEX_FILE=$PWD/i; git -C "$B" read-tree $T; git -C "$B" update-index --add --cacheinfo 100644,$(echo $1 | git -C "$B" hash-object -w --stdin),$1; git -C "$B" commit-tree -p $T -m $1 $(git -C "$B" write-tree); }
C=$(run candidate); U=$(run another-run); git -C "$B" update-ref refs/runs/r1 $C; git -C "$B" update-ref refs/runs/r2 $U
# The objects of the runs are in a pack of their own, without a mark.
Q=$(git -C "$B" rev-list --objects $C $U --not $T | cut -d' ' -f1 | git -C "$B" pack-objects -q "$B/objects/pack/pack"); git -C "$B" prune-packed -q
echo "$(git -C "$B" rev-list --count $C) commits, $(git -C "$B" ls-tree -r $C | wc -l | tr -d ' ') files, $(du -sh "$B" | cut -f1), $(uname -s), $(git --version)"
cat "$B"/objects/pack/* >/dev/null
m "linked worktree (the present way)" tree w0; [ -n "$FULL" ] && m "new repository, whole history fetched" full w1; m "new repository, only the examined commit" flat w2; m "new repository, packs copied by the file system" packs w3
is() { [ "$2" = "$3" ] && echo "ok    $1: $2" || { echo "WRONG $1: $2 instead of $3"; W=1; }; }; W=0
is "packs of the target that are marked" $(ls "$B"/objects/pack/*.keep | wc -l) $P
is "packs of the target in the workspace" $(cd "$B/objects/pack"; for k in *.keep; do [ -f "$OLDPWD/w3/.git/objects/pack/${k%.keep}.pack" ] && echo; done | wc -l) $P
is "pack of the runs in the workspace" $([ -e "w3/.git/objects/pack/pack-$Q.pack" ] && echo yes || echo no) no
is "commits of the history in the workspace" $(git -C w3 rev-list --count HEAD) $(git -C "$B" rev-list --count $C)
# Every object of the history, which takes long in a large one.
[ $(git -C "$B" rev-list --count $T) -gt 20000 ] || is "objects of the history in the workspace" $(git -C w3 rev-list --objects HEAD | cut -d' ' -f1 | git -C w3 cat-file --batch-check='%(objecttype)' | grep -vc missing) $(git -C "$B" rev-list --objects $C | wc -l)
is "objects of the other run in the workspace" $(git -C "$B" rev-list --objects $U --not $C | cut -d' ' -f1 | git -C w3 cat-file --batch-check | grep -vc missing) 0
for w in w2 w3; do git -C $w rev-list -n 200 --objects HEAD >/dev/null 2>&1 && echo "$w is complete for 200 commits"; done
echo x >> w2/README.md; m "engine's commit of all files, new index" commit w2; m "the same again" commit w2
for i in 1 2; do m "check made anew, only the examined commit, $i" flat c$i; m "check made anew, packs copied, $i" packs d$i; done
m "log of one file, whole history" git -C w3 log --oneline -5 -- README.md; echo "log in the short one: $(git -C w2 log --oneline | wc -l | tr -d ' ') commit"
git -C "$B" worktree remove --force "$PWD/w0"; git -C "$B" update-ref -d refs/runs/r1; git -C "$B" update-ref -d refs/runs/r2; rm -f "$B/objects/pack/pack-$Q".*; exit $W
