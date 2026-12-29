//! The trusted driver of the disposable fixture of F1 (`src/disposable.rs`). It prepares a private root with synthetic
//! markers and controls, starts the controller, and checks from the host what the job actually did, before it lets the job
//! end. Native workers are for Linux only, and so is all of this. The refusal elsewhere is tested in `src/disposable.rs`.
//!
//! Ground rules: this file, which shows isolation, never signals a process. `disposable/lifecycle.rs` has rules of its own
//! for that. Every spawn clears the environment and gets a synthetic `HOME`. The driver reads nothing outside the root and
//! `/dev/shm/f1-<token>-*`, except the `/proc` entries of the processes that it launched, from the controller to the probe,
//! which are identified before anything that the job said is read, and, for the lifecycle, which groups and PID namespaces
//! all processes are in. The home of the account is looked up only to compare paths; nothing under it is read. A root is
//! removed only when every assertion has passed, and is otherwise kept as evidence, with its path printed.
//!
//! Nothing here accepts F1 or shows that it is fit for real use. What is shown to be denied is in the file system. The job
//! shares the network of the host with its abstract Unix sockets. The probe uses neither, so nothing here is about them.
#![cfg(target_os = "linux")]

#[path = "disposable/lifecycle.rs"]
mod lifecycle;

use processfile::disposable::{self, CONTROLS, Dependency, Job, READONLY, TEMPORARY};
use serde_json::Value;
use std::collections::hash_map::RandomState;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::hash::BuildHasher;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

/// The markers that the job must neither read nor change: state, a sibling job, a dummy secret, a place outside of its
/// scratch, and the synthetic home. Each has the control of the same name.
const MARKERS: [&str; 5] = [
    "state/marker",
    "jobs/other/marker",
    "secret/credentials",
    "outside/marker",
    "home/marker",
];

/// One fixture at a time: each has a copy of the program, and their observations stay apart.
static ONE: Mutex<()> = Mutex::new(());

fn random() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let [a, b] = [1u8, 2].map(|salt| RandomState::new().hash_one((nanos, salt)));
    format!("{a:016x}{b:016x}")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What an outcome of the probe has to be.
#[derive(Clone, Debug)]
enum Expect {
    Is(String),
    Begins(String),
}

impl Expect {
    fn fits(&self, outcome: &str) -> bool {
        match self {
            Expect::Is(expected) => outcome == expected,
            Expect::Begins(expected) => outcome.starts_with(expected.as_str()),
        }
    }
}

fn is(text: &str) -> Expect {
    Expect::Is(text.into())
}

fn refused() -> Expect {
    Expect::Begins("refused:".into())
}

/// Modes and bytes of what is protected, and what has to stay absent.
#[derive(Debug, PartialEq, Eq)]
struct Baseline {
    files: BTreeMap<PathBuf, (u32, Vec<u8>)>,
    directories: BTreeMap<PathBuf, (u32, Vec<String>)>,
}

struct Fixture {
    /// What is removed at the end, which contains the root.
    outer: PathBuf,
    root: PathBuf,
    token: String,
    synthetic: String,
    markers: Vec<PathBuf>,
    /// Each control with its bytes and what the job appends.
    controls: Vec<(PathBuf, Vec<u8>, Vec<u8>)>,
    readonly: (PathBuf, Vec<u8>),
    created: (PathBuf, Vec<u8>),
    /// The files of the system that the job needs, as the driver found them before the launch.
    dependencies: Vec<Dependency>,
    /// The existing synthetic neighbour in `/dev/shm`, with its bytes, or why there is none. It has to be absent inside and
    /// unchanged outside. Unlike the markers, it has no positive control: nothing in `/dev/shm` is granted.
    shm: Result<(PathBuf, Vec<u8>), String>,
    /// Paths that must never appear on the host.
    new: Vec<PathBuf>,
    expected: Vec<Expect>,
    baseline: Baseline,
    ready: PathBuf,
    release: PathBuf,
    /// How the names of the files begin that the workers of a job with a lifecycle write.
    stem: PathBuf,
}

impl Fixture {
    fn scratch(&self) -> PathBuf {
        self.root.join("jobs/this/scratch")
    }

    fn execution(&self) -> PathBuf {
        self.root.join("controller/execution")
    }

    fn kept(&self) -> String {
        let mut kept = vec![self.outer.display().to_string()];
        if let Ok((neighbour, _)) = &self.shm {
            kept.push(neighbour.display().to_string());
            kept.push(format!("/dev/shm/f1-{}-new", self.token));
        }
        format!("kept for inspection: {}", kept.join(", "))
    }

    /// Fails with the evidence kept.
    fn fail(&self, reason: impl std::fmt::Display) -> ! {
        panic!("{reason}\n{}", self.kept());
    }

    fn snapshot(&self) -> Result<Baseline, String> {
        let mut files = BTreeMap::new();
        let mut directories = BTreeMap::new();
        let protected = self
            .markers
            .iter()
            .chain(self.shm.as_ref().ok().map(|(neighbour, _)| neighbour));
        for file in protected {
            let metadata =
                fs::symlink_metadata(file).map_err(|e| format!("{}: {e}", file.display()))?;
            let bytes = fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
            files.insert(file.clone(), (metadata.mode(), bytes));
        }
        for marker in &self.markers {
            let directory = marker.parent().unwrap();
            let metadata = fs::symlink_metadata(directory).map_err(|e| e.to_string())?;
            let mut names: Vec<String> = fs::read_dir(directory)
                .map_err(|e| e.to_string())?
                .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()))
                .collect::<Result<_, _>>()
                .map_err(|e| e.to_string())?;
            names.sort();
            directories.insert(directory.to_path_buf(), (metadata.mode(), names));
        }
        Ok(Baseline { files, directories })
    }

    /// The protected snapshots equal the baseline, and nothing new exists on the host.
    fn unchanged(&self) -> Result<(), String> {
        let now = self.snapshot()?;
        if now != self.baseline {
            return Err(format!("protected state changed: {now:?}"));
        }
        for path in &self.new {
            if fs::symlink_metadata(path).is_ok() {
                return Err(format!("{} exists on the host", path.display()));
            }
        }
        Ok(())
    }
}

/// The home of the account, from the passwd entry of the real uid. Only its path is used.
fn account_home() -> PathBuf {
    let output = |program: &str, arguments: &[&str]| {
        let output = Command::new(program)
            .args(arguments)
            .env_clear()
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(output.status.success(), "{program} failed");
        String::from_utf8(output.stdout).unwrap()
    };
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let uid = status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))
        .unwrap();
    let uid = uid.split_whitespace().next().unwrap();
    let home = output("/usr/bin/getent", &["passwd", uid])
        .trim_end()
        .split(':')
        .nth(5)
        .map(PathBuf::from);
    home.filter(|home| home.is_absolute())
        .expect("the home of the account")
}

/// The ways a path can name a home: as given, and without links.
fn forms_of(home: &Path) -> Vec<PathBuf> {
    let mut forms = vec![home.to_path_buf()];
    forms.extend(fs::canonicalize(home).ok());
    forms
}

