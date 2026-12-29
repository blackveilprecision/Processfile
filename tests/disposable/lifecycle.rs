//! Cancellation, timeout, restart, collection and the loss of the supervisor, with the real supervisor and the disposable
//! job of F1. Everything is synthetic, and everything ends by itself after `LIFETIME`, whatever fails here.
//!
//! What counts as proof of a termination is only what the driver sees itself, passively, in `/proc`: every process of the
//! job that it identified before the fault is over, and nothing is left in the PID namespace of the job, which it holds
//! open so that its number cannot be given to another one. What the controller and the supervisor record are outputs. They are checked
//! apart from that and prove nothing. Nothing is waited for between the end of the controller and the proof.
//!
//! The driver signals only two kinds of processes, one at a time and never a group: the controller, which is its own child
//! that nobody has waited for, and a supervisor that it identified as the only child of that controller, while the
//! controller is stopped and so cannot reap it. Neither number can be used again meanwhile. It never ends a worker. There
//! is no rescue either: a job that outlives its test ends by itself, and that, like a release, is never a proof.

use super::*;
use processfile::disposable::CANCEL;

/// How long a worker lives (`LIFETIME` in `src/bin/f1-probe.rs`). After that, an end proves nothing.
const LIFETIME: Duration = Duration::from_secs(45);
/// A limit that no test reaches.
const FAR: u32 = 60;
/// A limit that is reached, after everything was identified.
const NEAR: u32 = 10;
/// How long to wait for what happens at once.
const SOON: Duration = Duration::from_secs(5);
/// Twenty beats of a worker that still lived.
const QUIET: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Life {
    Running,
    /// By a signal, and it can go on.
    Stopped,
    /// Dead, on its way out of the table.
    Terminated,
    /// Dead, and nobody has waited for it.
    Zombie,
    /// Its number is free or belongs to somebody else.
    Reaped,
}

impl Life {
    fn over(self) -> bool {
        matches!(self, Life::Terminated | Life::Zombie | Life::Reaped)
    }
}

/// What the text of `/proc/<pid>/stat` says of the process that was started at this time.
fn classify(stat: &str, started: &str) -> Result<Life, String> {
    let fields = stat.rsplit_once(')').ok_or("no stat")?.1;
    let fields: Vec<&str> = fields.split_whitespace().collect();
    let (Some(state), Some(now)) = (fields.first(), fields.get(19)) else {
        return Err(format!("a short stat: {stat}"));
    };
    if *now != started {
        return Ok(Life::Reaped);
    }
    match *state {
        "R" | "S" | "D" | "I" | "t" => Ok(Life::Running),
        "T" => Ok(Life::Stopped),
        "X" | "x" => Ok(Life::Terminated),
        "Z" => Ok(Life::Zombie),
        other => Err(format!("unknown state {other}")),
    }
}

fn life(process: u32, started: &str) -> Result<Life, String> {
    match fs::read_to_string(format!("/proc/{process}/stat")) {
        Ok(stat) => classify(&stat, started),
        // The second is `ESRCH`: it was reaped between opening and reading.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound || e.raw_os_error() == Some(3) => {
            Ok(Life::Reaped)
        }
        Err(e) => Err(format!("process {process}: {e}")),
    }
}

/// A process of the job: the two of `bwrap`, of which the second is the first of the namespace, the one that runs the
/// command, the probe, and its second worker, which has a group of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Member {
    process: u32,
    group: u32,
    started: String,
}

/// Every process with its group and start.
type Processes = Vec<(u32, u32, String)>;
type Known = BTreeSet<(u32, String)>;

fn processes() -> Result<Processes, String> {
    let mut found = Vec::new();
    for entry in fs::read_dir("/proc").map_err(|e| format!("/proc: {e}"))? {
        let name = entry.map_err(|e| format!("/proc: {e}"))?.file_name();
        let Some(process) = name.to_str().and_then(|name| name.parse::<u32>().ok()) else {
            continue;
        };
        match stat(process) {
            Ok((_, group, started)) => found.push((process, group, started)),
            // It has ended since it was listed.
            Err(_) if !Path::new(&format!("/proc/{process}/stat")).exists() => {}
            Err(e) => return Err(e),
        }
    }
    Ok(found)
}

/// Who was there before a job was launched, and so cannot be in its namespace.
fn known() -> Known {
    let all = processes().unwrap().into_iter();
    all.map(|(process, _, started)| (process, started))
        .collect()
}

fn namespace_of(process: u32) -> Result<String, String> {
    read_link(format!("/proc/{process}/ns/pid"))
}

/// The numbers of a process, from the namespace of the driver to its own.
fn numbers(process: u32) -> Result<Vec<u32>, String> {
    let status = fs::read_to_string(format!("/proc/{process}/status"))
        .map_err(|e| format!("status of {process}: {e}"))?;
    let line = status.lines().find_map(|line| line.strip_prefix("NSpid:"));
    line.ok_or("no NSpid")?
        .split_whitespace()
        .map(|number| number.parse::<u32>().map_err(|e| format!("NSpid: {e}")))
        .collect()
}

