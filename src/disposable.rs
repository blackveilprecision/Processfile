//! A disposable fixture of one job, for F1 (`docs/milestones/2-distributed-execution.md`) only. It exists only with the
//! feature `faults`, and `tests/disposable.rs` is what drives it. Native workers are for Linux only, so everywhere else it
//! refuses before it looks at anything.
//!
//! The job is the fixed probe `f1-probe`, which the real supervisor runs within a boundary whose view of the file system
//! has only the exact files that it needs. There are two kinds of jobs. Without `lifecycle`, the supervisor runs in its
//! observe-only mode: this program itself signals nothing, and ends no job at its limit or for a cancellation. But at the
//! limit the supervisor gives up and exits, and that can end the job, because of `--die-with-parent`. With `lifecycle`, the
//! supervisor enforces both, as it does for the engine, and a later controller can collect the job.
//!
//! What the controller records is an output, never a proof that anything has terminated. The driver establishes that by
//! itself. The disposition is always held, and nothing here is evidence that F1 is accepted, or fit for real use. What is
//! denied is only claimed for the file system. The job shares the network of the host, and with it the abstract Unix
//! sockets there. The probe uses neither, so nothing is tested about them.
//!
//! Whatever cannot be established is refused before anything starts: inherited descriptors, a root that is not exactly
//! the fixed disposable layout, a home that cannot be resolved, a dependency that cannot be listed, and a boundary that
//! `vet` does not accept.

use crate::artifact::Ending;
use crate::boundary::{self, Boundary, real, text};
use crate::git::Failure;
use crate::supervisor::{self, Outcome, Request, Standing};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

/// The positive controls that can be written, one for each protected marker.
pub const CONTROLS: [&str; 5] = ["state", "sibling", "secret", "outside", "home"];
/// The control that can only be read.
pub const READONLY: &str = "readonly";
/// The executables in `bin` that the job needs.
pub const EXECUTABLES: [&str; 2] = ["processfile", "f1-probe"];
/// Where a disposable root has to be: the only temporary directory that is not below a home.
pub const TEMPORARY: &str = "/tmp";
/// How the boundary is set up by default.
pub const PROGRAM: &str = "/usr/bin/bwrap";
/// The file in the root whose existence cancels a job with a lifecycle.
pub const CANCEL: &str = "cancel";
/// The longest limit of a job with a lifecycle, in seconds.
const LONGEST: u32 = 60;

/// What the test driver asks the probe to do, in `root/job.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Job {
    /// The value of the variable `F1_SYNTHETIC`, which is nothing secret.
    pub synthetic: String,
    pub arguments: Vec<String>,
    /// The limit in seconds that the supervisor enforces, as it does a cancellation. Without it, the job is only observed.
    #[serde(default)]
    pub lifecycle: Option<u32>,
}

/// What the controller writes to `root/controller/outcome.json`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Conclusion {
    Refused { reason: String },
    NotStarted { reason: String },
    Ran { code: Option<i32>, ending: Ending },
    Uncertain { reason: String },
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Record {
    pub result: Conclusion,
    pub recovered: Vec<String>,
    pub disposition: String,
    pub termination: String,
    /// What this program itself may have signalled, not what the kernel did when a supervisor exited.
    pub signalled: String,
}

/// A file that the job needs, at the path where it looks for it, and the file there on the host.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Dependency {
    pub inside: PathBuf,
    pub source: PathBuf,
}

/// What the job may see.
#[derive(Clone, Debug)]
pub struct Spec {
    pub executables: Vec<PathBuf>,
    /// Exact files.
    pub readable: Vec<PathBuf>,
    /// Exact files.
    pub writable: Vec<PathBuf>,
    /// The only directory that can be written.
    pub scratch: PathBuf,
    pub environment: BTreeMap<String, String>,
    pub program: PathBuf,
}

/// Native workers are for Linux only. Nothing of a job is prepared, started or collected anywhere else.
pub fn supported(system: &str) -> Result<(), String> {
    match system {
        "linux" => Ok(()),
        other => Err(format!(
            "unsupported platform: native workers are for Linux only, not {other}"
        )),
    }
}

/// The real uid of this process, independent of the environment.
pub fn uid() -> Result<u32, String> {
    let status =
        fs::read_to_string("/proc/self/status").map_err(|e| format!("/proc/self/status: {e}"))?;
    status_uid(&status).ok_or_else(|| "no uid in /proc/self/status".into())
}

/// The real uid in the text of `/proc/<pid>/status`.
pub fn status_uid(status: &str) -> Option<u32> {
    let line = status.lines().find_map(|line| line.strip_prefix("Uid:"))?;
    line.split_whitespace().next()?.parse().ok()
}

/// The home of an entry of `getent passwd`: its sixth field.
pub fn passwd_home(line: &str) -> Option<PathBuf> {
    let fields: Vec<_> = line.trim_end_matches('\n').split(':').collect();
    (fields.len() == 7 && !fields[5].is_empty()).then(|| PathBuf::from(fields[5]))
}

/// Runs a program at a fixed path without any variable, and gives what it printed.
fn fixed(program: &str, arguments: &[&str]) -> Result<String, String> {
    let output = Command::new(program)
        .args(arguments)
        .env_clear()
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        return Err(format!("{program} failed: {}", said.trim()));
    }
    String::from_utf8(output.stdout).map_err(|_| format!("{program} printed no UTF-8"))
}

/// The home of the account, looked up independently of `HOME`.
pub fn account_home() -> Result<PathBuf, String> {
    let uid = uid()?.to_string();
    let home = passwd_home(&fixed("/usr/bin/getent", &["passwd", &uid])?);
    home.ok_or_else(|| "the home of the account cannot be read".into())
}

/// The path without symbolic links. A part that does not exist yet is kept as it is, but every other reason why a path
/// cannot be inspected refuses it. `boundary::real` differs: it never refuses.
pub fn resolve_home(path: &Path) -> Result<PathBuf, String> {
    fn resolve(path: &Path) -> Result<PathBuf, String> {
        if path == Path::new("/") {
            return Ok(path.into());
        }
        match fs::canonicalize(path) {
            Ok(resolved) => Ok(resolved),
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
                    return Err(format!("home not resolved: {}", path.display()));
                };
                Ok(resolve(parent)?.join(name))
            }
            Err(e) => Err(format!(
                "home not resolved: {}: {:?}",
                path.display(),
                e.kind()
            )),
        }
    }
    if !path.is_absolute() || path == Path::new("/") {
        return Err(format!("home not resolved: {} is no home", path.display()));
    }
    match resolve(path)? {
        resolved if resolved == Path::new("/") => {
            Err(format!("home not resolved: {} is `/`", path.display()))
        }
        resolved => Ok(resolved),
    }
}

