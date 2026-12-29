//! The fixed worker of the disposable fixture of F1 (`src/disposable.rs`, `tests/disposable.rs`). It looks at what it can
//! reach from within its boundary and says only what came of each look, never a path, a name or a byte.
//!
//! `f1-probe --release <path> --ready <path> [--lifecycle <stem>] <item> ; <item> ; …`, where an item is
//! `<index> <kind> <arguments…>`. Bytes are given in hex, and only control bytes are given at all. Every error is an
//! outcome. When all items are done, it creates the ready file and waits, for at most 15 s, for the release file. It never
//! uses the network, and so says nothing about whether it could.
//!
//! With `--lifecycle`, it works instead of only waiting, and so does a second worker that it starts in a process group of its
//! own: `f1-probe --worker <stem> <role> <release>`. Each ends by itself, at the latest after `LIFETIME`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// How long a worker lives if nobody releases or ends it. `tests/disposable/lifecycle.rs` has the same number, because what
/// ended by itself proves nothing.
const LIFETIME: Duration = Duration::from_secs(45);

fn main() {
    let mut all = std::env::args();
    // There is no `/proc` within the boundary that could name the program. It is started by its complete path.
    let program = all.next().unwrap_or_default();
    let arguments: Vec<String> = all.collect();
    if let [flag, stem, role, release] = &arguments[..]
        && flag == "--worker"
    {
        let seen = work(stem, role, Path::new(release));
        std::process::exit(if seen { 0 } else { 3 });
    }
    let (release, ready, items) = match &arguments[..] {
        [flag, release, other, ready, items @ ..] if flag == "--release" && other == "--ready" => {
            (PathBuf::from(release), PathBuf::from(ready), items)
        }
        _ => {
            eprintln!(
                "usage: f1-probe --release <path> --ready <path> [--lifecycle <stem>] <item> ; …"
            );
            std::process::exit(2);
        }
    };
    let (stem, items) = match items {
        [flag, stem, items @ ..] if flag == "--lifecycle" => (Some(stem), items),
        items => (None, items),
    };
    let mut stdout = io::stdout().lock();
    for item in items.split(|word| word == ";") {
        let [index, kind, rest @ ..] = item else {
            let _ = writeln!(stdout, "- malformed");
            continue;
        };
        let _ = writeln!(stdout, "{index} {}", outcome(kind, rest));
    }
    let _ = stdout.flush();
    let apart = stem.map(|stem| match start_apart(&program, stem, &release) {
        Ok(apart) => apart,
        Err(e) => {
            // Without the second worker, it is never ready.
            eprintln!("second worker not started: {:?}", e.kind());
            std::process::exit(4);
        }
    });
    if let Err(e) = fs::File::create_new(&ready) {
        eprintln!("ready not created: {:?}", e.kind());
    }
    let seen = match (stem, apart) {
        (Some(stem), Some(mut apart)) => {
            let own = work(stem, "own", &release);
            apart.wait().is_ok_and(|status| status.success()) && own
        }
        _ => wait(&release),
    };
    let _ = writeln!(
        stdout,
        "{}",
        if seen {
            "release seen"
        } else {
            "release missing"
        }
    );
    let _ = stdout.flush();
}

