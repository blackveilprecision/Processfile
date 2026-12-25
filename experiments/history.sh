# history.sh <directory> <bare repository> [branch]: what workspaces cost in a repository with a long history. One measurement each,
# after the files have been read once.
B=$(cd "$2" && pwd -P) && mkdir -p "$1" && cd "$1" || exit 1; R=${3:-main}; export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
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
C=$(export GIT_INDEX_FILE=$PWD/i; git -C "$B" read-tree $T; git -C "$B" update-index --add --cacheinfo 100644,$(echo candidate | git -C "$B" hash-object -w --stdin),candidate; git -C "$B" commit-tree -p $T -m Candidate $(git -C "$B" write-tree)); git -C "$B" update-ref refs/runs/r1 $C
U=$(git -C "$B" commit-tree -p $T -m "Another run" $T^{tree}); git -C "$B" update-ref refs/runs/r2 $U
echo "$(git -C "$B" rev-list --count $C) commits, $(git -C "$B" ls-tree -r $C | wc -l | tr -d ' ') files, $(du -sh "$B" | cut -f1), $(uname -s), $(git --version)"
cat "$B"/objects/pack/* >/dev/null; for p in "$B"/objects/pack/*.pack; do [ -n "$(ls "$B"/objects/pack/*.keep 2>/dev/null)" ] || touch "${p%.pack}.keep"; done; printf "$C\n$U\n" | git -C "$B" pack-objects -q "$B/objects/pack/pack" >/dev/null; git -C "$B" prune-packed -q  # the commits of the runs are in a pack of their own now
m "linked worktree (the present way)" tree w0; [ -n "$FULL" ] && m "new repository, whole history fetched" full w1; m "new repository, only the examined commit" flat w2; m "new repository, packs copied by the file system" packs w3
git -C w3 cat-file -e $U 2>/dev/null && echo "WRONG: w3 contains another run" || echo "w3 contains nothing of another run"
for w in w2 w3; do git -C $w rev-list -n 200 --objects HEAD >/dev/null 2>&1 && echo "$w is complete for 200 commits"; done
echo x >> w2/README.md; m "engine's commit of all files, new index" commit w2; m "the same again" commit w2
for i in 1 2; do m "check made anew, only the examined commit, $i" flat c$i; m "check made anew, packs copied, $i" packs d$i; done
m "log of one file, whole history" git -C w3 log --oneline -5 -- README.md; echo "log in the short one: $(git -C w2 log --oneline | wc -l | tr -d ' ') commit"
git -C "$B" worktree remove --force "$PWD/w0"
