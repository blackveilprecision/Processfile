# try.sh <project copy> <state> <processfile> ... : makes the repository and starts the run
set -e; here=$(cd "$(dirname "$0")" && pwd); to=$1; export PROCESSFILE_HOME=$2; shift 2
mkdir "$to"; cp -R "$here/project/." "$to"; cd "$to"; git init -q -b main; git add -A; git -c user.name=Owner -c user.email=owner@localhost commit -qm Initial
"$@" validate && "$@" run --input "$here/task.md"