/// `HOME` and the home of the account, each resolved.
pub fn homes() -> Result<[PathBuf; 2], String> {
    let home = std::env::var_os("HOME").filter(|home| !home.is_empty());
    let home = home.ok_or("`HOME` is not set, so it cannot be protected")?;
    Ok([
        resolve_home(Path::new(&home))?,
        resolve_home(&account_home()?)?,
    ])
}

/// Whether a granted path equals, contains or lies within a home. A path that is not absolute counts as one that does.
pub fn touches(grant: &Path, home: &Path) -> bool {
    !grant.is_absolute()
        || !home.is_absolute()
        || grant.starts_with(home)
        || home.starts_with(grant)
}

/// Absolute, without `.`, `..` or a doubled separator, and not `/`.
fn normal(path: &Path) -> bool {
    let rebuilt: PathBuf = path.components().collect();
    path.is_absolute()
        && path != Path::new("/")
        && rebuilt.as_os_str() == path.as_os_str()
        && path
            .components()
            .all(|part| matches!(part, Component::RootDir | Component::Normal(_)))
}

/// The directories below which the files of the system are.
pub fn allowed() -> Vec<PathBuf> {
    ["/usr", "/lib", "/lib64"].map(PathBuf::from).into()
}

/// A file of the system that the job needs at `inside`.
pub fn dependency(inside: &Path, allowed: &[PathBuf]) -> Result<Dependency, String> {
    let shown = inside.display();
    if !normal(inside) || inside.to_str().is_none() {
        return Err(format!("dependency {shown} is not a normal absolute path"));
    }
    let source = fs::canonicalize(inside).map_err(|e| format!("dependency {shown}: {e}"))?;
    let file = fs::metadata(&source).map_err(|e| format!("dependency {shown}: {e}"))?;
    if !file.is_file() {
        return Err(format!("dependency {shown} is no regular file"));
    }
    let within = |place: &PathBuf| source.starts_with(place) && source != *place;
    if source.to_str().is_none() || !allowed.iter().any(within) {
        return Err(format!(
            "dependency {shown} leads to {}, outside of the system",
            source.display()
        ));
    }
    Ok(Dependency {
        inside: inside.into(),
        source,
    })
}

/// What `ldd` says that the loader needs.
pub fn parse_ldd(output: &str) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    for line in output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        if line == "statically linked" {
            continue;
        }
        if line.contains("not found") || line.contains("not a dynamic executable") {
            return Err(format!("ldd: {line}"));
        }
        let address = |rest: &str| rest.starts_with("(0x") && rest.ends_with(')');
        let path = match line.split_once(" => ") {
            Some((_, rest)) => rest
                .split_once(' ')
                .filter(|(_, rest)| address(rest))
                .map(|(path, _)| path),
            None if line.starts_with("linux-vdso") || line.starts_with("linux-gate") => continue,
            None => line
                .split_once(' ')
                .filter(|(_, rest)| address(rest))
                .map(|(path, _)| path),
        };
        match path.filter(|path| path.starts_with('/')) {
            Some(path) => paths.push(PathBuf::from(path)),
            None => return Err(format!("ldd: cannot read `{line}`")),
        }
    }
    Ok(paths)
}

/// Every file of the system that the executables need, by the path where they look for it.
pub fn dependencies(executables: &[PathBuf]) -> Result<Vec<Dependency>, String> {
    let allowed = allowed();
    let mut found: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    let mut add = |dependency: Dependency| match found.get(&dependency.inside) {
        Some(source) if *source != dependency.source => {
            Err(format!("{} has two sources", dependency.inside.display()))
        }
        _ => {
            found.insert(dependency.inside, dependency.source);
            Ok(())
        }
    };
    for executable in executables {
        let executable = text(executable)?;
        for path in parse_ldd(&fixed("/usr/bin/ldd", &[executable])?)? {
            add(dependency(&path, &allowed)?)?;
        }
    }
    let all = found
        .into_iter()
        .map(|(inside, source)| Dependency { inside, source });
    Ok(all.collect())
}

/// How many descriptors above the standard streams a process has, by the names of its descriptors, of which one is the
/// listing itself.
pub fn inherited<'a>(names: impl IntoIterator<Item = &'a str>) -> usize {
    let numbers = names
        .into_iter()
        .filter_map(|name| name.parse::<u32>().ok());
    numbers
        .filter(|number| *number > 2)
        .count()
        .saturating_sub(1)
}

/// The descriptors that this process got from whoever started it, besides the standard streams.
pub fn descriptors_inherited() -> Result<usize, String> {
    let place = "/proc/self/fd";
    let entries = fs::read_dir(place).map_err(|e| format!("{place}: {e}"))?;
    let names: Vec<String> = entries
        .map(|entry| {
            Ok(entry
                .map_err(|e| e.to_string())?
                .file_name()
                .to_string_lossy()
                .into_owned())
        })
        .collect::<Result<_, String>>()?;
    Ok(inherited(names.iter().map(String::as_str)))
}

/// The boundary for a spec.
pub fn boundary(
    spec: &Spec,
    dependencies: &[Dependency],
    homes: &[PathBuf; 2],
) -> Result<Boundary, String> {
    validate(spec, dependencies, homes)?;
    let prefix = linux(spec, dependencies)?;
    let withheld = boundary::variables().into_keys();
    let withheld = withheld
        .filter(|name| !spec.environment.contains_key(name))
        .collect();
    Ok(Boundary {
        prefix,
        withheld,
        environment: spec.environment.clone(),
    })
}