/// The processes of the job from its first one, each the only child of the one before.
fn members(fixture: &Fixture, first: u32) -> Result<Vec<Member>, String> {
    let own = |name: &str| fixture.root.join("bin").join(name).display().to_string();
    let bwrap = || "/usr/bin/bwrap".to_string();
    let programs = [
        bwrap(),
        bwrap(),
        own("processfile"),
        own("f1-probe"),
        own("f1-probe"),
    ];
    let mut found: Vec<Member> = Vec::new();
    let mut next = BTreeSet::from([first]);
    for (step, program) in programs.iter().enumerate() {
        let [process] = next.iter().copied().collect::<Vec<_>>()[..] else {
            return Err(format!("not exactly one process at step {step}: {next:?}"));
        };
        let seen = look(process)?;
        let group = if step == 4 { process } else { first };
        if seen.exe != *program || seen.group != group {
            return Err(format!("process {process} is not step {step}: {seen:?}"));
        }
        found.push(Member {
            process,
            group,
            started: seen.started,
        });
        next = seen.children;
    }
    match next.is_empty() {
        true => Ok(found),
        false => Err(format!("the second worker has the children {next:?}")),
    }
}

/// What was established of a job before anything is done to it.
struct Held {
    chain: Vec<(u32, Seen)>,
    members: Vec<Member>,
    /// Keeps the namespace, and with it its number.
    namespace: fs::File,
    link: String,
    before: Known,
    transcript: String,
    launched: Instant,
}

/// Who is in the held namespace and not over, and who might be.
#[derive(Debug, Default)]
struct Scan {
    inside: BTreeSet<u32>,
    unknown: BTreeSet<u32>,
}

impl Held {
    fn numbered(&self) -> Result<(), String> {
        let number = self.namespace.metadata().map_err(|e| e.to_string())?.ino();
        match self.link == format!("pid:[{number}]") {
            true => Ok(()),
            false => Err(format!("{} is not the held {number}", self.link)),
        }
    }

    /// Looks at every process of the host. One whose namespace cannot be read is only passed over if it was there before
    /// the job, or is in no namespace below that of the driver.
    fn scan(&self) -> Result<Scan, String> {
        self.numbered()?;
        let depth = numbers(std::process::id())?.len();
        let mut scan = Scan::default();
        for (process, _, started) in processes()? {
            let link = namespace_of(process);
            if life(process, &started)?.over() {
                continue;
            }
            match link {
                Ok(link) if link == self.link => {
                    scan.inside.insert(process);
                }
                Ok(_) => {}
                Err(_) => {
                    let outside = numbers(process).is_ok_and(|numbers| numbers.len() == depth);
                    if !outside && !self.before.contains(&(process, started)) {
                        scan.unknown.insert(process);
                    }
                }
            }
        }
        Ok(scan)
    }

    fn lives(&self) -> Result<BTreeMap<u32, Life>, String> {
        let members = self.members.iter();
        members
            .map(|member| Ok((member.process, life(member.process, &member.started)?)))
            .collect()
    }

    /// Whom a signal to the group of the job would reach now. Nothing is signalled to find out.
    fn select(&self) -> Result<BTreeSet<u32>, String> {
        let driver = [std::process::id(), group_of(std::process::id())];
        selected(
            self.members[0].process,
            driver,
            &self.members,
            &processes()?,
        )
    }

    /// Everybody of the job who can be named: the controller, the supervisor and the members.
    fn everybody(&self) -> BTreeSet<u32> {
        let chain = self.chain.iter().map(|(process, _)| *process);
        chain
            .chain(self.members.iter().map(|member| member.process))
            .collect()
    }

    fn supervisor(&self) -> (u32, &Seen) {
        (self.chain[1].0, &self.chain[1].1)
    }

    /// The supervisor and the whole job are the same as before, and still run.
    fn runs(&self) -> Result<(), String> {
        let (supervisor, seen) = self.supervisor();
        if life(supervisor, &seen.started)? != Life::Running {
            return Err("the supervisor does not run".into());
        }
        let lives = self.lives()?;
        match lives.values().all(|life| *life == Life::Running) {
            true => Ok(()),
            false => Err(format!("the job does not run: {lives:?}")),
        }
    }
}

/// The processes in the group of a job, if they are exactly those that were identified as its own, and neither the driver
/// nor its group is among them. The second worker has to be out of reach.
fn selected(
    job: u32,
    [driver, group]: [u32; 2],
    members: &[Member],
    all: &[(u32, u32, String)],
) -> Result<BTreeSet<u32>, String> {
    if job <= 1 || job == driver || job == group {
        return Err(format!("{job} is no group of a job"));
    }
    let own = members.iter().filter(|member| member.group == job);
    let own: BTreeSet<(u32, &str)> = own
        .map(|member| (member.process, member.started.as_str()))
        .collect();
    let reached: BTreeSet<(u32, &str)> = all
        .iter()
        .filter(|(_, group, _)| *group == job)
        .map(|(process, _, started)| (*process, started.as_str()))
        .collect();
    let apart = members.iter().filter(|member| member.group != job);
    let apart: Vec<&Member> = apart.collect();
    if !matches!(apart[..], [apart] if apart.group == apart.process) {
        return Err(format!("no second worker in a group of its own: {apart:?}"));
    }
    if reached != own {
        return Err(format!("the group {job} has {reached:?}, not {own:?}"));
    }
    let reached: BTreeSet<u32> = reached.into_iter().map(|(process, _)| process).collect();
    match reached.contains(&job) && !reached.contains(&driver) {
        true => Ok(reached),
        false => Err(format!("the group {job} is not only the job: {reached:?}")),
    }
}