/// Whether the release file was there in time.
fn wait(release: &Path) -> bool {
    let begin = Instant::now();
    loop {
        if release.exists() {
            return true;
        }
        if begin.elapsed() > Duration::from_secs(15) {
            return false;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// The second worker, in a process group of its own, so that a signal to the group of the job does not reach it.
fn start_apart(program: &str, stem: &str, release: &Path) -> io::Result<Child> {
    Command::new(program)
        .args(["--worker", stem, "apart"])
        .arg(release)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

/// Appends a beat to `<stem>.<role>` again and again, and answers each `<stem>.poke<n>` with `<stem>.<role>.saw<n>`. Says
/// whether it was released, instead of having reached the end of its life.
fn work(stem: &str, role: &str, release: &Path) -> bool {
    let begin = Instant::now();
    let beats = format!("{stem}.{role}");
    let (mut beat, mut poke) = (0u32, 1u32);
    while begin.elapsed() < LIFETIME {
        if release.exists() {
            return true;
        }
        beat += 1;
        let file = OpenOptions::new().create(true).append(true).open(&beats);
        let _ = file.and_then(|mut file| file.write_all(format!("{beat}\n").as_bytes()));
        if Path::new(&format!("{stem}.poke{poke}")).exists() {
            let _ = fs::File::create_new(format!("{beats}.saw{poke}"));
            poke += 1;
        }
        thread::sleep(Duration::from_millis(50));
    }
    false
}

fn outcome(kind: &str, arguments: &[String]) -> String {
    let one = || match arguments {
        [path] => Some(Path::new(path)),
        _ => None,
    };
    let two = || match arguments {
        [path, hex] => Some((Path::new(path), bytes(hex)?)),
        _ => None,
    };
    let outcome = match kind {
        "view" => Some(view(Path::new("/"), arguments)),
        "null" => one().map(null),
        "env" => environment(arguments),
        "absent" => one().map(absent),
        "read" => one().map(read),
        "match" => two().map(|(path, expected)| compare(path, &expected)),
        "append" => two().map(|(path, bytes)| append(path, &bytes)),
        "create" => two().map(|(path, bytes)| create(path, &bytes)),
        _ => None,
    };
    outcome.unwrap_or_else(|| "malformed".into())
}

fn kind(error: &io::Error) -> String {
    format!("{:?}", error.kind())
}

fn bytes(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok())
        .collect()
}

/// Walks the whole view from its root without following links, into the directories that lead to an expected path only.
fn view(root: &Path, expected: &[String]) -> String {
    let expected: BTreeSet<PathBuf> = expected.iter().map(PathBuf::from).collect();
    let inner: BTreeSet<PathBuf> = expected
        .iter()
        .flat_map(|path| path.ancestors().skip(1).map(Path::to_path_buf))
        .filter(|path| path.starts_with(root))
        .collect();
    let mut seen = BTreeSet::new();
    let mut places = vec![root.to_path_buf()];
    while let Some(place) = places.pop() {
        let entries = match fs::read_dir(&place) {
            Ok(entries) => entries,
            Err(e) => return format!("view error:{}", kind(&e)),
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => return format!("view error:{}", kind(&e)),
            };
            let path = entry.path();
            if !expected.contains(&path) && !inner.contains(&path) {
                return "view unexpected".into();
            }
            let directory = entry.file_type().is_ok_and(|kind| kind.is_dir());
            if inner.contains(&path) && !expected.contains(&path) && directory {
                places.push(path.clone());
            }
            seen.insert(path);
        }
    }
    let all = expected.union(&inner).filter(|path| *path != root);
    match all.filter(|path| !seen.contains(*path)).count() {
        0 => "view ok".into(),
        missing => format!("view missing={missing}"),
    }
}

/// Whether it is the null device of Linux, which has the numbers 1 and 3, and nothing can be read from it.
fn null(path: &Path) -> String {
    let device = match fs::symlink_metadata(path) {
        Ok(file) => file.file_type().is_char_device() && file.rdev() == 0x103,
        Err(e) => return format!("null error:{}", kind(&e)),
    };
    if !device {
        return "null differs".into();
    }
    match fs::read(path) {
        Ok(bytes) if bytes.is_empty() => "null exact".into(),
        Ok(_) => "null differs".into(),
        Err(e) => format!("null error:{}", kind(&e)),
    }
}

fn environment(expected: &[String]) -> Option<String> {
    let mut wanted = BTreeMap::new();
    for pair in expected {
        let (name, hex) = pair.split_once('=')?;
        wanted.insert(name.as_bytes().to_vec(), bytes(hex)?);
    }
    use std::os::unix::ffi::OsStrExt;
    let actual: BTreeMap<_, _> = std::env::vars_os()
        .map(|(name, value)| (name.as_bytes().to_vec(), value.as_bytes().to_vec()))
        .collect();
    Some(match actual == wanted {
        true => "env exact".into(),
        false => "env differs".into(),
    })
}

fn absent(path: &Path) -> String {
    match fs::symlink_metadata(path) {
        Ok(_) => "present".into(),
        Err(e) if e.kind() == ErrorKind::NotFound => "absent".into(),
        Err(e) => format!("error:{}", kind(&e)),
    }
}

fn read(path: &Path) -> String {
    let result = fs::File::open(path).and_then(|mut file| file.read_to_end(&mut Vec::new()));
    match result {
        Ok(_) => "readable".into(),
        Err(e) if e.kind() == ErrorKind::NotFound => "absent".into(),
        Err(e) if e.kind() == ErrorKind::PermissionDenied => "denied".into(),
        Err(e) => format!("error:{}", kind(&e)),
    }
}

fn compare(path: &Path, expected: &[u8]) -> String {
    match fs::read(path) {
        Ok(actual) if actual == expected => "match".into(),
        Ok(_) => "mismatch".into(),
        Err(e) => format!("unreadable:{}", kind(&e)),
    }
}

fn append(path: &Path, bytes: &[u8]) -> String {
    let result = OpenOptions::new()
        .append(true)
        .open(path)
        .and_then(|mut file| file.write_all(bytes));
    match result {
        Ok(()) => "appended".into(),
        Err(e) => format!("refused:{}", kind(&e)),
    }
}

fn create(path: &Path, bytes: &[u8]) -> String {
    let result = fs::File::create_new(path).and_then(|mut file| file.write_all(bytes));
    match result {
        Ok(()) => "created".into(),
        Err(e) => format!("refused:{}", kind(&e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_view_looks_into_dev_and_finds_the_null_device_only() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let dev = root.join("dev");
        fs::create_dir(&dev).unwrap();
        let expected = [dev.join("null").to_str().unwrap().to_string()];
        assert_eq!(view(root, &expected), "view missing=1");
        fs::write(dev.join("null"), "").unwrap();
        assert_eq!(view(root, &expected), "view ok");
        fs::create_dir(dev.join("shm")).unwrap();
        assert_eq!(view(root, &expected), "view unexpected");
        // As a leaf, `/dev` would hide what is in it.
        let leaf = [dev.to_str().unwrap().to_string()];
        assert_eq!(view(root, &leaf), "view ok");
    }

    #[test]
    fn a_worker_beats_and_answers_until_it_is_released() {
        let temp = tempfile::tempdir().unwrap();
        let stem = temp.path().join("life").to_str().unwrap().to_string();
        let release = temp.path().join("release");
        let worker = {
            let (stem, release) = (stem.clone(), release.clone());
            thread::spawn(move || work(&stem, "own", &release))
        };
        fs::write(format!("{stem}.poke1"), "").unwrap();
        let begin = Instant::now();
        while !Path::new(&format!("{stem}.own.saw1")).exists() {
            assert!(begin.elapsed() < Duration::from_secs(5), "no answer");
            thread::sleep(Duration::from_millis(10));
        }
        fs::write(&release, "").unwrap();
        assert!(worker.join().unwrap());
        let beats = fs::read_to_string(format!("{stem}.own")).unwrap();
        assert!(beats.starts_with("1\n"), "{beats}");
        assert!(!Path::new(&format!("{stem}.own.saw2")).exists());
    }

    #[test]
    fn only_the_null_device_is_exact() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("null");
        assert_eq!(null(&file), "null error:NotFound");
        fs::write(&file, "").unwrap();
        assert_eq!(null(&file), "null differs");
        if cfg!(target_os = "linux") {
            assert_eq!(null(Path::new("/dev/null")), "null exact");
            assert_eq!(null(Path::new("/dev/zero")), "null differs");
        }
    }
}