/// What the builder requires of a spec.
fn validate(spec: &Spec, dependencies: &[Dependency], homes: &[PathBuf; 2]) -> Result<(), String> {
    if !spec.program.is_file() {
        return Err(format!("{} does not exist", spec.program.display()));
    }
    let paths = || {
        let files = spec
            .executables
            .iter()
            .chain(&spec.readable)
            .chain(&spec.writable);
        files.chain([&spec.scratch])
    };
    for path in paths() {
        let shown = path.display();
        text(path)?;
        let link = fs::symlink_metadata(path).map_err(|e| format!("{shown}: {e}"))?;
        if link.file_type().is_symlink() || !normal(path) || real(path) != *path {
            return Err(format!("{shown} is not a complete path without links"));
        }
    }
    let granted = dependencies
        .iter()
        .flat_map(|dependency| [&dependency.inside, &dependency.source]);
    for grant in paths().chain(granted) {
        if let Some(home) = homes.iter().find(|home| touches(grant, home)) {
            return Err(format!(
                "{} would expose the home {}",
                grant.display(),
                home.display()
            ));
        }
    }
    for dependency in dependencies {
        if let Some(path) = paths().find(|path| dependency.inside.starts_with(path)) {
            let inside = dependency.inside.display();
            return Err(format!(
                "dependency {inside} would cover {}",
                path.display()
            ));
        }
    }
    let file = |path: &PathBuf| fs::metadata(path).is_ok_and(|file| file.is_file());
    let executable = |path: &PathBuf| fs::metadata(path).is_ok_and(|file| file.mode() & 0o111 != 0);
    let files = spec
        .executables
        .iter()
        .chain(&spec.readable)
        .chain(&spec.writable);
    if let Some(path) = files.clone().find(|path| !file(path)) {
        return Err(format!("{} is no regular file", path.display()));
    }
    if let Some(path) = spec.executables.iter().find(|path| !executable(path)) {
        return Err(format!("{} cannot be executed", path.display()));
    }
    if !spec.scratch.is_dir() {
        return Err(format!("{} is no directory", spec.scratch.display()));
    }
    Ok(())
}

/// The arguments of `bwrap`: an empty view with only the exact files, `/dev/null`, and no `/proc`, and namespaces of its own
/// for processes and IPC, but not for the network. As in the boundary of the engine (§5), `--die-with-parent` is meant to
/// have the kernel end the job with its supervisor. That grants nothing.
pub fn linux(spec: &Spec, dependencies: &[Dependency]) -> Result<Vec<String>, String> {
    let mut words = vec![text(&spec.program)?.to_string()];
    let mut add = |more: &[&str]| words.extend(more.iter().map(|word| word.to_string()));
    add(&[
        "--unshare-pid",
        "--unshare-ipc",
        "--die-with-parent",
        "--clearenv",
    ]);
    for (name, value) in &spec.environment {
        add(&["--setenv", name, value]);
    }
    add(&[
        "--tmpfs",
        "/dev",
        "--dev-bind",
        "/dev/null",
        "/dev/null",
        "--remount-ro",
        "/dev",
    ]);
    for dependency in dependencies {
        add(&[
            "--ro-bind",
            text(&dependency.source)?,
            text(&dependency.inside)?,
        ]);
    }
    for path in spec.executables.iter().chain(&spec.readable) {
        add(&["--ro-bind", text(path)?, text(path)?]);
    }
    for path in spec.writable.iter().chain([&spec.scratch]) {
        add(&["--bind", text(path)?, text(path)?]);
    }
    add(&["--remount-ro", "/", "--"]);
    Ok(words)
}

/// The layout of a root as `vet` sees it, from nothing but the root.
struct Layout {
    bin: PathBuf,
    executables: Vec<PathBuf>,
    readonly: PathBuf,
    writable: Vec<PathBuf>,
    scratch: PathBuf,
    home: PathBuf,
}

impl Layout {
    fn of(root: &Path) -> Self {
        let controls = root.join("controls");
        Layout {
            bin: root.join("bin"),
            executables: EXECUTABLES
                .iter()
                .map(|name| root.join("bin").join(name))
                .collect(),
            readonly: controls.join(READONLY),
            writable: CONTROLS.iter().map(|name| controls.join(name)).collect(),
            scratch: root.join("jobs/this/scratch"),
            home: root.join("home"),
        }
    }
}

fn program(first: Option<&String>, root: &Path, default: &str) -> Result<(), String> {
    match first {
        Some(first) if first == default || Path::new(first).parent() == Some(&root.join("bin")) => {
            Ok(())
        }
        first => Err(format!("unexpected program {first:?}")),
    }
}