/// Whether a job has terminated. `otherwise` is why it could have ended without the fault, and then nothing is proven.
fn judge(
    members: &[Member],
    lives: &BTreeMap<u32, Life>,
    scan: &Scan,
    otherwise: Option<&str>,
) -> Result<(), String> {
    if let Some(otherwise) = otherwise {
        return Err(format!("no proof of a termination: {otherwise}"));
    }
    if members.is_empty() {
        return Err("no proof of a termination: nobody was identified".into());
    }
    for member in members {
        match lives.get(&member.process) {
            Some(life) if life.over() => {}
            life => return Err(format!("process {} is {life:?}", member.process)),
        }
    }
    match scan.inside.is_empty() && scan.unknown.is_empty() {
        true => Ok(()),
        false => Err(format!("the namespace may not be empty: {scan:?}")),
    }
}

/// The first of the namespace is over only when the kernel has ended all others in it. The scan does not rely on that. It
/// comes second, when nobody is left who could start another process.
fn prove(fixture: &Fixture, held: &Held) -> Result<(), String> {
    let lives = held.lives()?;
    let scan = held.scan()?;
    let otherwise = if fs::symlink_metadata(&fixture.release).is_ok() {
        Some("the job was released")
    } else if held.launched.elapsed() >= LIFETIME {
        Some("the workers may have reached the end of their life")
    } else {
        None
    };
    judge(&held.members, &lives, &scan, otherwise)
}

fn trace(fixture: &Fixture, name: &str) -> PathBuf {
    PathBuf::from(format!("{}.{name}", fixture.stem.display()))
}

/// What the workers and the driver have written besides the usual files, after this many pokes. Only the first is answered.
fn traces(fixture: &Fixture, pokes: u32) -> Vec<PathBuf> {
    let workers = ["own", "apart", "own.saw1", "apart.saw1"].map(String::from);
    let pokes = (1..=pokes).map(|poke| format!("poke{poke}"));
    let names = workers.into_iter().chain(pokes);
    names.map(|name| trace(fixture, &name)).collect()
}

/// The driver's own write, which a living worker would answer.
fn poke(fixture: &Fixture, number: u32) -> Result<(PathBuf, Vec<u8>), String> {
    let path = trace(fixture, &format!("poke{number}"));
    let bytes = format!("driver-{number}-{}", random()).into_bytes();
    let file = fs::File::create_new(&path);
    file.and_then(|mut file| std::io::Write::write_all(&mut file, &bytes))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((path, bytes))
}