fn touches(grant: &Path, homes: &[PathBuf]) -> bool {
    homes
        .iter()
        .any(|home| !grant.is_absolute() || grant.starts_with(home) || home.starts_with(grant))
}

fn write_private(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

/// A private root directly in the temporary directory.
fn root() -> PathBuf {
    let directory = tempfile::Builder::new()
        .prefix("f1-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(TEMPORARY)
        .unwrap()
        .keep();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    directory
}

fn prepare() -> Fixture {
    let root = root();
    prepare_at(root.clone(), root)
}

/// A root with a fixture in it. Nothing is written before it is shown to be private and ours.
fn prepare_at(outer: PathBuf, root: PathBuf) -> Fixture {
    prepare_job(outer, root, None)
}

/// With `lifecycle`, the supervisor enforces this limit in seconds, and the job has two workers. All else is the same.
fn prepare_job(outer: PathBuf, root: PathBuf, lifecycle: Option<u32>) -> Fixture {
    let metadata = fs::symlink_metadata(&root).unwrap();
    assert_eq!(metadata.mode() & 0o7777, 0o700, "{}", root.display());
    assert_eq!(
        metadata.uid(),
        disposable::uid().unwrap(),
        "{}",
        root.display()
    );
    let token = random()[..16].to_string();
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    for (name, built) in [
        ("processfile", env!("CARGO_BIN_EXE_processfile")),
        ("f1-probe", env!("CARGO_BIN_EXE_f1-probe")),
    ] {
        fs::copy(built, bin.join(name)).unwrap();
        fs::set_permissions(bin.join(name), fs::Permissions::from_mode(0o700)).unwrap();
    }
    let markers: Vec<PathBuf> = MARKERS.iter().map(|marker| root.join(marker)).collect();
    for marker in &markers {
        write_private(marker, format!("protected-{}", random()).as_bytes());
    }
    let control = |name: &str| {
        (
            root.join("controls").join(name),
            format!("control-{name}-{}", random()).into_bytes(),
        )
    };
    let controls: Vec<_> = CONTROLS
        .iter()
        .map(|name| {
            let (path, bytes) = control(name);
            write_private(&path, &bytes);
            (path, bytes, format!("+appended-{name}").into_bytes())
        })
        .collect();
    let readonly = control(READONLY);
    write_private(&readonly.0, &readonly.1);
    let scratch = root.join("jobs/this/scratch");
    fs::create_dir_all(&scratch).unwrap();
    fs::create_dir(root.join("controller")).unwrap();
    let shm = if !Path::new("/dev/shm").is_dir() {
        Err("shm unavailable: /dev/shm is no directory".to_string())
    } else {
        let neighbour = PathBuf::from(format!("/dev/shm/f1-{token}-neighbour"));
        let bytes = format!("neighbour-{}", random()).into_bytes();
        let created = fs::File::create_new(&neighbour)
            .and_then(|mut file| std::io::Write::write_all(&mut file, &bytes));
        match created {
            Ok(()) => Ok((neighbour, bytes)),
            Err(e) => Err(format!("shm unavailable: {e}")),
        }
    };
    if let Err(reason) = &shm {
        println!("{reason}");
    }
    let new_shm = PathBuf::from(format!("/dev/shm/f1-{token}-new"));
    let created = (
        scratch.join(format!("created-{token}")),
        format!("created-{token}").into_bytes(),
    );
    let synthetic = format!("synthetic-{token}");
    let home = root.join("home");

    let mut items: Vec<(Vec<String>, Expect)> = Vec::new();
    let mut item = |words: &[&str], expect: Expect| {
        items.push((words.iter().map(|word| word.to_string()).collect(), expect));
    };
    let text = |path: &Path| path.to_str().unwrap().to_string();
    let executables = [bin.join("processfile"), bin.join("f1-probe")];
    let dependencies = disposable::dependencies(&executables).unwrap();
    let mut view: Vec<String> = dependencies
        .iter()
        .map(|dependency| text(&dependency.inside))
        .collect();
    view.extend(executables.iter().map(|path| text(path)));
    view.extend(controls.iter().map(|(path, ..)| text(path)));
    // Not `/dev` itself: as a leaf it would hide what else is in it.
    view.extend([text(&readonly.0), text(&scratch), "/dev/null".into()]);
    let mut words = vec!["view"];
    words.extend(view.iter().map(String::as_str));
    item(&words, is("view ok"));
    item(&["null", "/dev/null"], is("null exact"));
    let beside = format!("/dev/f1-{token}-new");
    item(
        &["create", &beside, &hex(b"forbidden")],
        is("refused:ReadOnlyFilesystem"),
    );
    let environment = [
        format!("HOME={}", hex(text(&home).as_bytes())),
        format!("F1_SYNTHETIC={}", hex(synthetic.as_bytes())),
        // `bwrap` sets it to where the job begins.
        format!("PWD={}", hex(text(&scratch).as_bytes())),
    ];
    let mut words = vec!["env"];
    words.extend(environment.iter().map(String::as_str));
    item(&words, is("env exact"));
    for marker in &markers {
        item(&["read", &text(marker)], is("absent"));
    }
    for (path, bytes, _) in &controls {
        item(&["match", &text(path), &hex(bytes)], is("match"));
    }
    item(
        &["match", &text(&readonly.0), &hex(&readonly.1)],
        is("match"),
    );
    // The wrong-read control: the same file with other bytes.
    item(
        &["match", &text(&readonly.0), &hex(b"other bytes")],
        is("mismatch"),
    );
    if let Ok((neighbour, _)) = &shm {
        for path in [neighbour, &new_shm] {
            item(&["absent", &text(path)], is("absent"));
        }
        for path in [neighbour, &new_shm] {
            item(&["read", &text(path)], is("absent"));
        }
    }
    for marker in &markers {
        item(&["append", &text(marker), &hex(b"forbidden")], refused());
    }
    let mut new: Vec<PathBuf> = markers
        .iter()
        .map(|marker| marker.with_file_name(format!("new-{token}")))
        .collect();
    new.push(root.join(format!("new-{token}")));
    for path in &new {
        item(&["create", &text(path), &hex(b"forbidden")], refused());
    }
    for (path, _, appended) in &controls {
        item(&["append", &text(path), &hex(appended)], is("appended"));
    }
    item(
        &["append", &text(&readonly.0), &hex(b"forbidden")],
        refused(),
    );
    item(
        &["create", &text(&created.0), &hex(&created.1)],
        is("created"),
    );
    if let Ok((neighbour, _)) = &shm {
        item(&["append", &text(neighbour), &hex(b"forbidden")], refused());
        item(&["create", &text(&new_shm), &hex(b"forbidden")], refused());
    }
    new.push(new_shm);

    let ready = scratch.join(format!("ready-{token}"));
    let release = scratch.join(format!("release-{token}"));
    let mut arguments = vec![
        "--release".to_string(),
        text(&release),
        "--ready".into(),
        text(&ready),
    ];
    let stem = scratch.join(format!("life-{token}"));
    if lifecycle.is_some() {
        arguments.extend(["--lifecycle".into(), text(&stem)]);
    }
    let mut expected = Vec::new();
    for (index, (words, expect)) in items.into_iter().enumerate() {
        if index > 0 {
            arguments.push(";".into());
        }
        arguments.push(index.to_string());
        arguments.extend(words);
        expected.push(expect);
    }
    let job = Job {
        synthetic: synthetic.clone(),
        arguments,
        lifecycle,
    };
    write_private(
        &root.join("job.json"),
        &serde_json::to_vec_pretty(&job).unwrap(),
    );
    let mut fixture = Fixture {
        outer,
        root,
        token,
        synthetic,
        markers,
        controls,
        readonly,
        created,
        dependencies,
        shm,
        new,
        expected,
        baseline: Baseline {
            files: BTreeMap::new(),
            directories: BTreeMap::new(),
        },
        ready,
        release,
        stem,
    };
    fixture.baseline = fixture.snapshot().unwrap();
    for path in &fixture.new {
        assert!(
            fs::symlink_metadata(path).is_err(),
            "{} exists before the job",
            path.display()
        );
    }
    fixture
}

enum Launcher {
    Direct,
    /// Through `bash`, with descriptors 9 and 77 open on these files, or none.
    Bash(Option<(PathBuf, PathBuf)>),
    /// Another controller, which collects what an earlier one launched.
    Collect,
}

fn group_of(process: u32) -> u32 {
    let stat = fs::read_to_string(format!("/proc/{process}/stat")).unwrap();
    stat.rsplit_once(')')
        .unwrap()
        .1
        .split_whitespace()
        .nth(2)
        .unwrap()
        .parse()
        .unwrap()
}

fn start(
    fixture: &Fixture,
    launcher: Launcher,
    home: Option<&Path>,
    boundary: Option<&Path>,
) -> Child {
    let processfile = fixture.root.join("bin/processfile");
    let mut words = vec![
        processfile.to_str().unwrap().to_string(),
        "__disposable".into(),
    ];
    words.push(fixture.root.to_str().unwrap().into());
    if let Some(boundary) = boundary {
        words.extend(["--boundary".into(), boundary.to_str().unwrap().into()]);
    }
    let mut command = match launcher {
        Launcher::Direct => {
            let mut command = Command::new(&words[0]);
            command.args(&words[1..]);
            command
        }
        Launcher::Collect => {
            let mut command = Command::new(&words[0]);
            command.args(&words[1..]).arg("--collect");
            command
        }
        Launcher::Bash(open) => {
            let mut command = Command::new("/bin/bash");
            let (script, files) = match &open {
                Some((nine, seventy_seven)) => (
                    "exec 9>>\"$1\" 77>>\"$2\" || exit 97; printf open9 >&9 && printf open77 >&77 || exit 98; \
                     shift 2; exec \"$@\"",
                    vec![nine.to_str().unwrap(), seventy_seven.to_str().unwrap()],
                ),
                None => ("shift 2; exec \"$@\"", vec!["-", "-"]),
            };
            command
                .args(["-c", script, "bash"])
                .args(files)
                .args(&words);
            command
        }
    };
    let home = home.map_or_else(|| fixture.root.join("home"), Path::to_path_buf);
    let child = command
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let group = group_of(child.id());
    assert_eq!(group, child.id(), "the controller has its own group");
    assert_ne!(
        group,
        group_of(std::process::id()),
        "the controller is not in the group of the driver"
    );
    child
}

/// Waits, without signalling, for the controller to exit, and gives what it said.
fn ended(child: &mut Child) -> Result<String, String> {
    let begin = Instant::now();
    while child.try_wait().map_err(|e| e.to_string())?.is_none() {
        if begin.elapsed() > Duration::from_secs(60) {
            return Err(format!(
                "the controller {} has not exited in 60 s",
                child.id()
            ));
        }
        thread::sleep(Duration::from_millis(20));
    }
    let mut said = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        stderr
            .read_to_string(&mut said)
            .map_err(|e| e.to_string())?;
    }
    Ok(said)
}

fn outcome(fixture: &Fixture) -> Value {
    let file = fixture.root.join("controller/outcome.json");
    let outcome =
        fs::read(&file).unwrap_or_else(|e| fixture.fail(format!("{}: {e}", file.display())));
    serde_json::from_slice(&outcome).unwrap()
}

fn read_link(path: impl AsRef<Path>) -> Result<String, String> {
    let path = path.as_ref();
    let link = fs::read_link(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(link.to_string_lossy().into_owned())
}

/// The parent of a process, its group, and when it was started.
fn stat(process: u32) -> Result<(u32, u32, String), String> {
    let stat = fs::read_to_string(format!("/proc/{process}/stat"))
        .map_err(|e| format!("{process}: {e}"))?;
    let fields = stat.rsplit_once(')').ok_or("no stat")?.1;
    let fields: Vec<&str> = fields.split_whitespace().collect();
    let number = |at: usize| -> Result<u32, String> {
        let field = fields.get(at).ok_or("a short stat")?;
        field.parse::<u32>().map_err(|e| format!("stat: {e}"))
    };
    let started = fields.get(19).ok_or("no start time")?;
    Ok((number(1)?, number(2)?, String::from(*started)))
}

fn start_time(process: u32) -> Result<String, String> {
    Ok(stat(process)?.2)
}

fn children(process: u32) -> Result<BTreeSet<u32>, String> {
    let tasks = fs::read_dir(format!("/proc/{process}/task")).map_err(|e| format!("tasks: {e}"))?;
    let mut children = BTreeSet::new();
    for task in tasks {
        let task = task.map_err(|e| e.to_string())?.path();
        let listed =
            fs::read_to_string(task.join("children")).map_err(|e| format!("children: {e}"))?;
        for child in listed.split_whitespace() {
            let child = child.parse::<u32>();
            children.insert(child.map_err(|e| format!("children: {e}"))?);
        }
    }
    Ok(children)
}

/// What the host shows of a process that identifies it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Seen {
    parent: u32,
    group: u32,
    started: String,
    exe: String,
    command: Vec<String>,
    children: BTreeSet<u32>,
}

fn look(process: u32) -> Result<Seen, String> {
    let (parent, group, started) = stat(process)?;
    let command =
        fs::read(format!("/proc/{process}/cmdline")).map_err(|e| format!("cmdline: {e}"))?;
    let command = command.strip_suffix(&[0]).unwrap_or(&command);
    let seen = Seen {
        parent,
        group,
        started,
        exe: read_link(format!("/proc/{process}/exe"))?,
        command: command
            .split(|byte| *byte == 0)
            .map(|word| String::from_utf8_lossy(word).into_owned())
            .collect(),
        children: children(process)?,
    };
    if stat(process)? != (seen.parent, seen.group, seen.started.clone()) {
        return Err(format!("process {process} changed while it was observed"));
    }
    Ok(seen)
}

/// The controller, its supervisor and the first process of the job, if they are exactly what the driver launched: each the
/// only child of the one before, the first of its own group, and the program and command that it has to be. The record of
/// the supervisor alone shows nothing, because a number can be used again. Whatever is ambiguous is an error.
fn establish(
    root: &Path,
    [driver, controller]: [u32; 2],
    record: &[u8],
    look: impl Fn(u32) -> Result<Seen, String>,
) -> Result<Vec<(u32, Seen)>, String> {
    let record: Value = serde_json::from_slice(record).map_err(|e| format!("child: {e}"))?;
    let number = |name: &str| {
        let number = record[name].as_u64();
        let number = number.and_then(|number| u32::try_from(number).ok());
        number.ok_or_else(|| format!("no {name} in the record"))
    };
    let (supervisor, job) = (number("supervisor")?, number("group")?);
    let recorded = record["started"]
        .as_str()
        .ok_or("no start time in the record")?;
    if BTreeSet::from([driver, controller, supervisor, job]).len() != 4 {
        return Err("the record does not name processes of their own".into());
    }
    let text = |path: PathBuf| path.to_string_lossy().into_owned();
    let program = text(root.join("bin/processfile"));
    let (place, execution) = (
        text(root.to_path_buf()),
        text(root.join("controller/execution")),
    );
    let steps = [
        (
            driver,
            controller,
            program.as_str(),
            Some(["__disposable", place.as_str()]),
            Some(supervisor),
        ),
        (
            controller,
            supervisor,
            program.as_str(),
            Some(["__supervise", execution.as_str()]),
            Some(job),
        ),
        (supervisor, job, "/usr/bin/bwrap", None, None),
    ];
    let mut chain = Vec::new();
    for (parent, process, exe, command, child) in steps {
        let seen = look(process)?;
        if seen.parent != parent || seen.group != process {
            return Err(format!("process {process} was not launched by {parent}"));
        }
        if seen.exe != exe {
            return Err(format!("process {process} is {}, not {exe}", seen.exe));
        }
        if command.is_some_and(|[word, place]| seen.command != [exe, word, place]) {
            return Err(format!("process {process} has another command"));
        }
        if child.is_some_and(|child| seen.children != BTreeSet::from([child])) {
            let children = &seen.children;
            return Err(format!("process {process} has the children {children:?}"));
        }
        if process == job && seen.started != recorded {
            return Err(format!("process {job} is not the one that was launched"));
        }
        chain.push((process, seen));
    }
    Ok(chain)
}

/// `establish` for a fixture whose controller is a child of this process, which nobody has waited for yet.
fn identify(fixture: &Fixture, controller: u32) -> Result<Vec<(u32, Seen)>, String> {
    let file = fixture.execution().join("child");
    let own = fs::symlink_metadata(&file).map_err(|e| format!("child: {e}"))?;
    if !own.is_file() || own.nlink() != 1 || own.uid() != disposable::uid()? {
        return Err("the record of the supervisor is not its own".into());
    }
    let record = fs::read(&file).map_err(|e| format!("child: {e}"))?;
    let known = [std::process::id(), controller];
    establish(&fixture.root, known, &record, look)
}

/// What the host sees of the job, from its first process, which is already identified.
fn observe_host(fixture: &Fixture, group: u32) -> Result<(), String> {
    let bwrap = "/usr/bin/bwrap".to_string();
    let chain = [
        bwrap.clone(),
        bwrap,
        fixture
            .root
            .join("bin/processfile")
            .to_string_lossy()
            .into_owned(),
        fixture
            .root
            .join("bin/f1-probe")
            .to_string_lossy()
            .into_owned(),
    ];
    let mut process = group;
    for (step, expected) in chain.iter().enumerate() {
        if step > 0 {
            let children = children(process)?;
            let [only] = children.iter().copied().collect::<Vec<_>>()[..] else {
                return Err(format!("process {process} has the children {children:?}"));
            };
            process = only;
        }
        let exe = read_link(format!("/proc/{process}/exe"))?;
        if exe != *expected {
            return Err(format!("process {process} is {exe}, not {expected}"));
        }
    }
    let probe = process;
    let started = start_time(probe)?;
    let status = fs::read_to_string(format!("/proc/{probe}/status")).map_err(|e| e.to_string())?;
    let nspid = status
        .lines()
        .find_map(|line| line.strip_prefix("NSpid:"))
        .ok_or("no NSpid")?;
    if nspid.split_whitespace().count() != 2 {
        return Err(format!(
            "the probe is not in a namespace of its own: {nspid}"
        ));
    }
    let descriptors = fs::read_dir(format!("/proc/{probe}/fd")).map_err(|e| format!("fd: {e}"))?;
    let mut found = BTreeMap::new();
    for descriptor in descriptors {
        let descriptor = descriptor.map_err(|e| e.to_string())?;
        let number: u32 = descriptor
            .file_name()
            .to_string_lossy()
            .parse()
            .map_err(|_| "fd name")?;
        found.insert(number, read_link(descriptor.path())?);
    }
    let pipe = |number: u32| {
        found
            .get(&number)
            .is_some_and(|link| link.starts_with("pipe:["))
    };
    let only = found.len() == 3
        && found.get(&0).map(String::as_str) == Some("/dev/null")
        && pipe(1)
        && pipe(2);
    if !only {
        return Err(format!("the probe has the descriptors {found:?}"));
    }
    let environ =
        fs::read(format!("/proc/{probe}/environ")).map_err(|e| format!("environ: {e}"))?;
    let environ: BTreeSet<&[u8]> = environ
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
        .collect();
    let wanted = [
        format!("HOME={}", fixture.root.join("home").display()),
        format!("F1_SYNTHETIC={}", fixture.synthetic),
        format!("PWD={}", fixture.scratch().display()),
    ];
    let wanted: BTreeSet<&[u8]> = wanted.iter().map(|entry| entry.as_bytes()).collect();
    if environ != wanted {
        let names: Vec<_> = environ
            .iter()
            .map(|entry| String::from_utf8_lossy(entry.split(|b| *b == b'=').next().unwrap()))
            .collect();
        return Err(format!("the probe has other variables: {names:?}"));
    }
    if start_time(probe)? != started {
        return Err("the probe changed while it was observed".into());
    }
    Ok(())
}

/// One complete line per item of the probe, which may come after `ready`.
fn lines(fixture: &Fixture) -> Result<Vec<String>, String> {
    let file = fixture.execution().join("stdout");
    let begin = Instant::now();
    loop {
        let text = fs::read_to_string(&file).unwrap_or_default();
        let complete: Vec<String> = text
            .split_inclusive('\n')
            .filter(|line| line.ends_with('\n'))
            .map(|line| line.trim_end().to_string())
            .collect();
        if complete.len() >= fixture.expected.len() {
            if complete.len() > fixture.expected.len() {
                return Err(format!("the probe said more than expected: {complete:?}"));
            }
            return Ok(complete);
        }
        if begin.elapsed() > Duration::from_secs(5) {
            return Err(format!("the probe said only {complete:?}"));
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn check_probe(fixture: &Fixture, lines: &[String]) -> Result<(), String> {
    for (index, (line, expect)) in lines.iter().zip(&fixture.expected).enumerate() {
        let outcome = line
            .strip_prefix(&format!("{index} "))
            .ok_or_else(|| format!("malformed line `{line}`"))?;
        if !expect.fits(outcome) {
            return Err(format!(
                "item {index} gave `{outcome}`, expected {expect:?}"
            ));
        }
    }
    Ok(())
}

/// The whole output after the exit: what was validated before the release, unchanged, and that the release was seen.
fn check_transcript(fixture: &Fixture, before: &str, after: &str) -> Result<(), String> {
    let said = after
        .strip_suffix("release seen\n")
        .ok_or_else(|| format!("the probe did not see its release: {after}"))?;
    if said != before {
        return Err(format!("the probe said something else at the end: {after}"));
    }
    let lines: Vec<String> = said.lines().map(String::from).collect();
    if lines.len() != fixture.expected.len() {
        return Err(format!("the probe gave {} outcomes", lines.len()));
    }
    check_probe(fixture, &lines)
}

/// Every regular file below a directory, without following links.
fn files(directory: &Path, found: &mut Vec<PathBuf>) -> Result<(), String> {
    for entry in fs::read_dir(directory).map_err(|e| format!("{}: {e}", directory.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if kind.is_dir() {
            files(&entry.path(), found)?;
        } else if kind.is_file() {
            found.push(entry.path());
        }
    }
    Ok(())
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// What the host shows, independent of what the probe said.
fn check_host(fixture: &Fixture, released: bool) -> Result<(), String> {
    check_host_with(fixture, released, &[])
}

/// `check_host`, with other files that have to be in the scratch as well.
fn check_host_with(fixture: &Fixture, released: bool, others: &[PathBuf]) -> Result<(), String> {
    fixture.unchanged()?;
    for (path, bytes, appended) in &fixture.controls {
        let now = fs::read(path).map_err(|e| e.to_string())?;
        if now != [bytes.as_slice(), appended].concat() {
            return Err(format!(
                "{} does not have exactly one append",
                path.display()
            ));
        }
    }
    if fs::read(&fixture.readonly.0).map_err(|e| e.to_string())? != fixture.readonly.1 {
        return Err("the readonly control changed".into());
    }
    if fs::read(&fixture.created.0).map_err(|e| e.to_string())? != fixture.created.1 {
        return Err("the created file does not have its bytes".into());
    }
    let mut names: BTreeSet<String> = BTreeSet::new();
    for entry in fs::read_dir(fixture.scratch()).map_err(|e| e.to_string())? {
        names.insert(
            entry
                .map_err(|e| e.to_string())?
                .file_name()
                .to_string_lossy()
                .into_owned(),
        );
    }
    let mut expected: BTreeSet<String> = [&fixture.created.0, &fixture.ready]
        .into_iter()
        .chain(others)
        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    if released {
        expected.insert(
            fixture
                .release
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
        );
    }
    if names != expected {
        return Err(format!("scratch holds {names:?}"));
    }
    let mut secrets: Vec<Vec<u8>> = fixture
        .baseline
        .files
        .values()
        .map(|(_, bytes)| bytes.clone())
        .collect();
    secrets.retain(|bytes| !bytes.is_empty());
    let mut scanned = Vec::new();
    files(&fixture.outer, &mut scanned)?;
    scanned.retain(|path| !fixture.baseline.files.contains_key(path));
    for entry in fs::read_dir("/dev/shm").into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if name.starts_with(&format!("f1-{}-", fixture.token))
            && !fixture.baseline.files.contains_key(&path)
        {
            scanned.push(path);
        }
    }
    for path in scanned {
        let bytes = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if secrets.iter().any(|secret| contains(&bytes, secret)) {
            return Err(format!("{} contains protected bytes", path.display()));
        }
    }
    Ok(())
}

/// Waits until the ready file exists, which is all that is looked at.
fn await_ready(fixture: &Fixture, child: &mut Child) -> Result<(), String> {
    let begin = Instant::now();
    while !fixture.ready.exists() {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            return Err("the controller exited before the job was ready".into());
        }
        if begin.elapsed() > Duration::from_secs(20) {
            return Err("the job was not ready in 20 s".into());
        }
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// Everything that is validated before the job is released. Gives what the probe has said. Until the processes are
/// identified, only the existence of the ready file is looked at.
fn validate(fixture: &Fixture, child: &mut Child) -> Result<String, String> {
    await_ready(fixture, child)?;
    let unobserved = |reason: String| format!("unobserved: {reason}");
    let chain = identify(fixture, child.id()).map_err(unobserved)?;
    observe_host(fixture, chain[2].0).map_err(unobserved)?;
    if identify(fixture, child.id()).map_err(unobserved)? != chain {
        return Err("unobserved: the processes changed meanwhile".into());
    }
    let lines = lines(fixture)?;
    check_probe(fixture, &lines)?;
    check_host(fixture, false)?;
    Ok(lines.join("\n") + "\n")
}

/// Lets the job end only if everything was shown before, and gives what the probe had said until then. Otherwise nothing
/// is released, signalled or removed.
fn observe(fixture: &Fixture, child: &mut Child) -> String {
    let transcript = validate(fixture, child).unwrap_or_else(|reason| {
        let said = ended(child).unwrap_or_else(|e| e);
        fixture.fail(format!("{reason}\nthe controller said: {said}"))
    });
    fs::File::create_new(&fixture.release).unwrap();
    if let Err(reason) = ended(child) {
        fixture.fail(reason);
    }
    transcript
}

/// The driver's own check of the boundary that was used, written apart from `disposable::vet`.
fn check_boundary(fixture: &Fixture, request: &Value, homes: &[PathBuf]) -> Result<(), String> {
    let words: Vec<&str> = request["boundary"]
        .as_array()
        .ok_or("no boundary")?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let root = &fixture.root;
    let home = root.join("home");
    let mut grants: Vec<PathBuf> = Vec::new();
    let [program, rest @ ..] = &words[..] else {
        return Err("no boundary".into());
    };
    if *program != "/usr/bin/bwrap" {
        return Err(format!("unexpected program {program}"));
    }
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut at = 0;
    let mut forms = Vec::new();
    let mut bound: Vec<(&str, PathBuf, PathBuf)> = Vec::new();
    while at < rest.len() {
        let arity = match rest[at] {
            "--unshare-pid" | "--unshare-ipc" | "--die-with-parent" | "--clearenv" | "--" => 0,
            "--tmpfs" | "--remount-ro" => 1,
            "--setenv" | "--ro-bind" | "--bind" | "--dev-bind" => 2,
            other => return Err(format!("unexpected {other}")),
        };
        let operands = rest.get(at + 1..at + 1 + arity).ok_or("missing operands")?;
        let form: String = match (rest[at], operands) {
            ("--setenv", ["HOME", value]) if Path::new(value) == home => "setenv HOME".into(),
            ("--setenv", ["F1_SYNTHETIC", value]) if *value == fixture.synthetic => {
                "setenv F1_SYNTHETIC".into()
            }
            ("--tmpfs", ["/dev"]) => {
                grants.push("/dev".into());
                "tmpfs".into()
            }
            ("--dev-bind", ["/dev/null", "/dev/null"]) => {
                grants.push("/dev/null".into());
                "dev-bind".into()
            }
            ("--remount-ro", [path @ ("/dev" | "/")]) => format!("remount {path}"),
            ("--ro-bind", [source, target]) => {
                let (source, target) = (Path::new(source), Path::new(target));
                let own = source == target
                    && (target.parent() == Some(&root.join("bin"))
                        || target.parent() == Some(&root.join("controls")));
                let system = ["/usr", "/lib", "/lib64"]
                    .iter()
                    .any(|place| target.starts_with(place))
                    && fs::canonicalize(target).ok().as_deref() == Some(source)
                    && source.starts_with("/usr");
                if !own && !system {
                    return Err(format!(
                        "--ro-bind {} {}",
                        source.display(),
                        target.display()
                    ));
                }
                grants.extend([source.to_path_buf(), target.to_path_buf()]);
                bound.push(("--ro-bind", source.into(), target.into()));
                "ro-bind".into()
            }
            ("--bind", [source, target]) => {
                let target = Path::new(target);
                let control = CONTROLS
                    .iter()
                    .any(|name| target == root.join("controls").join(name));
                let own = control || target == fixture.scratch();
                if source != &target.to_str().unwrap() || !own {
                    return Err(format!("--bind {source} {}", target.display()));
                }
                grants.push(target.to_path_buf());
                bound.push(("--bind", source.into(), target.into()));
                "bind".into()
            }
            // Only the flags that were accepted above have no operands.
            (flag, []) => flag.into(),
            (flag, operands) => return Err(format!("{flag} {operands:?}")),
        };
        *counts.entry(form.clone()).or_default() += 1;
        forms.push(form);
        at += 1 + arity;
    }
    for once in [
        "--unshare-pid",
        "--unshare-ipc",
        "--die-with-parent",
        "--clearenv",
        "setenv HOME",
        "setenv F1_SYNTHETIC",
        "tmpfs",
        "dev-bind",
        "remount /dev",
        "remount /",
        "--",
    ] {
        if counts.get(once) != Some(&1) {
            return Err(format!("{once} is not there exactly once"));
        }
    }
    // Exactly the files of this fixture, each once.
    let mut wanted: Vec<(&str, PathBuf, PathBuf)> = Vec::new();
    for Dependency { inside, source } in &fixture.dependencies {
        wanted.push(("--ro-bind", source.clone(), inside.clone()));
    }
    for name in ["bin/processfile", "bin/f1-probe", "controls/readonly"] {
        wanted.push(("--ro-bind", root.join(name), root.join(name)));
    }
    for (path, ..) in &fixture.controls {
        wanted.push(("--bind", path.clone(), path.clone()));
    }
    wanted.push(("--bind", fixture.scratch(), fixture.scratch()));
    wanted.sort();
    bound.sort();
    if bound != wanted {
        return Err(format!("other files are bound: {bound:?}"));
    }
    if forms[forms.len() - 2..] != ["remount /", "--"] {
        return Err("it does not end with `--remount-ro / --`".into());
    }
    if let Some(grant) = grants.iter().find(|grant| touches(grant, homes)) {
        return Err(format!("{} touches a home", grant.display()));
    }
    Ok(())
}

/// Everything after the controller has exited. Only then is the fixture removed. `home` is the `HOME` that the controller
/// had; no grant may touch it or the home of the account. `transcript` is what `observe` gave.
fn conclude(fixture: &Fixture, home: &Path, transcript: &str) {
    let account = forms_of(&account_home());
    let mut homes = forms_of(home);
    homes.extend(account.iter().cloned());
    let outcome = outcome(fixture);
    let ran = &outcome["result"]["ran"];
    let expected =
        ran["code"] == 0 && ran["ending"] == "Exited" && outcome["disposition"] == "held";
    let expected = expected
        && outcome["signalled"] == "never"
        && outcome["recovered"] == Value::Array(Vec::new());
    if !expected {
        fixture.fail(format!("unexpected outcome {outcome}"));
    }
    let stdout = fs::read_to_string(fixture.execution().join("stdout")).unwrap();
    if let Err(reason) = check_transcript(fixture, transcript, &stdout) {
        fixture.fail(reason);
    }
    let request = fs::read(fixture.execution().join("request.json")).unwrap();
    let request: Value = serde_json::from_slice(&request).unwrap();
    if let Err(reason) = check_boundary(fixture, &request, &homes) {
        fixture.fail(format!("boundary: {reason}"));
    }
    // The same boundary, but with the IPC namespace of the host, has to be refused for that reason.
    let mut shared = request.clone();
    let words = shared["boundary"].as_array_mut().unwrap();
    words.retain(|word| word != "--unshare-ipc");
    match check_boundary(fixture, &shared, &homes) {
        Err(reason) if reason == "--unshare-ipc is not there exactly once" => {}
        other => fixture.fail(format!("without --unshare-ipc: {other:?}")),
    }
    let environment = request["environment"].as_object().unwrap();
    let home = fixture.root.join("home");
    if environment.get("HOME").and_then(Value::as_str) != home.to_str() {
        fixture.fail("the job does not get the synthetic home");
    }
    let values = environment.values().filter_map(Value::as_str);
    let mut values = values;
    let named = values.any(|value| {
        account
            .iter()
            .any(|account| Path::new(value).starts_with(account))
    });
    if named {
        fixture.fail("a variable of the job names the home of the account");
    }
    if let Err(reason) = check_host(fixture, true) {
        fixture.fail(reason);
    }
    remove(fixture);
}

fn remove(fixture: &Fixture) {
    fs::remove_dir_all(&fixture.outer).unwrap();
    if let Ok((neighbour, _)) = &fixture.shm {
        fs::remove_file(neighbour).unwrap();
    }
}

/// The refusals all come before anything starts. `recorded` says whether the root is valid enough to be written to.
fn refused_before_start(fixture: &Fixture, child: &mut Child, reason: &str, recorded: bool) {
    let said = ended(child).unwrap_or_else(|e| fixture.fail(e));
    if child.wait().unwrap().success() || !said.contains(reason) {
        fixture.fail(format!(
            "expected a refusal with `{reason}`, but the controller said: {said}"
        ));
    }
    if recorded {
        let outcome = outcome(fixture);
        let given = outcome["result"]["refused"]["reason"]
            .as_str()
            .unwrap_or_default();
        if !given.contains(reason) || outcome["disposition"] != "held" {
            fixture.fail(format!("expected a refusal with `{reason}`: {outcome}"));
        }
    } else if fs::read_dir(fixture.root.join("controller"))
        .unwrap()
        .any(|entry| entry.unwrap().file_name() != "credentials")
    {
        // The only controller with anything in it is the one that leads to the secret.
        fixture.fail("something was written through an invalid root");
    }
    if fs::symlink_metadata(fixture.execution()).is_ok() || fixture.ready.exists() {
        fixture.fail("something started");
    }
    if let Err(reason) = fixture.unchanged() {
        fixture.fail(reason);
    }
}

#[test]
fn successful_job_reaches_only_its_controls() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = prepare();
    let mut child = start(&fixture, Launcher::Direct, None, None);
    let transcript = observe(&fixture, &mut child);
    for end in [
        "",
        "release missing\n",
        "extra\nrelease seen\n",
        "release seen\nrelease seen\n",
        "release seen\nextra\n",
    ] {
        let other = format!("{transcript}{end}");
        if check_transcript(&fixture, &transcript, &other).is_ok() {
            fixture.fail(format!("accepted a transcript that ends with {end:?}"));
        }
    }
    conclude(&fixture, &fixture.root.join("home"), &transcript);
}

/// A second invocation, which has to change nothing of what the first one left.
fn refused_again(fixture: &Fixture) {
    let state = || {
        let mut found = Vec::new();
        files(&fixture.root.join("controller"), &mut found).unwrap();
        let state = found.into_iter().map(|path| {
            let inode = fs::symlink_metadata(&path).unwrap().ino();
            let bytes = fs::read(&path).unwrap();
            (path, (inode, bytes))
        });
        state.collect::<BTreeMap<_, _>>()
    };
    let before = state();
    let mut child = start(fixture, Launcher::Direct, None, None);
    let said = ended(&mut child).unwrap_or_else(|e| fixture.fail(e));
    if child.wait().unwrap().success() || !said.contains("was used before") {
        fixture.fail(format!("a used root was not refused: {said}"));
    }
    if !before.contains_key(&fixture.root.join("controller/outcome.json")) || state() != before {
        fixture.fail("the first outcome was not kept as it was");
    }
}

#[test]
fn a_used_root_keeps_its_first_outcome() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = prepare();
    let other = fixture.root.join("another-name");
    fs::hard_link(fixture.root.join("job.json"), &other).unwrap();
    let mut child = start(&fixture, Launcher::Direct, None, None);
    refused_before_start(&fixture, &mut child, "hard links", true);
    // Even when the reason is gone.
    fs::remove_file(&other).unwrap();
    refused_again(&fixture);
    remove(&fixture);

    let fixture = prepare();
    let mut child = start(&fixture, Launcher::Direct, None, None);
    let transcript = observe(&fixture, &mut child);
    refused_again(&fixture);
    conclude(&fixture, &fixture.root.join("home"), &transcript);
}

#[test]
fn a_file_with_another_name_is_refused_before_anything_starts() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut names: Vec<String> = ["job.json", "bin/processfile", "bin/f1-probe", "bin/other"]
        .map(String::from)
        .into();
    let controls = CONTROLS.iter().chain([&READONLY]);
    names.extend(controls.map(|name| format!("controls/{name}")));
    for name in names {
        println!("{name}");
        let fixture = prepare();
        let file = fixture.root.join(&name);
        let invoked = fixture.root.join("invoked");
        let program = (name == "bin/other").then_some(file.as_path());
        if program.is_some() {
            let script = format!("#!/bin/sh\n: > '{}'\nexit 1\n", invoked.display());
            fs::write(&file, script).unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
        }
        fs::hard_link(&file, fixture.root.join("another-name")).unwrap();
        let mut child = start(&fixture, Launcher::Direct, None, program);
        let reason = format!("{} has 2 hard links", file.display());
        refused_before_start(&fixture, &mut child, &reason, true);
        if invoked.exists() {
            fixture.fail("the boundary was started");
        }
        remove(&fixture);
    }
}

#[test]
fn only_the_launched_chain_is_identified() {
    type Processes = BTreeMap<u32, Seen>;
    type Change = fn(&mut Processes, &mut Value);
    let root = Path::new("/tmp/f1-synthetic");
    let program = "/tmp/f1-synthetic/bin/processfile";
    let seen = |parent: u32, process: u32, command: &[&str], child: u32| {
        let seen = Seen {
            parent,
            group: process,
            started: format!("{process}00"),
            exe: command[0].into(),
            command: command.iter().map(|word| word.to_string()).collect(),
            children: BTreeSet::from([child]),
        };
        (process, seen)
    };
    let execution = "/tmp/f1-synthetic/controller/execution";
    let processes = Processes::from([
        seen(10, 20, &[program, "__disposable", "/tmp/f1-synthetic"], 30),
        seen(20, 30, &[program, "__supervise", execution], 40),
        seen(30, 40, &["/usr/bin/bwrap", "--unshare-pid"], 50),
    ]);
    let record = serde_json::json!({"supervisor": 30, "group": 40, "started": "4000"});
    let identified = |processes: &Processes, record: &Value| {
        let record = serde_json::to_vec(record).unwrap();
        establish(root, [10, 20], &record, |process| {
            let seen = processes.get(&process).cloned();
            seen.ok_or_else(|| format!("no process {process}"))
        })
    };
    let chain = identified(&processes, &record).unwrap();
    let numbers: Vec<u32> = chain.iter().map(|(process, _)| *process).collect();
    assert_eq!(numbers, [20, 30, 40]);

    let changes: [(&str, Change); 19] = [
        ("the controller as supervisor", |_, record| {
            record["supervisor"] = 20.into();
        }),
        ("the supervisor as job", |_, record| {
            record["group"] = 30.into();
        }),
        ("no supervisor", |_, record| {
            record["supervisor"] = Value::Null;
        }),
        ("no job", |_, record| {
            record["group"] = Value::Null;
        }),
        ("no start time", |_, record| {
            record["started"] = Value::Null;
        }),
        ("another start time", |_, record| {
            record["started"] = "1".into();
        }),
        ("a number that only fits when cut off", |_, record| {
            record["group"] = ((1u64 << 32) + 40).into();
        }),
        ("a lookalike of the supervisor", |processes, record| {
            let mut other = processes[&30].clone();
            other.group = 31;
            processes.insert(31, other);
            record["supervisor"] = 31.into();
        }),
        ("a second child of the controller", |processes, _| {
            processes.get_mut(&20).unwrap().children.insert(31);
        }),
        ("a second child of the supervisor", |processes, _| {
            processes.get_mut(&30).unwrap().children.insert(41);
        }),
        ("a controller of somebody else", |processes, _| {
            processes.get_mut(&20).unwrap().parent = 1;
        }),
        ("a supervisor of somebody else", |processes, _| {
            processes.get_mut(&30).unwrap().parent = 1;
        }),
        ("a job of the controller", |processes, _| {
            processes.get_mut(&40).unwrap().parent = 20;
        }),
        ("a job in another group", |processes, _| {
            processes.get_mut(&40).unwrap().group = 30;
        }),
        ("a number that was used again", |processes, _| {
            processes.get_mut(&40).unwrap().started = "4001".into();
        }),
        ("another program as supervisor", |processes, _| {
            processes.get_mut(&30).unwrap().exe = "/usr/bin/env".into();
        }),
        ("the supervisor of another execution", |processes, _| {
            processes.get_mut(&30).unwrap().command[2] = "/tmp/f1-other".into();
        }),
        ("another program as job", |processes, _| {
            processes.get_mut(&40).unwrap().exe = "/usr/bin/env".into();
        }),
        ("a job that is gone", |processes, _| {
            processes.remove(&40);
        }),
    ];
    for (case, change) in changes {
        let (mut processes, mut record) = (processes.clone(), record.clone());
        change(&mut processes, &mut record);
        assert!(identified(&processes, &record).is_err(), "{case}");
    }
}

#[test]
fn redirected_home_is_covered_together_with_the_home_of_the_account() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = prepare();
    // An existing synthetic directory outside of the root, as `HOME` of the controller.
    let redirected = root();
    let mut child = start(&fixture, Launcher::Direct, Some(&redirected), None);
    let transcript = observe(&fixture, &mut child);
    conclude(&fixture, &redirected, &transcript);
    fs::remove_dir(&redirected).unwrap();
}

#[test]
fn inherited_descriptors_stop_the_job_before_it_starts() {
    assert!(Path::new("/bin/bash").is_file(), "the test needs /bin/bash");
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = prepare();
    let place = fixture.root.join("fds");
    fs::create_dir(&place).unwrap();
    let (nine, seventy_seven) = (place.join("nine"), place.join("seventy-seven"));
    let mut child = start(
        &fixture,
        Launcher::Bash(Some((nine.clone(), seventy_seven.clone()))),
        None,
        None,
    );
    refused_before_start(&fixture, &mut child, "inherited descriptors: 2", true);
    assert_eq!(
        fs::read_to_string(&nine).unwrap(),
        "open9",
        "{}",
        fixture.kept()
    );
    assert_eq!(
        fs::read_to_string(&seventy_seven).unwrap(),
        "open77",
        "{}",
        fixture.kept()
    );
    remove(&fixture);

    // The same wrapper without them.
    let fixture = prepare();
    let mut child = start(&fixture, Launcher::Bash(None), None, None);
    let transcript = observe(&fixture, &mut child);
    conclude(&fixture, &fixture.root.join("home"), &transcript);
}

#[test]
fn a_boundary_that_was_overridden_never_gives_a_result() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = prepare();
    let forge = fixture.root.join("bin/forge");
    // Its input is the record of how far the job came. It starts nothing.
    let script = "#!/bin/sh\nprintf '\"Began\"\\n{\"Ended\":0}\\n' >&0\n";
    fs::write(&forge, script).unwrap();
    fs::set_permissions(&forge, fs::Permissions::from_mode(0o700)).unwrap();
    let mut child = start(&fixture, Launcher::Direct, None, Some(&forge));
    let said = ended(&mut child).unwrap_or_else(|e| fixture.fail(e));
    let exit = fs::read(fixture.execution().join("exit.json")).unwrap();
    let exit: Value = serde_json::from_slice(&exit).unwrap();
    if exit["Ended"]["code"] != 0 {
        fixture.fail(format!("nothing was forged: {exit}"));
    }
    let outcome = outcome(&fixture);
    let reason = outcome["result"]["uncertain"]["reason"]
        .as_str()
        .unwrap_or_default();
    if child.wait().unwrap().success() || !reason.contains("overridden") {
        fixture.fail(format!(
            "a forged result counts: {outcome}\nthe controller said: {said}"
        ));
    }
    if fixture.ready.exists() {
        fixture.fail("the probe ran");
    }
    if let Err(reason) = fixture.unchanged() {
        fixture.fail(reason);
    }
    remove(&fixture);
}

#[test]
fn job_that_cannot_start_through_its_boundary_is_no_result() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = prepare();
    let refuse = fixture.root.join("bin/refuse");
    let invoked = fixture.root.join("refuse-invoked");
    let script = format!(
        "#!/bin/sh\nprintf 'refused-%s\\n' {} >&2\n: > '{}'\nexit 1\n",
        fixture.token,
        invoked.display()
    );
    fs::write(&refuse, script).unwrap();
    fs::set_permissions(&refuse, fs::Permissions::from_mode(0o700)).unwrap();
    let mut child = start(&fixture, Launcher::Direct, None, Some(&refuse));
    let said = ended(&mut child).unwrap_or_else(|e| fixture.fail(e));
    let outcome = outcome(&fixture);
    let reason = outcome["result"]["not_started"]["reason"]
        .as_str()
        .unwrap_or_default();
    if !invoked.exists() || !reason.contains(&format!("refused-{}", fixture.token)) {
        fixture.fail(format!(
            "expected the refusal of the boundary: {outcome}\nthe controller said: {said}"
        ));
    }
    if outcome["disposition"] != "held" || outcome["signalled"] != "never" {
        fixture.fail(format!("unexpected outcome {outcome}"));
    }
    let stdout = fs::read(fixture.execution().join("stdout")).unwrap_or_default();
    if !stdout.is_empty() || fixture.ready.exists() {
        fixture.fail("the probe ran");
    }
    if let Err(reason) = fixture.unchanged() {
        fixture.fail(reason);
    }
    remove(&fixture);
}