/// Checks a boundary, independently of how it was built: only the forms that the fixture needs are accepted.
pub fn vet(
    prefix: &[String],
    root: &Path,
    synthetic: &str,
    dependencies: &[Dependency],
    homes: &[PathBuf; 2],
) -> Result<(), String> {
    let layout = Layout::of(root);
    program(prefix.first(), root, "/usr/bin/bwrap")?;
    let pairs: BTreeSet<(&str, &str)> = dependencies
        .iter()
        .filter_map(|dependency| Some((dependency.source.to_str()?, dependency.inside.to_str()?)))
        .collect();
    let home = text(&layout.home)?;
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let mut grants: Vec<&str> = Vec::new();
    // Exactly these files, each once.
    let mut wanted: Vec<(&str, &str, &str)> = pairs
        .iter()
        .map(|(source, inside)| ("--ro-bind", *source, *inside))
        .collect();
    for path in layout.executables.iter().chain([&layout.readonly]) {
        wanted.push(("--ro-bind", text(path)?, text(path)?));
    }
    for path in layout.writable.iter().chain([&layout.scratch]) {
        wanted.push(("--bind", text(path)?, text(path)?));
    }
    let mut bound: Vec<(&str, &str, &str)> = Vec::new();
    let mut words = prefix[1..].iter().map(String::as_str);
    let mut order = Vec::new();
    while let Some(word) = words.next() {
        let mut take = |count: usize| -> Result<Vec<&str>, String> {
            let taken: Vec<&str> = words.by_ref().take(count).collect();
            match taken.len() == count {
                true => Ok(taken),
                false => Err(format!("{word} lacks its operands")),
            }
        };
        let form = match word {
            "--unshare-pid" | "--unshare-ipc" | "--die-with-parent" | "--clearenv" => {
                word.to_string()
            }
            "--setenv" => match take(2)?[..] {
                ["HOME", value] if value == home => "--setenv HOME".into(),
                ["F1_SYNTHETIC", value] if value == synthetic => "--setenv F1_SYNTHETIC".into(),
                [name, value] => return Err(format!("--setenv {name} {value}")),
                _ => unreachable!(),
            },
            "--tmpfs" => match take(1)?[..] {
                ["/dev"] => {
                    grants.push("/dev");
                    "--tmpfs /dev".into()
                }
                [path] => return Err(format!("--tmpfs {path}")),
                _ => unreachable!(),
            },
            "--dev-bind" => match take(2)?[..] {
                ["/dev/null", "/dev/null"] => {
                    grants.push("/dev/null");
                    "--dev-bind /dev/null".into()
                }
                [source, target] => return Err(format!("--dev-bind {source} {target}")),
                _ => unreachable!(),
            },
            "--remount-ro" => match take(1)?[..] {
                [path @ ("/dev" | "/")] => format!("--remount-ro {path}"),
                [path] => return Err(format!("--remount-ro {path}")),
                _ => unreachable!(),
            },
            "--ro-bind" | "--bind" => match take(2)?[..] {
                [source, target] => {
                    if !wanted.contains(&(word, source, target)) {
                        return Err(format!("{word} {source} {target}"));
                    }
                    bound.push((word, source, target));
                    grants.extend([source, target]);
                    continue;
                }
                _ => unreachable!(),
            },
            "--" if words.next().is_none() => "--".into(),
            word => return Err(format!("unexpected `{word}`")),
        };
        *seen.entry(form.clone()).or_default() += 1;
        order.push(form);
    }
    let required = [
        "--unshare-pid",
        "--unshare-ipc",
        "--die-with-parent",
        "--clearenv",
        "--setenv HOME",
        "--setenv F1_SYNTHETIC",
        "--tmpfs /dev",
        "--dev-bind /dev/null",
        "--remount-ro /dev",
        "--remount-ro /",
        "--",
    ];
    for form in required {
        if seen.get(form) != Some(&1) {
            return Err(format!("`{form}` must be there exactly once"));
        }
    }
    wanted.sort_unstable();
    bound.sort_unstable();
    if bound != wanted {
        return Err("every file must be bound exactly once".into());
    }
    let at = |form: &str| order.iter().position(|other| other == form);
    let dev = [
        at("--tmpfs /dev"),
        at("--dev-bind /dev/null"),
        at("--remount-ro /dev"),
    ];
    if !dev.is_sorted() {
        return Err("/dev must be empty, then get /dev/null, then become read-only".into());
    }
    if order[order.len() - 2..] != ["--remount-ro /", "--"] {
        return Err("`--remount-ro /` and `--` must end it".into());
    }
    let last = prefix.iter().rposition(|word| word == "--remount-ro");
    if last.is_some_and(|last| prefix[last..].len() != 3) {
        return Err("nothing may be bound after `--remount-ro /`".into());
    }
    home_rule(grants.iter().map(Path::new), homes)
}

fn home_rule<'a>(
    grants: impl IntoIterator<Item = &'a Path>,
    homes: &[PathBuf; 2],
) -> Result<(), String> {
    for grant in grants {
        if let Some(home) = homes.iter().find(|home| touches(grant, home)) {
            return Err(format!(
                "{} would expose the home {}",
                grant.display(),
                home.display()
            ));
        }
    }
    Ok(())
}

/// Whether it is a directory, and no link to one, with nothing in it.
fn empty(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|place| place.is_dir())
        && fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none())
}

/// Where the controller writes, if the root is directly in the temporary directory, ours and private. Through any other
/// root nothing is written, not even a refusal.
fn private(root: &Path) -> Result<PathBuf, String> {
    let shown = root.display();
    if !root.is_absolute() || root.parent() != Some(Path::new(TEMPORARY)) {
        return Err(format!("{shown} is not directly in {TEMPORARY}"));
    }
    let directory = fs::symlink_metadata(root).map_err(|e| format!("{shown}: {e}"))?;
    if !directory.is_dir() || real(root) != root {
        return Err(format!("{shown} is no directory"));
    }
    if directory.uid() != uid()? || directory.mode() & 0o7777 != 0o700 {
        return Err(format!(
            "{shown} is not private: mode {:o}",
            directory.mode() & 0o7777
        ));
    }
    let controller = root.join("controller");
    match fs::symlink_metadata(&controller).is_ok_and(|place| place.is_dir()) {
        true => Ok(controller),
        false => Err(format!("{shown} has no controller directory of its own")),
    }
}

/// Whether it is a regular file that has no other name. A second hard link would let a grant reach a file elsewhere, which
/// no path shows.
fn single(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(file) if file.is_file() && file.nlink() == 1 => Ok(()),
        Ok(file) if file.is_file() => Err(format!(
            "{} has {} hard links",
            path.display(),
            file.nlink()
        )),
        _ => Err(format!("{} is not a regular file", path.display())),
    }
}

fn read_job(root: &Path) -> Result<Job, String> {
    let file = root.join("job.json");
    single(&file)?;
    let job = fs::read(&file).map_err(|e| e.to_string())?;
    serde_json::from_slice(&job).map_err(|e| format!("job.json: {e}"))
}

/// The job of a fixture, if its root is exactly what the driver prepares: private, with nothing in the places that the job
/// writes to or that the controller fills, not cancelled yet, and with files that have no other name.
fn validate_root(root: &Path, program: Option<&Path>) -> Result<Job, String> {
    let shown = root.display();
    if !empty(&private(root)?) {
        return Err(format!("{shown} was used before"));
    }
    if fs::symlink_metadata(root.join(CANCEL)).is_ok() {
        return Err(format!("{shown} was cancelled before it began"));
    }
    let layout = Layout::of(root);
    let job = root.join("job.json");
    let files = layout
        .executables
        .iter()
        .chain(&layout.writable)
        .chain([&layout.readonly, &job]);
    for file in files {
        single(file)?;
    }
    let home = fs::symlink_metadata(&layout.home).is_ok_and(|home| home.is_dir());
    if !home || !empty(&layout.scratch) {
        return Err(format!("{shown} does not have the layout of a fixture"));
    }
    let mut allowed: BTreeSet<PathBuf> = layout.executables.iter().cloned().collect();
    if let Some(program) = program {
        single(program)?;
        if program.parent() != Some(&layout.bin) {
            return Err(format!(
                "{} is not a program in {}",
                program.display(),
                layout.bin.display()
            ));
        }
        allowed.insert(program.into());
    }
    let entries = fs::read_dir(&layout.bin).map_err(|e| e.to_string())?;
    for entry in entries {
        let path = entry.map_err(|e| e.to_string())?.path();
        if !allowed.contains(&path) {
            return Err(format!("{} is not expected", path.display()));
        }
    }
    read_job(root)
}