fn until(what: &str, mut over: impl FnMut() -> Result<bool, String>) -> Result<(), String> {
    let begin = Instant::now();
    while !over()? {
        if begin.elapsed() > SOON {
            return Err(format!("not in {SOON:?}: {what}"));
        }
        thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

/// Sees the file of a worker grow twice.
fn moves(beats: &Path) -> Result<(), String> {
    let size = || fs::metadata(beats).map_or(0, |file| file.len());
    for _ in 0..2 {
        let mut before = size();
        until("a beat", || {
            let now = size();
            // The first look can come before the file.
            let grown = before > 0 && now > before;
            before = before.max(now);
            Ok(grown)
        })?;
    }
    Ok(())
}

fn both_move(fixture: &Fixture) -> Result<(), String> {
    moves(&trace(fixture, "own"))?;
    moves(&trace(fixture, "apart"))
}

/// Establishes on its own whose processes they are, that they work, and that a late write would be seen, before any fault.
fn hold(
    fixture: &Fixture,
    child: &mut Child,
    before: &Known,
    launched: Instant,
) -> Result<Held, String> {
    await_ready(fixture, child)?;
    let chain = identify(fixture, child.id())?;
    let members = members(fixture, chain[2].0)?;
    let init = members[1].process;
    let namespace = fs::File::open(format!("/proc/{init}/ns/pid"));
    let mut held = Held {
        link: namespace_of(init)?,
        namespace: namespace.map_err(|e| format!("namespace: {e}"))?,
        before: before.clone(),
        transcript: String::new(),
        launched,
        chain,
        members,
    };
    held.numbered()?;
    let driver = std::process::id();
    if held.link == namespace_of(driver)? {
        return Err("the job has no namespace of its own".into());
    }
    if namespace_of(held.members[0].process)? != namespace_of(driver)? {
        return Err("the first process is not in the namespace of the driver".into());
    }
    for member in &held.members[1..] {
        if namespace_of(member.process)? != held.link {
            return Err(format!("{member:?} is not in the namespace of the job"));
        }
    }
    let inside = numbers(init)?;
    if inside.len() != numbers(driver)?.len() + 1 || inside.last() != Some(&1) {
        return Err(format!(
            "{init} is not the first of a namespace: {inside:?}"
        ));
    }
    let lines = lines(fixture)?;
    check_probe(fixture, &lines)?;
    held.transcript = lines.join("\n") + "\n";
    fixture.unchanged()?;

    both_move(fixture)?;
    // The positive control of `no_late_writes`: both workers answer the driver while they live.
    poke(fixture, 1)?;
    until("the answers to the driver", || {
        let answers = ["own.saw1", "apart.saw1"];
        Ok(answers.iter().all(|name| trace(fixture, name).exists()))
    })?;
    // And that of the proof: it finds all of them while they live.
    let inside: BTreeSet<u32> = held.members[1..].iter().map(|m| m.process).collect();
    let scan = held.scan()?;
    if scan.inside != inside || prove(fixture, &held).is_ok() {
        return Err(format!("the scan does not find the living job: {scan:?}"));
    }
    held.select()?;
    unchanged(fixture, child.id(), &held)?;
    Ok(held)
}

/// The controller, the supervisor and the job are exactly those that were identified, and all of them run.
fn unchanged(fixture: &Fixture, controller: u32, held: &Held) -> Result<(), String> {
    if identify(fixture, controller)? != held.chain
        || members(fixture, held.members[0].process)? != held.members
    {
        return Err("the processes changed".into());
    }
    held.runs()
}

fn must<T>(fixture: &Fixture, result: Result<T, String>) -> T {
    result.unwrap_or_else(|reason| fixture.fail(reason))
}

/// Fails if this was accepted, and gives the reason why it was not.
fn must_not<T>(fixture: &Fixture, what: &str, result: Result<T, String>) -> String {
    match result {
        Ok(_) => fixture.fail(format!("accepted: {what}")),
        Err(reason) => reason,
    }
}

fn launch(limit: u32, before: &Known) -> (Fixture, Child, Held) {
    let root = root();
    let fixture = prepare_job(root.clone(), root, Some(limit));
    let launched = Instant::now();
    let mut child = start(&fixture, Launcher::Direct, None, None);
    let held = must(&fixture, hold(&fixture, &mut child, before, launched));
    (fixture, child, held)
}

/// Another controller, in a group of its own that is none of the job's.
fn collect(fixture: &Fixture, held: &Held) -> Child {
    let child = start(fixture, Launcher::Collect, None, None);
    if held.everybody().contains(&child.id()) {
        fixture.fail("the group of the second controller is not its own");
    }
    child
}

/// What is compared of a file: inode, time of the last change and bytes.
type Content = (u64, i64, i64, Vec<u8>);
/// The files below a directory.
type Files = BTreeMap<PathBuf, Content>;

fn written(directories: &[PathBuf]) -> Result<Files, String> {
    let mut paths = Vec::new();
    for directory in directories {
        files(directory, &mut paths)?;
    }
    let mut found = Files::new();
    for path in paths {
        let error = |e: std::io::Error| format!("{}: {e}", path.display());
        let file = fs::symlink_metadata(&path).map_err(error)?;
        let bytes = fs::read(&path).map_err(error)?;
        found.insert(path, (file.ino(), file.mtime(), file.mtime_nsec(), bytes));
    }
    Ok(found)
}

/// Whether nothing was written in between but the driver's own poke, exactly as the driver wrote it.
fn late(before: &Files, after: &Files, (path, bytes): &(PathBuf, Vec<u8>)) -> Result<(), String> {
    let mut others = after.clone();
    let own = others.remove(path);
    if before.contains_key(path) || own.is_none_or(|(.., now)| now != *bytes) {
        return Err("the driver's own poke is not as it was written".into());
    }
    if others == *before {
        return Ok(());
    }
    let paths: BTreeSet<&PathBuf> = before.keys().chain(others.keys()).collect();
    let changed: Vec<_> = paths
        .into_iter()
        .filter(|path| before.get(*path) != others.get(*path))
        .collect();
    Err(format!("late writes: {changed:?}"))
}

/// Pokes once more, and sees that nobody answers and nothing else is written.
fn no_late_writes(fixture: &Fixture) -> Result<(), String> {
    let places = [fixture.scratch(), fixture.root.join("controls")];
    let before = written(&places)?;
    let own = poke(fixture, 2)?;
    thread::sleep(QUIET);
    late(&before, &written(&places)?, &own)
}

/// What the controller and the supervisor recorded, which proves no termination.
fn outputs(fixture: &Fixture, held: &Held, ending: &str, code: Value) -> Result<Value, String> {
    let outcome = outcome(fixture);
    let ran = &outcome["result"]["ran"];
    if ran["ending"] != ending
        || ran["code"] != code
        || outcome["disposition"] != "held"
        || outcome["termination"] != "not assessed"
    {
        return Err(format!("unexpected outcome {outcome}"));
    }
    let read = |name: &str| fs::read(fixture.execution().join(name)).map_err(|e| e.to_string());
    let json = |name: &str| -> Result<Value, String> {
        serde_json::from_slice(&read(name)?).map_err(|e| format!("{name}: {e}"))
    };
    let exit = json("exit.json")?;
    if exit["Ended"]["ending"] != ending || exit["Ended"]["code"] != code {
        return Err(format!("unexpected exit record {exit}"));
    }
    let said = String::from_utf8(read("stdout")?).map_err(|e| e.to_string())?;
    match ending {
        "Exited" => check_transcript(fixture, &held.transcript, &said)?,
        _ if said != held.transcript => return Err(format!("the probe said more: {said}")),
        _ => {}
    }
    let mut homes = forms_of(&account_home());
    homes.extend(forms_of(&fixture.root.join("home")));
    check_boundary(fixture, &json("request.json")?, &homes)?;
    Ok(outcome)
}

/// Everything that a job that was ended by a fault has to show, the proof first and apart from the outputs.
fn accept(fixture: &Fixture, held: &Held, ending: &str) -> Result<Value, String> {
    prove(fixture, held)?;
    no_late_writes(fixture)?;
    let outcome = outputs(fixture, held, ending, Value::Null)?;
    check_host_with(fixture, false, &traces(fixture, 2))?;
    Ok(outcome)
}

/// Neither another launch nor another collection changes anything of what is held.
fn not_reused(fixture: &Fixture, held: &Held) {
    refused_again(fixture);
    let place = [fixture.root.join("controller")];
    let before = must(fixture, written(&place));
    let mut child = collect(fixture, held);
    let said = must(fixture, ended(&mut child));
    if child.wait().unwrap().success() || !said.contains("its outcome is recorded") {
        fixture.fail(format!("collected again: {said}"));
    }
    if must(fixture, written(&place)) != before {
        fixture.fail("what is held was changed");
    }
}

/// Waits for a controller whose job was ended by a fault, which must not be a success.
fn failed(fixture: &Fixture, child: &mut Child) -> String {
    let said = must(fixture, ended(child));
    if child.wait().unwrap().success() {
        fixture.fail(format!("a job that was ended is a success: {said}"));
    }
    said
}

fn cancel(fixture: &Fixture) {
    fs::File::create_new(fixture.root.join(CANCEL)).unwrap();
}

/// Sends a signal to one process whose number cannot be used again, as the ground rules say.
fn signal(process: u32, name: &str) -> Result<(), String> {
    let status = Command::new("/bin/sh")
        .args(["-c", "kill -s \"$1\" \"$2\"", "sh", name])
        .arg(process.to_string())
        .env_clear()
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| e.to_string())?;
    match status.success() {
        true => Ok(()),
        false => Err(format!("{name} did not reach {process}")),
    }
}

/// A controller that was shown to be stopped. It goes on when this is dropped, also after a failure.
struct Stopped<'a> {
    controller: u32,
    held: &'a Held,
}

