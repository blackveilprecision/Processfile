# builds.sh <directory> <repetitions>: ordinary builds in four ecosystems, in new workspaces, without and with the boundary, in a disposable home
V="none known"; D=$(cd "$(dirname "$0")" && pwd); E=$1; REP=${2:-3}; rm -rf "$E"; mkdir -p $E/src; cd $E
UB=$(python3 -m site --user-base); RU=${RUSTUP_HOME:-$HOME/.rustup}
mkdir -p src/rust/src src/cpp src/py src/js
cat > src/rust/Cargo.toml <<T
[package]
name = "sample"
version = "0.1.0"
edition = "2021"
build = "build.rs"
[dependencies]
serde_json = "1"
regex = "1"
[build-dependencies]
cc = "1"
[dev-dependencies]
tempfile = "3"
T
echo 'int twice(int x){return 2*x;}' > src/rust/c.c
echo 'fn main(){cc::Build::new().file("c.c").compile("twice");println!("cargo:rerun-if-changed=c.c");}' > src/rust/build.rs
cat > src/rust/src/lib.rs <<T
extern "C" { fn twice(x: i32) -> i32; }
pub fn double(x: i32) -> i32 { unsafe { twice(x) } }
#[test] fn doubles() { assert_eq!(double(2), 4); assert!(regex::Regex::new("a+").unwrap().is_match("aa")); }
#[test] fn files() { let d = tempfile::tempdir().unwrap(); std::fs::write(d.path().join("x"), serde_json::json!({"a":1}).to_string()).unwrap(); }
#[test] fn net() { let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); std::net::TcpStream::connect(l.local_addr().unwrap()).unwrap(); }
T
cat > src/cpp/CMakeLists.txt <<T
cmake_minimum_required(VERSION 3.20)
project(sample CXX)
include(FetchContent)
FetchContent_Declare(fmt GIT_REPOSITORY https://github.com/fmtlib/fmt.git GIT_TAG 11.2.0 GIT_SHALLOW TRUE)
FetchContent_MakeAvailable(fmt)
add_executable(t t.cpp)
target_link_libraries(t fmt::fmt)
enable_testing()
add_test(NAME t COMMAND t)
T
echo '#include <fmt/core.h>
int main(){return fmt::format("{}",42)=="42"?0:1;}' > src/cpp/t.cpp
echo 'pytest' > src/py/requirements.txt
cat > src/py/test_x.py <<T
import multiprocessing, sqlite3, socket, tempfile
def sq(x): return x*x
def test_pool():
    with multiprocessing.get_context("spawn").Pool(2) as p: assert p.map(sq,[1,2])==[1,4]
def test_db(tmp_path):
    c=sqlite3.connect(tmp_path/"x.db"); c.execute("pragma journal_mode=wal"); c.execute("create table a(x)")
def test_unix_socket():
    d=tempfile.mkdtemp(dir="/tmp"); s=socket.socket(socket.AF_UNIX); s.bind(d+"/s"); s.close()
T
echo '{"name":"sample","version":"1.0.0","dependencies":{"esbuild":"0.25.5","left-pad":"1.3.0"},"scripts":{"test":"node --test"}}' > src/js/package.json
echo 'const {test}=require("node:test"),a=require("node:assert");test("bundles",()=>{const r=require("esbuild").buildSync({stdin:{contents:"let x=1+1;console.log(x)"},write:false});a.ok(r.outputFiles.length)})' > src/js/x.test.js
cat > build.sh <<'T'
case $1 in
rust) cargo test -q;;
cpp) cmake -G Ninja -B build . && cmake --build build && ctest --test-dir build;;
py) if command -v uv >/dev/null; then uv venv -q .venv && uv pip install -q -r requirements.txt; else python3 -m venv .venv && .venv/bin/pip install -q -r requirements.txt; fi && .venv/bin/python -m pytest -q -p no:cacheprovider;;
js) npm install --no-audit --no-fund && npm test;;
esac
T
now() { python3 -c 'import time;print(time.time())'; }
run() { # variant policy eco label
  h=$E/$1; mkdir -p $h/.ssh $h/.aws $h/dev $h/state/runs; ws=$h/state/runs/$3-$4; rm -rf $ws; cp -R $E/src/$3 $ws
  pre=""; [ $2 = none ] || pre="python3 $D/boundary.py --home $h --state $h/state --run $ws --"
  a=$(now); (cd $ws && env -i PATH="$PATH" HOME=$h TERM=dumb TMPDIR=${TMPDIR:-/tmp} RUSTUP_HOME=$RU PYTHONUSERBASE=$UB $pre sh $E/build.sh $3) > $E/$1-$3-$4.log 2>&1; c=$?
  echo "$1 $3 $4 $c $a $(now)" | awk '{printf "%s %s %s %s %.2f\n",$1,$2,$3,$4,$6-$5}' >> $E/times; }
for v in $V; do mkdir -p $v/Library/Caches $v/.cargo $v/.cache $v/.npm $v/.local/share/uv; done
one() { for v in $V; do run $v $v $1 cold; done; i=0; while [ $i -lt $REP ]; do i=$((i+1)); for v in $V; do run $v $v $1 warm$i; done; done; }
for eco in ${ECOS:-rust cpp py js}; do one $eco; done
python3 - <<'P'
import collections,statistics
d=collections.defaultdict(list)
for l in open("times"):
    v,e,k,c,t=l.split(); d[v,e,k[:4]].append((int(c),float(t)))
print(f"{'':<6}{'':<6}"+"".join(f"{v:>20}" for v in("none","known")))
for e in("rust","cpp","py","js"):
    for k in("cold","warm"):
        print(f"{e:<6}{k:<6}"+"".join(f"{('ok ' if all(c==0 for c,_ in d[v,e,k]) else 'FAILED ')+format(statistics.median(t for _,t in d[v,e,k]),'.2f')+' s':>20}" if d[v,e,k] else f"{'-':>20}" for v in("none","known")))
P
for v in known; do for e in rust cpp py js; do echo "-- $v $e: $(grep -iE 'denied|not permitted|read-only|EPERM|EROFS|error' $E/$v-$e-cold.log | head -2 | cut -c1-220)"; done; done