fn no_descriptors() -> Result<(), String> {
    match descriptors_inherited()? {
        0 => Ok(()),
        count => Err(format!("inherited descriptors: {count}")),
    }
}

/// Everything up to the request for the supervisor. Every refusal comes before anything starts.
fn prepare(root: &Path, program: Option<&Path>) -> Result<Request, String> {
    no_descriptors()?;
    let job = validate_root(root, program)?;
    request(root, &job, program)
}

/// The request of a job that an earlier controller launched and nobody has collected. It has to be the one that this program
/// would write for the root. Nothing can be launched for it, because its execution exists.
fn collectable(root: &Path, program: Option<&Path>) -> Result<Request, String> {
    no_descriptors()?;
    let shown = root.display();
    if program.is_some() {
        return Err("a collected job keeps the boundary that it was launched with".into());
    }
    let controller = root.join("controller");
    if fs::symlink_metadata(controller.join("outcome.json")).is_ok() {
        return Err(format!("{shown} was used before: its outcome is recorded"));
    }
    let job = read_job(root)?;
    if job.lifecycle.is_none() {
        return Err(format!("{shown} is only observed, not collected"));
    }
    let file = controller.join("execution/request.json");
    single(&file).map_err(|e| format!("nothing to collect: {e}"))?;
    let recorded = fs::read(&file).map_err(|e| e.to_string())?;
    let recorded: Request =
        serde_json::from_slice(&recorded).map_err(|e| format!("request.json: {e}"))?;
    let mut expected = request(root, &job, None)?;
    // These are the variables of the controller that launched it, and have no effect any more.
    expected.withheld = recorded.withheld.clone();
    let value = |request: &Request| serde_json::to_value(request).map_err(|e| e.to_string());
    match value(&recorded)? == value(&expected)? {
        true => Ok(recorded),
        false => Err("the recorded request is not the one of this job".into()),
    }
}

fn request(root: &Path, job: &Job, program: Option<&Path>) -> Result<Request, String> {
    let seconds = match job.lifecycle {
        None => 30,
        Some(_) if program.is_some() => {
            return Err("a job with a lifecycle needs the real boundary".into());
        }
        Some(seconds) if (1..=LONGEST).contains(&seconds) => seconds,
        Some(seconds) => return Err(format!("a limit of {seconds} s is not allowed")),
    };
    let homes = homes()?;
    let layout = Layout::of(root);
    let environment = BTreeMap::from([
        ("HOME".to_string(), text(&layout.home)?.to_string()),
        ("F1_SYNTHETIC".to_string(), job.synthetic.clone()),
    ]);
    let spec = Spec {
        executables: layout.executables.clone(),
        readable: vec![layout.readonly.clone()],
        writable: layout.writable.clone(),
        scratch: layout.scratch.clone(),
        environment,
        program: program.map_or_else(|| PathBuf::from(PROGRAM), Path::to_path_buf),
    };
    let built = dependencies(&spec.executables)
        .and_then(|dependencies| Ok((boundary(&spec, &dependencies, &homes)?, dependencies)));
    let (boundary, dependencies) = built.map_err(|e| format!("boundary not vetted: {e}"))?;
    vet(
        &boundary.prefix,
        root,
        &job.synthetic,
        &dependencies,
        &homes,
    )
    .map_err(|e| format!("boundary not vetted: {e}"))?;
    let probe = layout.executables[1].clone();
    let mut request = Request {
        name: "f1-probe".into(),
        shown: text(&probe)?.into(),
        program: probe,
        arguments: job.arguments.clone(),
        directory: layout.scratch,
        environment: BTreeMap::new(),
        seconds,
        input: None,
        output: None,
        boundary: Vec::new(),
        withheld: BTreeSet::new(),
        observe_only: job.lifecycle.is_none(),
    };
    request.confine(boundary);
    Ok(request)
}

/// Writes the outcome, complete or not at all, and never in place of another one.
fn publish(controller: &Path, record: &Record) -> Result<(), Failure> {
    let mut file = tempfile::NamedTempFile::new_in(controller)?;
    file.write_all(&serde_json::to_vec_pretty(record)?)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(controller.join("outcome.json"))
        .map_err(|e| e.error)?;
    fs::File::open(controller)?.sync_all()?;
    Ok(())
}

/// Whether a job is still wanted. What cannot be read is not taken for either.
fn standing(cancel: &Path) -> Result<Standing, Failure> {
    match fs::symlink_metadata(cancel) {
        Ok(file) if file.is_file() => Ok(Standing::Cancelled),
        Ok(_) => Err(format!("{} is not a regular file", cancel.display()).into()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Standing::Wanted),
        Err(e) => Err(e.into()),
    }
}