impl<'a> Stopped<'a> {
    fn new(fixture: &Fixture, child: &Child, held: &'a Held) -> Result<Self, String> {
        let controller = child.id();
        unchanged(fixture, controller, held)?;
        let stopped = Stopped { controller, held };
        signal(controller, "STOP")?;
        until("the controller is stopped", || stopped.confirmed())?;
        Ok(stopped)
    }

    /// Every thread of it is stopped, and it is still the same process.
    fn confirmed(&self) -> Result<bool, String> {
        let started = &self.held.chain[0].1.started;
        if life(self.controller, started)? != Life::Stopped {
            return Ok(false);
        }
        let tasks = fs::read_dir(format!("/proc/{}/task", self.controller));
        for task in tasks.map_err(|e| e.to_string())? {
            let stat = task.map_err(|e| e.to_string())?.path().join("stat");
            let stat = fs::read_to_string(stat).map_err(|e| e.to_string())?;
            let state = stat.rsplit_once(')').map(|(_, fields)| fields.trim_start());
            if !state.is_some_and(|state| state.starts_with('T')) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Kills the supervisor, which stays a zombie as long as its parent, the controller, is stopped. What becomes of the job
    /// is deliberately neither looked at nor waited for.
    fn lose_supervisor(&self, fixture: &Fixture) -> Result<(), String> {
        let (supervisor, seen) = self.held.supervisor();
        if !self.confirmed()? || look(supervisor)? != *seen {
            return Err("the supervisor is not the one that was identified".into());
        }
        signal(supervisor, "KILL")?;
        until("the supervisor is a zombie", || {
            match life(supervisor, &seen.started)? {
                Life::Reaped => Err("somebody else reaped the supervisor".into()),
                life => Ok(life == Life::Zombie),
            }
        })?;
        if !self.confirmed()? || fixture.execution().join("exit.json").exists() {
            return Err("the controller went on, or there is an exit record".into());
        }
        Ok(())
    }
}

impl Drop for Stopped<'_> {
    fn drop(&mut self) {
        let _ = signal(self.controller, "CONT");
    }
}

fn one() -> std::sync::MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

#[test]
fn cancelled_job_ends_and_the_one_beside_it_goes_on() {
    let _one = one();
    let before = known();
    let (first, mut first_child, first_held) = launch(FAR, &before);
    let (second, mut second_child, second_held) = launch(FAR, &before);

    // Both run at once, and whom a signal would reach is known for both before anything is cancelled.
    must(&first, unchanged(&first, first_child.id(), &first_held));
    must(&second, unchanged(&second, second_child.id(), &second_held));
    let reached = must(&first, first_held.select());
    let others = must(&second, second_held.select());
    let nothing_shared = first_held.everybody().is_disjoint(&second_held.everybody())
        && reached.is_disjoint(&second_held.everybody())
        && others.is_disjoint(&first_held.everybody())
        && first_held.link != second_held.link;
    if !nothing_shared {
        first.fail(format!("two jobs share something: {reached:?}, {others:?}"));
    }

    cancel(&first);
    failed(&first, &mut first_child);
    must(&first, accept(&first, &first_held, "Cancelled"));

    // The other one was not touched. Its proof fails as long as it lives.
    must(&second, unchanged(&second, second_child.id(), &second_held));
    must(&second, both_move(&second));
    must_not(&second, "a living job", prove(&second, &second_held));
    fs::File::create_new(&second.release).unwrap();
    let said = must(&second, ended(&mut second_child));
    if !second_child.wait().unwrap().success() {
        second.fail(format!("the job beside it failed: {said}"));
    }
    must(&second, outputs(&second, &second_held, "Exited", 0.into()));
    must(&second, check_host_with(&second, true, &traces(&second, 1)));
    not_reused(&first, &first_held);
    remove(&first);
    remove(&second);
}

#[test]
fn job_that_reaches_its_limit_ends() {
    let _one = one();
    let (fixture, mut child, held) = launch(NEAR, &known());
    failed(&fixture, &mut child);
    if held.launched.elapsed() < Duration::from_secs(NEAR.into()) {
        fixture.fail("it ended before its limit");
    }
    must(&fixture, accept(&fixture, &held, "TimedOut"));
    not_reused(&fixture, &held);
    remove(&fixture);
}

/// The controller is killed. The next one waits for the same supervisor, launches nothing, and can still cancel.
#[test]
fn job_is_taken_up_and_cancelled_after_a_restart() {
    let _one = one();
    let (fixture, mut child, held) = launch(FAR, &known());
    child.kill().unwrap();
    child.wait().unwrap();
    must(&fixture, held.runs());
    must(&fixture, both_move(&fixture));
    let record = fs::read(fixture.execution().join("child")).unwrap();

    let mut second = collect(&fixture, &held);
    let lock = fixture.execution().join("lock");
    must(
        &fixture,
        until("the second controller waits", || {
            if second.try_wait().map_err(|e| e.to_string())?.is_some() {
                return Err("the second controller did not wait".into());
            }
            let open = fs::read_dir(format!("/proc/{}/fd", second.id()));
            let open = open.map_err(|e| e.to_string())?.flatten();
            let mut open = open.filter_map(|entry| fs::read_link(entry.path()).ok());
            Ok(open.any(|path| path == lock))
        }),
    );
    let launched = must(&fixture, children(second.id()));
    if !launched.is_empty() || fs::read(fixture.execution().join("child")).unwrap() != record {
        fixture.fail(format!("something was launched again: {launched:?}"));
    }
    must(&fixture, held.runs());
    must(&fixture, held.select());

    cancel(&fixture);
    failed(&fixture, &mut second);
    let outcome = must(&fixture, accept(&fixture, &held, "Cancelled"));
    let recovered = outcome["recovered"].to_string();
    if !recovered.contains("collected `f1-probe`") {
        fixture.fail(format!("it does not say that it collected: {outcome}"));
    }
    not_reused(&fixture, &held);
    remove(&fixture);
}

/// The controller is killed, and the job ends without one. That it ended when it was asked to is no proof of a termination.
#[test]
fn job_that_ended_without_a_controller_is_collected_once() {
    let _one = one();
    let (fixture, mut child, held) = launch(FAR, &known());
    child.kill().unwrap();
    child.wait().unwrap();

    // Another request is not collected, and nothing is written for it.
    let file = fixture.execution().join("request.json");
    let request = fs::read(&file).unwrap();
    let mut forged: Value = serde_json::from_slice(&request).unwrap();
    forged["seconds"] = 1.into();
    fs::write(&file, forged.to_string()).unwrap();
    let mut refused = collect(&fixture, &held);
    let said = failed(&fixture, &mut refused);
    if !said.contains("not the one of this job")
        || fixture.root.join("controller/outcome.json").exists()
    {
        fixture.fail(format!("a forged request was not refused: {said}"));
    }
    fs::write(&file, &request).unwrap();
    must(&fixture, held.runs());

    fs::File::create_new(&fixture.release).unwrap();
    // The next controller only starts when the job is over and its end is recorded, so it can have had no part in either.
    let exit = fixture.execution().join("exit.json");
    must(
        &fixture,
        until("the job is over and its end is recorded", || {
            let over = held.lives()?.values().all(|life| life.over());
            Ok(over && exit.exists())
        }),
    );
    let mut second = collect(&fixture, &held);
    let said = must(&fixture, ended(&mut second));
    if !second.wait().unwrap().success() {
        fixture.fail(format!("the job was not collected: {said}"));
    }
    must(&fixture, outputs(&fixture, &held, "Exited", 0.into()));
    must(
        &fixture,
        check_host_with(&fixture, true, &traces(&fixture, 1)),
    );
    let reason = must_not(&fixture, "a released job", prove(&fixture, &held));
    if !reason.contains("was released") {
        fixture.fail(format!("refused for another reason: {reason}"));
    }
    not_reused(&fixture, &held);
    remove(&fixture);
}

/// `--die-with-parent` is meant to have the kernel end the job with its supervisor. What is observed is only that the job is
/// over after the controller has recovered, without anybody waiting for its end in between. Whether the kernel or the
/// recovery ended a process is not told apart.
#[test]
fn nothing_of_a_job_outlives_its_supervisor() {
    let _one = one();
    let (fixture, mut child, held) = launch(FAR, &known());
    let stopped = must(&fixture, Stopped::new(&fixture, &child, &held));
    must(&fixture, stopped.lose_supervisor(&fixture));
    drop(stopped);
    failed(&fixture, &mut child);
    let (supervisor, seen) = held.supervisor();
    if must(&fixture, life(supervisor, &seen.started)) != Life::Reaped {
        fixture.fail("the controller did not reap its supervisor");
    }
    must(&fixture, accept(&fixture, &held, "Unseen"));
    not_reused(&fixture, &held);
    remove(&fixture);
}

/// The record of a lost supervisor names the group of somebody else. Nobody there is signalled, and the outcome stays
/// uncertain, although the job itself has demonstrably ended.
#[test]
fn job_with_a_forged_record_stays_uncertain_and_nobody_else_is_signalled() {
    let _one = one();
    let (fixture, mut child, held) = launch(FAR, &known());
    let place = fixture.root.join("stranger");
    fs::create_dir(&place).unwrap();
    let (stem, release) = (place.join("life"), place.join("release"));
    let mut stranger = Command::new(fixture.root.join("bin/f1-probe"))
        .arg("--worker")
        .arg(&stem)
        .arg("stranger")
        .arg(&release)
        .env_clear()
        .env("HOME", fixture.root.join("home"))
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let started = must(&fixture, start_time(stranger.id()));
    let beats = place.join("life.stranger");
    must(&fixture, moves(&beats));

    let stopped = must(&fixture, Stopped::new(&fixture, &child, &held));
    let file = fixture.execution().join("child");
    let mut record: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    record["group"] = stranger.id().into();
    fs::write(&file, record.to_string()).unwrap();
    must_not(&fixture, "a forged record", identify(&fixture, child.id()));
    must(&fixture, stopped.lose_supervisor(&fixture));
    drop(stopped);
    let said = failed(&fixture, &mut child);

    let outcome = outcome(&fixture);
    let reason = outcome["result"]["uncertain"]["reason"].as_str();
    let uncertain = reason.is_some_and(|reason| reason.contains("still has processes"));
    if !uncertain
        || outcome["disposition"] != "held"
        || fixture.execution().join("exit.json").exists()
    {
        fixture.fail(format!("it is not uncertain: {outcome}\n{said}"));
    }
    // The job is gone, which the driver knows from its own evidence. That makes no result of it.
    must(&fixture, prove(&fixture, &held));
    let reason = must_not(
        &fixture,
        "an uncertain outcome",
        accept(&fixture, &held, "Unseen"),
    );
    if !reason.contains("unexpected outcome") {
        fixture.fail(format!("refused for another reason: {reason}"));
    }
    not_reused(&fixture, &held);

    if must(&fixture, life(stranger.id(), &started)) != Life::Running {
        fixture.fail("the stranger was signalled");
    }
    must(&fixture, moves(&beats));
    fs::File::create_new(&release).unwrap();
    // Only a worker that saw its release has the code 0.
    if stranger.wait().unwrap().code() != Some(0) {
        fixture.fail("the stranger did not end by its release");
    }
    remove(&fixture);
}

#[test]
fn unsupported_lifecycles_are_refused_before_anything_starts() {
    let _one = one();
    let prepared = |lifecycle: Option<u32>| {
        let root = root();
        prepare_job(root.clone(), root, lifecycle)
    };
    // Another boundary, which could claim anything.
    let fixture = prepared(Some(FAR));
    let other = fixture.root.join("bin/other");
    let invoked = fixture.root.join("invoked");
    let script = format!("#!/bin/sh\n: > '{}'\nexit 1\n", invoked.display());
    fs::write(&other, script).unwrap();
    fs::set_permissions(&other, fs::Permissions::from_mode(0o700)).unwrap();
    let mut child = start(&fixture, Launcher::Direct, None, Some(&other));
    refused_before_start(&fixture, &mut child, "needs the real boundary", true);
    if invoked.exists() {
        fixture.fail("the boundary was started");
    }
    remove(&fixture);

    let fixture = prepared(Some(FAR + 1));
    let mut child = start(&fixture, Launcher::Direct, None, None);
    refused_before_start(&fixture, &mut child, "is not allowed", true);
    remove(&fixture);

    let fixture = prepared(Some(FAR));
    cancel(&fixture);
    let mut child = start(&fixture, Launcher::Direct, None, None);
    refused_before_start(&fixture, &mut child, "cancelled before it began", true);
    remove(&fixture);

    // There is nothing to collect, and collecting launches nothing.
    for (lifecycle, reason) in [(Some(FAR), "nothing to collect"), (None, "only observed")] {
        let fixture = prepared(lifecycle);
        let mut child = start(&fixture, Launcher::Collect, None, None);
        refused_before_start(&fixture, &mut child, reason, false);
        remove(&fixture);
    }
}

fn member(process: u32, group: u32) -> Member {
    Member {
        process,
        group,
        started: format!("{process}00"),
    }
}

#[test]
fn lives_are_told_apart() {
    // The name can contain anything. The 22nd field is the start.
    let stat = |state: &str| format!("7 (a) Z (b) {state} 1 7 7{} 700 0", " 0".repeat(15));
    for (state, life, over) in [
        ("R", Life::Running, false),
        ("S", Life::Running, false),
        ("t", Life::Running, false),
        ("T", Life::Stopped, false),
        ("X", Life::Terminated, true),
        ("Z", Life::Zombie, true),
    ] {
        let found = classify(&stat(state), "700").unwrap();
        assert_eq!((found, found.over()), (life, over), "{state}");
        // Somebody else has the number now.
        assert_eq!(classify(&stat(state), "701").unwrap(), Life::Reaped);
    }
    for unreadable in ["", "7 (a) R 1", &stat("?")] {
        assert!(classify(unreadable, "700").is_err(), "{unreadable}");
    }
}

#[test]
fn only_the_group_of_the_job_is_selected() {
    let members = [member(40, 40), member(41, 40), member(42, 42)];
    let everybody = |more: &[(u32, u32)]| -> Processes {
        let own = members.iter().map(|m| (m.process, m.group));
        let all = own.chain([(10, 9), (9, 9)]).chain(more.iter().copied());
        all.map(|(process, group)| (process, group, format!("{process}00")))
            .collect()
    };
    let driver = [10, 9];
    let found = selected(40, driver, &members, &everybody(&[])).unwrap();
    assert_eq!(found, BTreeSet::from([40, 41]));

    // Somebody unknown is in the group, or somebody of it is gone or was replaced.
    assert!(selected(40, driver, &members, &everybody(&[(50, 40)])).is_err());
    assert!(selected(40, driver, &members, &everybody(&[])[1..]).is_err());
    let mut replaced = everybody(&[]);
    replaced[1].2 = "1".into();
    assert!(selected(40, driver, &members, &replaced).is_err());
    // The driver, its group, and what is no group of a job.
    for (job, driver) in [(40, [40, 9]), (40, [10, 40]), (0, driver), (1, driver)] {
        assert!(selected(job, driver, &members, &everybody(&[])).is_err());
    }
    let with_driver = [member(40, 40), member(10, 40), member(42, 42)];
    let all: Processes = with_driver
        .iter()
        .map(|m| (m.process, m.group, m.started.clone()))
        .collect();
    assert!(selected(40, driver, &with_driver, &all).is_err());
    // No second worker, or one in a group of somebody else.
    assert!(selected(40, driver, &members[..2], &everybody(&[])).is_err());
    let elsewhere = [member(40, 40), member(41, 40), member(42, 43)];
    assert!(selected(40, driver, &elsewhere, &everybody(&[])).is_err());
}

#[test]
fn only_a_complete_end_by_the_fault_is_a_proof() {
    let members = [member(40, 40), member(41, 40), member(42, 42)];
    let lives = |last: Life| BTreeMap::from([(40, Life::Zombie), (41, Life::Reaped), (42, last)]);
    let empty = Scan::default();
    for over in [Life::Terminated, Life::Zombie, Life::Reaped] {
        judge(&members, &lives(over), &empty, None).unwrap();
    }
    for alive in [Life::Running, Life::Stopped] {
        assert!(judge(&members, &lives(alive), &empty, None).is_err());
    }
    let over = lives(Life::Reaped);
    let mut missing = over.clone();
    missing.remove(&42);
    assert!(judge(&members, &missing, &empty, None).is_err());
    assert!(judge(&[], &over, &empty, None).is_err());
    let inside = Scan {
        inside: BTreeSet::from([43]),
        ..Scan::default()
    };
    let unknown = Scan {
        unknown: BTreeSet::from([43]),
        ..Scan::default()
    };
    for scan in [inside, unknown] {
        assert!(judge(&members, &over, &scan, None).is_err(), "{scan:?}");
    }
    for otherwise in ["it was released", "it was rescued"] {
        assert!(judge(&members, &over, &empty, Some(otherwise)).is_err());
    }
}

#[test]
fn a_late_write_is_told_from_the_drivers_own() {
    let file = |bytes: &str, changed: i64| (1u64, changed, 0i64, bytes.as_bytes().to_vec());
    let before = Files::from([(PathBuf::from("own"), file("1\n", 1))]);
    let own = (PathBuf::from("poke2"), b"driver".to_vec());
    let after = |more: &[(&str, Content)]| {
        let mut after = before.clone();
        after.insert(own.0.clone(), file("driver", 2));
        after.extend(more.iter().map(|(path, file)| (path.into(), file.clone())));
        after
    };
    late(&before, &after(&[]), &own).unwrap();
    for (case, after) in [
        ("another beat", after(&[("own", file("1\n2\n", 2))])),
        ("the same bytes again", after(&[("own", file("1\n", 2))])),
        ("an answer", after(&[("own.saw2", file("", 2))])),
        ("a changed poke", after(&[("poke2", file("worker", 2))])),
        ("no poke", before.clone()),
    ] {
        assert!(late(&before, &after, &own).is_err(), "{case}");
    }
    let mut gone = after(&[]);
    gone.remove(Path::new("own"));
    assert!(late(&before, &gone, &own).is_err());
    // The poke was there before, so it is not only the driver's.
    assert!(late(&after(&[]), &after(&[]), &own).is_err());
}
