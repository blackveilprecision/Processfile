#!/bin/sh
test "$#" -ge 2 || exit 126
dir=$(dirname "$0") || exit 126
home=$1
action=$2
shift 2 || exit 126
case "$action:$#" in
    hook:1|read:2|install:1) ;;
    *) exit 126 ;;
esac

for name in reviewed.txt harness.sh selected.txt reviewer-skill.md; do
    test -f "$dir/$name" && test -r "$dir/$name" || exit 127
done
for name in harness.sh selected.txt reviewer-skill.md; do
    hash=$(git hash-object --no-filters "$dir/$name") || exit 126
    grep -Fxq "$hash  $name" "$dir/reviewed.txt" || exit 126
done

if test "$action" = install; then
    test -f "$1" && test -w "$1" || exit 126
    cat "$dir/reviewer-skill.md" >>"$1" || exit 126
    exit 0
fi

mkdir -p "$home" && printf '%s\n' "$action" >>"$home/log" || exit 126
path=${2-$1}
case "/$path/" in
    //*|*/../*) exit 126 ;;
esac
selected=no
while IFS= read -r line; do
    if test "$line" = "$path"; then selected=yes; fi
done <"$dir/selected.txt"
if test "$selected" != yes; then
    test "$action" = hook || exit 126
    echo denied
    exit 2
fi
test "$action" = read || exit 0
command -v python3 >/dev/null || exit 127
head=$(git rev-parse HEAD) || exit 126
python3 -I -B -c '
import json, os, socket, sys
port, head, path = sys.argv[1:]
request = ["read", os.environ["PROCESSFILE_RUN"], head, os.getcwd(), path]
with socket.create_connection(("127.0.0.1", int(port)), timeout=3) as sock:
    sock.sendall(json.dumps(request).encode() + b"\n")
    data = sock.makefile("rb").read(4098)
if data == b"missing":
    sys.exit(127)
if not data.startswith(b"+") or len(data) > 4097:
    sys.exit(126)
sys.stdout.buffer.write(data[1:])
' "$1" "$head" "$path" && exit 0
test "$?" = 127 && exit 127
exit 126