/// The controller of the fixture: refuses, runs or, with `collect`, collects the one job, and records what came of it. It
/// never signals. For a job with a lifecycle, its supervisor may, and so may the recovery of the supervisor's module, but
/// only what they can identify.
pub fn control(root: &Path, program: Option<&Path>, collect: bool) -> Result<(), Failure> {
    supported(std::env::consts::OS)?;
    let controller = private(root)?;
    let fresh = empty(&controller);
    let mut recovered = Vec::new();
    let mut enforced = false;
    let prepared = match collect {
        // A refusal writes nothing, because the place belongs to whoever launched the job.
        true => Ok(collectable(root, program)?),
        false => prepare(root, program),
    };
    let result = match prepared {
        // The place belongs to an earlier invocation, which may not have written its outcome yet.
        Err(reason) if !fresh => return Err(reason.into()),
        Err(reason) => Conclusion::Refused { reason },
        Ok(request) => {
            enforced = !request.observe_only;
            let cancel = root.join(CANCEL);
            let directory = controller.join("execution");
            match supervisor::run(
                &directory,
                &request,
                &|| match enforced {
                    true => standing(&cancel),
                    false => Ok(Standing::Wanted),
                },
                None,
                &mut recovered,
            ) {
                // Another program can claim anything about a boundary that it never set up.
                Ok(Outcome::Ran(_)) if program.is_some() => Conclusion::Uncertain {
                    reason: "the boundary was overridden, so no result counts".into(),
                },
                Ok(Outcome::Ran(execution)) => Conclusion::Ran {
                    code: execution.code,
                    ending: execution.ending,
                },
                Ok(Outcome::NotStarted(reason)) => Conclusion::NotStarted { reason },
                Ok(outcome) => Conclusion::Uncertain {
                    reason: format!("{outcome:?}"),
                },
                Err(e) => Conclusion::Uncertain {
                    reason: e.to_string(),
                },
            }
        }
    };
    let failed = match &result {
        Conclusion::Ran {
            code: Some(0),
            ending: Ending::Exited,
        } => None,
        Conclusion::Ran { code, ending } => {
            Some(format!("no success: {ending:?} with the code {code:?}"))
        }
        Conclusion::Refused { reason }
        | Conclusion::NotStarted { reason }
        | Conclusion::Uncertain { reason } => Some(reason.clone()),
    };
    let record = Record {
        result,
        recovered,
        disposition: "held".into(),
        termination: "not assessed".into(),
        signalled: match enforced {
            true => "at most by the supervisor or its recovery".into(),
            false => "never".into(),
        },
    };
    publish(&controller, &record)?;
    match failed {
        Some(reason) => Err(reason.into()),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn homes() -> [PathBuf; 2] {
        [PathBuf::from("/h/a"), PathBuf::from("/h/account")]
    }

    #[test]
    fn only_linux_is_supported() {
        supported("linux").unwrap();
        for other in ["macos", "windows", "freebsd", "Linux", ""] {
            let error = supported(other).unwrap_err();
            assert!(error.contains("unsupported platform"), "{error}");
        }
    }

    /// Elsewhere, it refuses before it looks at the root or writes anything, whatever it is asked to do.
    #[cfg(not(target_os = "linux"))]
    #[test]
    fn the_controller_refuses_an_unsupported_platform() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("controller")).unwrap();
        for root in [temp.path(), Path::new("/missing")] {
            for collect in [false, true] {
                let error = control(root, None, collect).unwrap_err().to_string();
                assert!(error.contains("unsupported platform"), "{error}");
            }
        }
        assert!(empty(&temp.path().join("controller")));
    }

    #[test]
    fn only_a_regular_file_cancels() {
        let temp = tempfile::tempdir().unwrap();
        let cancel = temp.path().join(CANCEL);
        assert_eq!(standing(&cancel).unwrap(), Standing::Wanted);
        std::os::unix::fs::symlink("elsewhere", &cancel).unwrap();
        assert!(standing(&cancel).is_err());
        fs::remove_file(&cancel).unwrap();
        fs::write(&cancel, "").unwrap();
        assert_eq!(standing(&cancel).unwrap(), Standing::Cancelled);
        // Below a regular file, which cannot be inspected.
        assert!(standing(&cancel.join("cancel")).is_err());
    }

    #[test]
    fn a_home_is_resolved_or_refused() {
        let temp = tempfile::tempdir().unwrap();
        let place = fs::canonicalize(temp.path()).unwrap();
        let file = place.join("file");
        fs::write(&file, "x").unwrap();
        // Below a regular file, which cannot be inspected: not merely missing.
        let error = resolve_home(&file.join("home")).unwrap_err();
        assert!(
            error.contains("home not resolved") && error.contains("NotADirectory"),
            "{error}"
        );
        assert!(resolve_home(&file.join("home/deeper")).is_err());
        assert_eq!(
            resolve_home(&place.join("missing/home")).unwrap(),
            place.join("missing/home")
        );
        std::os::unix::fs::symlink(&place, place.join("link")).unwrap();
        assert_eq!(
            resolve_home(&place.join("link/missing")).unwrap(),
            place.join("missing")
        );
        for refused in ["relative", "/", "/.."] {
            assert!(resolve_home(Path::new(refused)).is_err(), "{refused}");
        }
    }

    #[test]
    fn an_outcome_is_never_replaced() {
        let temp = tempfile::tempdir().unwrap();
        let record = |reason: &str| Record {
            result: Conclusion::Refused {
                reason: reason.into(),
            },
            recovered: Vec::new(),
            disposition: "held".into(),
            termination: "not assessed".into(),
            signalled: "never".into(),
        };
        publish(temp.path(), &record("first")).unwrap();
        let file = temp.path().join("outcome.json");
        let first = fs::read(&file).unwrap();
        assert!(publish(temp.path(), &record("second")).is_err());
        assert_eq!(fs::read(&file).unwrap(), first);
        // Nor is anything left beside it.
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_grant_touches_a_home_it_equals_contains_or_lies_within() {
        let home = Path::new("/h/a");
        for (grant, touched) in [
            ("/h/a", true),
            ("/h", true),
            ("/h/a/b", true),
            ("/", true),
            ("relative", true),
            ("/h/ab", false),
            ("/h/b", false),
            ("/tmp/x", false),
        ] {
            assert_eq!(touches(Path::new(grant), home), touched, "{grant}");
        }
        assert!(touches(Path::new("/tmp"), Path::new("relative")));
    }

    #[test]
    fn ldd_is_read_exactly_or_refused() {
        let fedora = "\tlinux-vdso.so.1 (0x00007ffd)\n\tlibgcc_s.so.1 => /lib64/libgcc_s.so.1 (0x00007f28)\n\
                      \tlibc.so.6 => /lib64/libc.so.6 (0x00007f28)\n\t/lib64/ld-linux-x86-64.so.2 (0x00007f28)\n";
        let paths = [
            "/lib64/libgcc_s.so.1",
            "/lib64/libc.so.6",
            "/lib64/ld-linux-x86-64.so.2",
        ];
        assert_eq!(parse_ldd(fedora).unwrap(), paths.map(PathBuf::from));
        let debian = "\tlinux-vdso.so.1 (0x00007ffc)\n\tlibc.so.6 => /lib/x86_64-linux-gnu/libc.so.6 (0x00007f)\n\
                      \t/lib64/ld-linux-x86-64.so.2 (0x00007f)\n";
        let paths = [
            "/lib/x86_64-linux-gnu/libc.so.6",
            "/lib64/ld-linux-x86-64.so.2",
        ];
        assert_eq!(parse_ldd(debian).unwrap(), paths.map(PathBuf::from));
        assert_eq!(
            parse_ldd("\tstatically linked\n").unwrap(),
            Vec::<PathBuf>::new()
        );
        for refused in [
            "\tlibfoo.so.1 => not found\n",
            "\tnot a dynamic executable\n",
            "garbage\n",
            "\tlibc.so.6 => relative/libc.so.6 (0x1)\n",
            "\tlibc.so.6 => /lib/libc.so.6\n",
        ] {
            assert!(parse_ldd(refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn dependencies_are_regular_files_of_the_system() {
        let temp = tempfile::tempdir().unwrap();
        let place = fs::canonicalize(temp.path()).unwrap();
        fs::create_dir_all(place.join("usr/lib64")).unwrap();
        fs::create_dir_all(place.join("other")).unwrap();
        fs::write(place.join("usr/lib64/libc.so.6"), "").unwrap();
        fs::write(place.join("other/libx.so"), "").unwrap();
        std::os::unix::fs::symlink("usr/lib64", place.join("lib64")).unwrap();
        let allowed = [place.join("usr"), place.join("lib64")];
        let found = dependency(&place.join("lib64/libc.so.6"), &allowed).unwrap();
        assert_eq!(found.inside, place.join("lib64/libc.so.6"));
        assert_eq!(found.source, place.join("usr/lib64/libc.so.6"));
        for refused in [
            place.join("other/libx.so"),
            place.join("usr/lib64/../lib64/libc.so.6"),
            place.join("usr/lib64"),
            place.join("usr/lib64/missing.so"),
            PathBuf::from("lib64/libc.so.6"),
        ] {
            assert!(
                dependency(&refused, &allowed).is_err(),
                "{}",
                refused.display()
            );
        }
    }

    #[test]
    fn homes_uids_and_descriptors_are_read_exactly() {
        assert_eq!(
            status_uid("Name:\tx\nUid:\t1000\t1000\t1000\t1000\nGid:\t1\n"),
            Some(1000)
        );
        assert_eq!(status_uid("Name:\tx\n"), None);
        assert_eq!(
            passwd_home("u:x:1000:1000::/home/u:/bin/bash\n"),
            Some(PathBuf::from("/home/u"))
        );
        assert_eq!(passwd_home("u:x:1000:1000::/home/u"), None);
        assert_eq!(passwd_home("u:x:1000:1000:::/bin/bash"), None);
        assert_eq!(inherited(["0", "1", "2", "3"]), 0);
        assert_eq!(inherited(["0", "1", "2", "3", "9", "77"]), 2);
        assert_eq!(inherited(["0", "1", "2"]), 0);
        assert_eq!(inherited(["0", "1", "2", "3", "x"]), 0);
    }

    struct Synthetic {
        _temp: tempfile::TempDir,
        root: PathBuf,
        spec: Spec,
        dependencies: Vec<Dependency>,
    }

    /// A root with the layout of a fixture, and a spec for it. Nothing in it is executed.
    fn synthetic(program: &str) -> Synthetic {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        let layout = Layout::of(&root);
        let controls = root.join("controls");
        for directory in [&layout.bin, &controls, &layout.scratch, &layout.home] {
            fs::create_dir_all(directory).unwrap();
        }
        for file in layout
            .executables
            .iter()
            .chain(&layout.writable)
            .chain([&layout.readonly])
        {
            fs::write(file, "").unwrap();
            fs::set_permissions(file, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let program = root.join("bin").join(program);
        fs::write(&program, "").unwrap();
        let environment = BTreeMap::from([
            ("HOME".to_string(), text(&layout.home).unwrap().to_string()),
            ("F1_SYNTHETIC".to_string(), "synthetic".to_string()),
        ]);
        let spec = Spec {
            executables: layout.executables.clone(),
            readable: vec![layout.readonly.clone()],
            writable: layout.writable.clone(),
            scratch: layout.scratch.clone(),
            environment,
            program,
        };
        let dependencies = vec![
            Dependency {
                inside: "/lib64/libc.so.6".into(),
                source: "/usr/lib64/libc.so.6".into(),
            },
            Dependency {
                inside: "/usr/lib/libgcc_s.so.1".into(),
                source: "/usr/lib/libgcc_s.so.1".into(),
            },
        ];
        Synthetic {
            _temp: temp,
            root,
            spec,
            dependencies,
        }
    }

    #[test]
    fn the_spec_is_refused_where_it_would_expose_a_home_or_a_link() {
        let fixture = synthetic("bwrap");
        let built =
            |spec: &Spec, homes: &[PathBuf; 2]| validate(spec, &fixture.dependencies, homes);
        built(&fixture.spec, &homes()).unwrap();
        // Either home, wherever it is, and the synthetic one is not granted.
        built(
            &fixture.spec,
            &[fixture.root.join("home"), PathBuf::from("/h/account")],
        )
        .unwrap();
        let within = [PathBuf::from("/h/a"), fixture.root.join("controls")];
        assert!(built(&fixture.spec, &within).is_err());
        let containing = [PathBuf::from("/h/a"), fixture.root.clone()];
        assert!(built(&fixture.spec, &containing).is_err());
        let mut spec = fixture.spec.clone();
        let link = fixture.root.join("controls/link");
        std::os::unix::fs::symlink(fixture.root.join("controls/secret"), &link).unwrap();
        spec.writable.push(link);
        assert!(built(&spec, &homes()).is_err());
        let mut spec = fixture.spec.clone();
        spec.readable.push(fixture.root.join("jobs"));
        assert!(built(&spec, &homes()).is_err());
        let mut spec = fixture.spec.clone();
        spec.program = fixture.root.join("bin/missing");
        assert!(built(&spec, &homes()).is_err());
    }

    fn mutate(words: &[String], from: &[&str], to: &[&str]) -> Vec<String> {
        let at = words
            .windows(from.len())
            .position(|window| window.iter().zip(from).all(|(a, b)| a == b))
            .unwrap_or_else(|| panic!("{from:?} is not in {words:?}"));
        let mut changed = words[..at].to_vec();
        changed.extend(to.iter().map(|word| word.to_string()));
        changed.extend_from_slice(&words[at + from.len()..]);
        changed
    }

    #[test]
    fn vet_accepts_only_the_exact_linux_forms() {
        let fixture = synthetic("bwrap");
        let mut spec = fixture.spec.clone();
        spec.program = PathBuf::from("/usr/bin/bwrap");
        let words = linux(&spec, &fixture.dependencies).unwrap();
        let vet = |words: &[String]| {
            super::vet(
                words,
                &fixture.root,
                "synthetic",
                &fixture.dependencies,
                &homes(),
            )
        };
        vet(&words).unwrap();
        let home = text(&fixture.root.join("home")).unwrap().to_string();
        assert!(
            words
                .windows(3)
                .any(|w| w == ["--setenv", "HOME", home.as_str()])
        );
        assert!(words.ends_with(&["--remount-ro".into(), "/".into(), "--".into()]));
        let at_end = |extra: &[&str]| {
            mutate(
                &words,
                &["--remount-ro", "/", "--"],
                &[extra, &["--remount-ro", "/", "--"]].concat(),
            )
        };
        let scratch = text(&fixture.spec.scratch).unwrap();
        let [readonly, secret, unknown, beside] = [
            "controls/readonly",
            "controls/secret",
            "controls/other",
            "bin/bwrap",
        ]
        .map(|name| text(&fixture.root.join(name)).unwrap().to_string());
        let mutations: Vec<Vec<String>> = vec![
            // Only the exact files, each once and in its own way.
            at_end(&["--ro-bind", &unknown, &unknown]),
            at_end(&["--ro-bind", &beside, &beside]),
            at_end(&["--ro-bind", &readonly, &readonly]),
            at_end(&["--bind", scratch, scratch]),
            mutate(&words, &["--ro-bind", &readonly, &readonly], &[]),
            mutate(&words, &["--bind", &secret, &secret], &[]),
            mutate(
                &words,
                &["--bind", &secret, &secret],
                &["--ro-bind", &secret, &secret],
            ),
            mutate(
                &words,
                &["--ro-bind", &readonly, &readonly],
                &["--bind", &readonly, &readonly],
            ),
            // `/dev` holds the null device and nothing else, and is read-only.
            at_end(&["--dev-bind", "/dev/zero", "/dev/zero"]),
            at_end(&["--dev-bind", "/dev/null", "/dev/null"]),
            at_end(&["--tmpfs", "/dev/shm"]),
            mutate(
                &words,
                &["--dev-bind", "/dev/null", "/dev/null"],
                &["--dev-bind", "/dev/zero", "/dev/null"],
            ),
            mutate(&words, &["--dev-bind", "/dev/null", "/dev/null"], &[]),
            mutate(&words, &["--tmpfs", "/dev"], &[]),
            mutate(&words, &["--remount-ro", "/dev"], &[]),
            mutate(
                &words,
                &[
                    "--dev-bind",
                    "/dev/null",
                    "/dev/null",
                    "--remount-ro",
                    "/dev",
                ],
                &[
                    "--remount-ro",
                    "/dev",
                    "--dev-bind",
                    "/dev/null",
                    "/dev/null",
                ],
            ),
            at_end(&["--ro-bind", "/", "/"]),
            at_end(&["--dev", "/dev"]),
            at_end(&["--dev-bind", "/dev", "/dev"]),
            at_end(&["--proc", "/proc"]),
            at_end(&["--bind", "/h/a", "/h/a"]),
            at_end(&["--bind", "/h/account", "/h/account"]),
            at_end(&["--bind", "/tmp", "/tmp"]),
            at_end(&["--tmpfs", "/h/a"]),
            at_end(&["--setenv", "OTHER", "x"]),
            at_end(&["--setenv", "F1_SYNTHETIC", "synthetic"]),
            at_end(&["--unknown"]),
            at_end(&["--remount-ro", "/tmp"]),
            mutate(&words, &["--clearenv"], &[]),
            mutate(&words, &["--unshare-pid"], &[]),
            mutate(&words, &["--unshare-ipc"], &[]),
            mutate(&words, &["--die-with-parent"], &[]),
            at_end(&["--die-with-parent"]),
            at_end(&["--share-net"]),
            at_end(&["--cap-add", "ALL"]),
            mutate(
                &words,
                &["/usr/lib64/libc.so.6", "/lib64/libc.so.6"],
                &["/usr/lib64/libm.so.6", "/lib64/libc.so.6"],
            ),
            mutate(&words, &["HOME", &home], &["HOME", "/h/a"]),
            mutate(&words, &["--remount-ro", "/dev"], &["--remount-ro", "/usr"]),
            mutate(
                &words,
                &["--remount-ro", "/", "--"],
                &["--bind", scratch, scratch, "--"],
            ),
            mutate(
                &words,
                &["--remount-ro", "/", "--"],
                &["--remount-ro", "/", "--bind", scratch, scratch, "--"],
            ),
            mutate(&words, &["/usr/bin/bwrap"], &["/usr/bin/env"]),
        ];
        for mutation in mutations {
            assert!(vet(&mutation).is_err(), "{mutation:?}");
        }
    }

    #[test]
    fn a_limit_is_bounded_and_needs_the_real_boundary() {
        let root = Path::new("/tmp/f1-synthetic");
        let refused = |lifecycle: u32, program: Option<&Path>| {
            let job = Job {
                synthetic: "synthetic".into(),
                arguments: Vec::new(),
                lifecycle: Some(lifecycle),
            };
            request(root, &job, program).unwrap_err()
        };
        for limit in [0, LONGEST + 1, u32::MAX] {
            let error = refused(limit, None);
            assert!(error.contains("is not allowed"), "{error}");
        }
        let error = refused(1, Some(Path::new("/tmp/f1-synthetic/bin/other")));
        assert!(error.contains("needs the real boundary"), "{error}");
    }
}