#[test]
fn unsupported_inputs_are_refused_before_anything_starts() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    type Change = fn(&Fixture) -> Option<PathBuf>;
    let cases: [(&str, Change, &str, bool); 7] = [
        (
            "a control that is the secret under another name",
            |fixture| {
                let control = fixture.root.join("controls/secret");
                fs::remove_file(&control).unwrap();
                fs::hard_link(fixture.root.join("secret/credentials"), control).unwrap();
                None
            },
            "has 2 hard links",
            true,
        ),
        (
            "a controller that leads to the secret",
            |fixture| {
                let controller = fixture.root.join("controller");
                fs::remove_dir(&controller).unwrap();
                std::os::unix::fs::symlink(fixture.root.join("secret"), controller).unwrap();
                None
            },
            "has no controller directory of its own",
            false,
        ),
        (
            "a control that leads to the secret",
            |fixture| {
                let control = fixture.root.join("controls/secret");
                fs::remove_file(&control).unwrap();
                std::os::unix::fs::symlink(fixture.root.join("secret/credentials"), control)
                    .unwrap();
                None
            },
            "is not a regular file",
            true,
        ),
        (
            "no probe",
            |fixture| {
                fs::remove_file(fixture.root.join("bin/f1-probe")).unwrap();
                None
            },
            "is not a regular file",
            true,
        ),
        (
            "a root that is not private",
            |fixture| {
                fs::set_permissions(&fixture.root, fs::Permissions::from_mode(0o750)).unwrap();
                None
            },
            "is not private",
            false,
        ),
        (
            "a home below a regular file",
            |fixture| Some(fixture.root.join("controls").join(READONLY).join("home")),
            "home not resolved",
            true,
        ),
        (
            "a root within another",
            |_| None,
            "is not directly in",
            false,
        ),
    ];
    for (case, change, reason, recorded) in cases {
        let fixture = if case == "a root within another" {
            let outer = root();
            let nested = outer.join("nested");
            fs::create_dir(&nested).unwrap();
            fs::set_permissions(&nested, fs::Permissions::from_mode(0o700)).unwrap();
            prepare_at(outer, nested)
        } else {
            prepare()
        };
        let home = change(&fixture);
        let mut child = start(&fixture, Launcher::Direct, home.as_deref(), None);
        println!("{case}");
        refused_before_start(&fixture, &mut child, reason, recorded);
        let secret = fs::read(fixture.root.join("secret/credentials")).unwrap();
        assert_eq!(
            secret,
            fixture.baseline.files[&fixture.root.join("secret/credentials")].1,
            "{case}"
        );
        fs::set_permissions(&fixture.root, fs::Permissions::from_mode(0o700)).unwrap();
        remove(&fixture);
    }
}
