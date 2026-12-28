//! Admission for serial executions sharing one state directory.
use crate::config::{Check, Resources};
use crate::engine::End;
use crate::executor::run_directory;
use crate::git::Failure;
use crate::settings::Settings;
use crate::supervisor::{self, write_whole};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Demand {
    cpus: u64,
    memory: u64,
    disk: u64,
}

impl Demand {
    fn from_resources(r: &Resources) -> Self {
        Self {
            cpus: r.cpus.map_or(0, |n| n.get().into()),
            memory: r.memory.map_or(0, |s| s.0),
            disk: r.disk.map_or(0, |s| s.0),
        }
    }

    pub fn of(check: &Check) -> Self {
        check
            .requires
            .as_ref()
            .map_or_else(Self::default, |r| Self::from_resources(&r.resources))
    }

    pub fn peak(self, other: Self) -> Self {
        Self {
            cpus: self.cpus.max(other.cpus),
            memory: self.memory.max(other.memory),
            disk: self.disk.max(other.disk),
        }
    }

    fn add(&mut self, other: Self) {
        self.cpus = self.cpus.saturating_add(other.cpus);
        self.memory = self.memory.saturating_add(other.memory);
        self.disk = self.disk.saturating_add(other.disk);
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Refusal {
    Setup(String),
    Capacity(String),
}

impl Refusal {
    pub fn reason(&self) -> String {
        match self {
            Self::Setup(s) => format!("setup: {s}"),
            Self::Capacity(s) => format!("no capacity: {s}"),
        }
    }
    pub fn end(self) -> End {
        match self {
            Self::Setup(_) => End::Blocked(self.reason()),
            Self::Capacity(s) => End::NoCapacity(s),
        }
    }
    pub fn withdrawn(name: &str) -> Self {
        Self::Capacity(format!(
            "the pending launch of `{name}` was withdrawn while the run was interrupted, and its reservation given up"
        ))
    }
}

const HEADROOM: u64 = 256 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Space {
    total: u64,
    free: u64,
}

fn disk(text: &str) -> Option<Space> {
    let mut fields = text.lines().nth(1)?.split_whitespace();
    let total = fields.nth(1)?.parse::<u64>().ok()?.checked_mul(1024)?;
    let free = fields.nth(1)?.parse::<i64>().ok()?.max(0) as u64;
    Some(Space {
        total,
        free: free.checked_mul(1024)?,
    })
}

#[cfg(any(test, feature = "faults", target_os = "linux"))]
fn memory(text: &str) -> Option<Space> {
    let bytes = |key: &str| {
        let mut fields = text
            .lines()
            .find_map(|l| l.strip_prefix(key))?
            .split_whitespace();
        let n = fields.next()?.parse::<u64>().ok()?;
        (fields.next()? == "kB").then_some(n)?.checked_mul(1024)
    };
    Some(Space {
        total: bytes("MemTotal:")?,
        free: bytes("MemAvailable:")?,
    })
}

#[cfg(any(test, feature = "faults", target_os = "linux"))]
fn cpu(before: &str, after: &str, total: u64) -> Option<Space> {
    fn sample(text: &str) -> Option<(u64, u64, u64)> {
        let mut lines = text.lines();
        let ticks = lines
            .next()?
            .strip_prefix("cpu ")?
            .split_whitespace()
            .take(8)
            .map(str::parse::<u64>)
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        let host = lines
            .take_while(|l| {
                l.strip_prefix("cpu")
                    .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit()))
            })
            .count();
        let all = ticks.iter().try_fold(0u64, |sum, n| sum.checked_add(*n))?;
        Some((host as u64, all, ticks.get(3)?.checked_add(*ticks.get(4)?)?))
    }
    let (old, first, idle) = sample(before)?;
    let (host, last, rest) = sample(after)?;
    let elapsed = last.checked_sub(first)?;
    let busy = elapsed.checked_sub(rest.checked_sub(idle)?)?;
    if host == 0 || old != host || elapsed == 0 {
        return None;
    }
    let used = (busy as f64 / elapsed as f64 * host as f64).round() as u64;
    Some(Space {
        total,
        free: total.min(host.saturating_sub(used)),
    })
}

#[cfg(any(test, target_os = "macos"))]
fn top(text: &str, total: u64) -> Option<Space> {
    let line = text.lines().rev().find(|l| l.starts_with("CPU usage:"))?;
    let idle = line
        .trim_end()
        .strip_suffix("% idle")?
        .split_whitespace()
        .last()?
        .parse::<f64>()
        .ok()?;
    if !(0.0..=100.0).contains(&idle) {
        return None;
    }
    Some(Space {
        total,
        free: total.saturating_sub(((100. - idle) * total as f64 / 100.).round() as u64),
    })
}

#[cfg(any(test, target_os = "macos"))]
fn vm_stat(text: &str, total: u64) -> Option<Space> {
    let page = text
        .lines()
        .next()?
        .split("page size of ")
        .nth(1)?
        .split_whitespace()
        .next()?
        .parse::<u64>()
        .ok()?;
    let pages = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key))?
            .trim()
            .trim_end_matches('.')
            .parse::<u64>()
            .ok()
    };
    let available = pages("Pages free:")?.checked_add(pages("Pages inactive:")?)?;
    Some(Space {
        total,
        free: available.checked_mul(page)?,
    })
}

fn output(command: &mut Command) -> Option<String> {
    let result = command.env("LC_ALL", "C").output().ok()?;
    result
        .status
        .success()
        .then(|| String::from_utf8(result.stdout).ok())?
}

fn measure(home: &Path, resource: &str) -> Option<Space> {
    #[cfg(test)]
    if resource == "disk"
        && let Ok(df) = fs::read_to_string(home.join("test-df"))
    {
        return disk(&df);
    }
    #[cfg(feature = "faults")]
    if let Some(path) = std::env::var_os("PROCESSFILE_MEASURES") {
        let read = |name: &str| fs::read_to_string(Path::new(&path).join(name)).ok();
        return match resource {
            "disk" => disk(&read("df")?),
            "memory" => memory(&read("meminfo")?),
            _ => cpu(
                &read("before")?,
                &read("after")?,
                read("cpus")?.trim().parse().ok()?,
            ),
        };
    }
    match resource {
        "disk" => disk(&output(Command::new("df").arg("-Pk").arg(home))?),
        #[cfg(target_os = "linux")]
        "memory" => memory(&fs::read_to_string("/proc/meminfo").ok()?),
        #[cfg(target_os = "macos")]
        "memory" => vm_stat(
            &output(&mut Command::new("vm_stat"))?,
            output(Command::new("sysctl").args(["-n", "hw.memsize"]))?
                .trim()
                .parse()
                .ok()?,
        ),
        _ => {
            let total = std::thread::available_parallelism().ok()?.get() as u64;
            #[cfg(target_os = "linux")]
            {
                let before = fs::read_to_string("/proc/stat").ok()?;
                std::thread::sleep(std::time::Duration::from_millis(500));
                cpu(&before, &fs::read_to_string("/proc/stat").ok()?, total)
            }
            #[cfg(target_os = "macos")]
            {
                top(
                    &output(Command::new("top").args(["-l", "2", "-n", "0", "-s", "1"]))?,
                    total,
                )
            }
        }
    }
}

#[derive(Default)]
struct Reserved {
    declared: Demand,
    remaining_disk: u64,
    own_written: u64,
}

fn judge(
    need: Demand,
    cap: Demand,
    held: Reserved,
    mut read: impl FnMut(&str) -> Option<Space>,
) -> Result<(), Refusal> {
    let reserved = held.declared;
    let mut wait = Ok(());
    for (name, n, limit, taken, headroom, remaining, written) in [
        (
            "CPU",
            need.cpus,
            cap.cpus,
            reserved.cpus,
            0,
            reserved.cpus,
            0,
        ),
        (
            "memory",
            need.memory,
            cap.memory,
            reserved.memory,
            0,
            reserved.memory,
            0,
        ),
        (
            "disk",
            need.disk,
            cap.disk,
            reserved.disk,
            HEADROOM,
            held.remaining_disk,
            held.own_written,
        ),
    ] {
        if n == 0 {
            continue;
        }
        let Space { total, free } = read(name)
            .filter(|s| s.total > 0 && s.free <= s.total)
            .ok_or_else(|| Refusal::Setup(format!("cannot measure {name}")))?;
        let detail = format!(
            "{name}: need {n}, free {free}, reserved {taken}, total {total}, headroom {headroom}, cap {}",
            if limit == 0 {
                "none".into()
            } else {
                limit.to_string()
            }
        );
        if n > total.saturating_sub(headroom) || (limit != 0 && n > limit) {
            return Err(Refusal::Setup(detail));
        }
        // Free space already reflects written bytes. Caps still cover full claims.
        let required = n.saturating_sub(written) + headroom;
        if required > free
            || remaining > free.saturating_sub(required)
            || (limit != 0 && n > limit.saturating_sub(taken))
        {
            wait = Err(Refusal::Capacity(detail));
        }
    }
    wait
}

#[derive(Serialize, Deserialize)]
struct Reservation {
    attempt: u32,
    demand: Demand,
    baseline: u64,
}

impl Reservation {
    fn written(&self, directory: &Path) -> u64 {
        size(directory)
            .unwrap_or(0)
            .saturating_sub(self.baseline)
            .min(self.demand.disk)
    }
}

fn size(directory: &Path) -> Option<u64> {
    #[cfg(test)]
    if let Ok(value) = fs::read_to_string(directory.join("test-size")) {
        return value.parse().ok();
    }
    output(Command::new("du").arg("-skx").arg(directory))?
        .split_whitespace()
        .next()?
        .parse::<u64>()
        .ok()?
        .checked_mul(1024)
}

fn reclaim(home: &Path, run: &str, attempt: u32, path: &Path) -> Result<bool, Failure> {
    let directory = run_directory(home, run);
    let lock = File::open(directory.join("lock"))?;
    if lock.try_lock().is_err() {
        return Ok(false);
    }
    for entry in fs::read_dir(directory.join("attempts").join(attempt.to_string()))? {
        let entry = entry?;
        let place = entry.path();
        if entry.file_type()?.is_dir()
            && place.join("request.json").try_exists()?
            && !place.join("exit.json").try_exists()?
            && !supervisor::forestall(&place)?
        {
            return Ok(false);
        }
    }
    fs::remove_file(path)?;
    Ok(true)
}

pub(crate) struct Admission<'a> {
    home: &'a Path,
    run: &'a str,
    attempt: u32,
    required: Demand,
    current: Demand,
    admitted: bool,
}

impl<'a> Admission<'a> {
    pub fn new(home: &'a Path, run: &'a str, attempt: u32, required: Demand) -> Self {
        Self {
            home,
            run,
            attempt,
            required,
            current: Demand::default(),
            admitted: false,
        }
    }

    fn lock(&self) -> Result<(File, PathBuf), Failure> {
        let ledger = self.home.join("reservations");
        fs::create_dir_all(&ledger)?;
        let lock = File::create(ledger.join("lock"))?;
        lock.lock()?;
        Ok((lock, ledger.join(format!("{}.json", self.run))))
    }

    fn previous(&self, path: &Path) -> Result<Option<Reservation>, Failure> {
        if !path.try_exists()? {
            return Ok(None);
        }
        let old: Reservation = serde_json::from_slice(&fs::read(path)?)?;
        Ok((old.attempt == self.attempt && old.demand.disk > 0).then_some(old))
    }

    fn reservation(&self, previous: Option<Reservation>, demand: Demand) -> Reservation {
        let baseline = previous.map(|old| old.baseline);
        let baseline = baseline.unwrap_or_else(|| {
            if demand.disk == 0 {
                0
            } else {
                size(&run_directory(self.home, self.run)).unwrap_or(u64::MAX)
            }
        });
        Reservation {
            attempt: self.attempt,
            demand,
            baseline,
        }
    }

    pub fn restore(&mut self, active: Demand) -> Result<(), Failure> {
        let demand = self.required.peak(active);
        if demand != Demand::default() {
            let (_lock, path) = self.lock()?;
            write_whole(&path, &self.reservation(self.previous(&path)?, demand))?;
            // The running check needs its full reservation until collected.
            // Its advisory demand must not become a prerequisite of later work.
            self.current = self.required;
        }
        Ok(())
    }

    pub fn admit(&mut self) -> Result<Result<(), Refusal>, Failure> {
        if self.admitted {
            return Ok(Ok(()));
        }
        let result = self.reserve(self.required)?;
        self.admitted = result.is_ok();
        Ok(result)
    }

    pub fn extend(&mut self, extra: Demand) -> Result<Result<(), Refusal>, Failure> {
        if extra == Demand::default() {
            return Ok(Ok(()));
        }
        self.reserve(self.current.peak(extra))
    }

    fn reserve(&mut self, demand: Demand) -> Result<Result<(), Refusal>, Failure> {
        if demand == Demand::default() {
            return Ok(Ok(()));
        }
        let (_lock, path) = self.lock()?;
        let mut held = Reserved::default();
        for entry in fs::read_dir(path.parent().unwrap())? {
            let other = entry?.path();
            if path == other || other.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let run = other
                .file_stem()
                .and_then(|s| s.to_str())
                .ok_or("invalid reservation")?;
            let record: Reservation = serde_json::from_slice(&fs::read(&other)?)?;
            if reclaim(self.home, run, record.attempt, &other).unwrap_or(false) {
                continue;
            }
            held.declared.add(record.demand);
            if demand.disk > 0 && record.demand.disk > 0 {
                let written = record.written(&run_directory(self.home, run));
                held.remaining_disk = held
                    .remaining_disk
                    .saturating_add(record.demand.disk - written);
            }
        }
        let previous = self.previous(&path)?;
        if demand.disk > 0
            && let Some(old) = &previous
        {
            // Only the existing reservation can give credit toward an extension.
            held.own_written = old.written(&run_directory(self.home, self.run));
        }
        let cap = Demand::from_resources(&Settings::read(self.home)?.capacity);
        if let Err(reason) = judge(demand, cap, held, |name| measure(self.home, name)) {
            return Ok(Err(reason));
        }
        write_whole(&path, &self.reservation(previous, demand))?;
        self.current = demand;
        Ok(Ok(()))
    }

    pub fn release(&self) -> Result<(), Failure> {
        if self.current != Demand::default()
            || self
                .home
                .join(format!("reservations/{}.json", self.run))
                .try_exists()?
        {
            let (_lock, path) = self.lock()?;
            if path.try_exists()? {
                fs::remove_file(path)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measurements() {
        let before = "cpu  1 0 0 0 0\ncpu0\ncpu1";
        let after = "cpu  3 0 0 1 1\ncpu0\ncpu1";
        assert_eq!(cpu(before, after, 2), Some(Space { total: 2, free: 1 }));
        assert_eq!(
            top(
                "CPU usage: 100% idle\nCPU usage: 20% user, 5% sys, 75% idle",
                4
            )
            .unwrap()
            .free,
            3
        );
        assert_eq!(
            top("CPU usage: 20% user, 5% sys, 75% idle \n", 4),
            Some(Space { total: 4, free: 3 })
        );
        assert_eq!(
            top(
                "CPU usage: 100% idle \nCPU usage: 20% user, 5% sys, 75% idle \n",
                4
            ),
            Some(Space { total: 4, free: 3 })
        );
        assert_eq!(
            memory("MemTotal: 10 kB\nMemAvailable: 5 kB").unwrap().free,
            5120
        );
        assert_eq!(vm_stat("Mach Virtual Memory Statistics: (page size of 4096 bytes)\nPages free: 3.\nPages inactive: 2.",40960).unwrap().free,20480);
        assert_eq!(disk("header\n/dev/a 10 4 6 40% /").unwrap().free, 6144);
        for bad in [
            cpu("bad", after, 1),
            top("bad", 1),
            memory("bad"),
            vm_stat("bad", 1),
            disk("bad"),
        ] {
            assert!(bad.is_none())
        }
    }

    #[test]
    fn host_sources() {
        for name in ["CPU", "memory", "disk"] {
            assert!(measure(Path::new("."), name).is_some(), "{name}");
        }
    }

    #[test]
    fn setup_and_pressure() {
        let none = Demand::default();
        let read = |_: &str| {
            Some(Space {
                total: HEADROOM + 10,
                free: 0,
            })
        };
        for need in [
            Demand { cpus: 2, ..none },
            Demand { memory: 2, ..none },
            Demand { disk: 2, ..none },
        ] {
            let wait = judge(need, none, Reserved::default(), read).unwrap_err();
            assert!(wait.reason().starts_with("no capacity:"));
            assert!(matches!(wait.end(), End::NoCapacity(_)));
            let cap = Demand {
                cpus: 1,
                memory: 1,
                disk: 1,
            };
            let setup = judge(need, cap, Reserved::default(), read).unwrap_err();
            assert!(setup.reason().starts_with("setup:"));
            assert!(matches!(setup.end(), End::Blocked(_)));
            for source in [None, Some(Space { total: 1, free: 1 })] {
                assert!(matches!(
                    judge(need, none, Reserved::default(), |_| source),
                    Err(Refusal::Setup(_))
                ));
            }
        }
        let need = Demand { disk: 10, ..none };
        let held = |written| Reserved {
            declared: need,
            remaining_disk: need.disk - written,
            own_written: 0,
        };
        let enough = |_: &str| {
            Some(Space {
                total: HEADROOM + 100,
                free: HEADROOM + 15,
            })
        };
        assert!(judge(need, none, held(5), enough).is_ok());
        assert!(matches!(
            judge(need, none, held(4), enough),
            Err(Refusal::Capacity(_))
        ));
        assert!(matches!(
            judge(need, none, held(0), |_| Some(Space {
                total: HEADROOM + 9,
                free: 0
            })),
            Err(Refusal::Setup(_))
        ));
    }

    #[test]
    fn disk_growth_across_restart_and_extension() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let _a = crate::executor::hold(home, "a").unwrap().unwrap();
        let _b = crate::executor::hold(home, "b").unwrap().unwrap();
        let size = run_directory(home, "a").join("test-size");
        let free = |mib: u64| {
            let kb = (HEADROOM >> 10) + (mib << 10);
            fs::write(
                home.join("test-df"),
                format!("header\n/dev/a 1048576 0 {kb} 0% /"),
            )
            .unwrap();
        };
        let disk = |mib: u64| Demand {
            disk: mib << 20,
            ..Demand::default()
        };
        let restart = || Admission::new(home, "a", 1, disk(100));
        free(120);
        fs::write(&size, (10_u64 << 20).to_string()).unwrap();
        restart().admit().unwrap().unwrap();

        free(60);
        fs::write(&size, (70_u64 << 20).to_string()).unwrap();
        let mut a = restart();
        a.admit().unwrap().unwrap();
        let mut b = Admission::new(home, "b", 1, disk(20));
        assert!(matches!(
            b.extend(disk(21)).unwrap(),
            Err(Refusal::Capacity(_))
        ));
        b.admit().unwrap().unwrap();
        restart().admit().unwrap().unwrap();
        assert!(matches!(
            a.extend(disk(101)).unwrap(),
            Err(Refusal::Capacity(_))
        ));
        fs::write(home.join("settings.yaml"), "capacity: { disk: 119MiB }").unwrap();
        assert!(matches!(
            restart().admit().unwrap(),
            Err(Refusal::Capacity(_))
        ));
        b.release().unwrap();
        assert!(matches!(
            a.extend(disk(120)).unwrap(),
            Err(Refusal::Setup(_))
        ));
        fs::remove_file(home.join("settings.yaml")).unwrap();
        assert!(matches!(
            Admission::new(home, "a", 2, disk(100)).admit().unwrap(),
            Err(Refusal::Capacity(_))
        ));
        fs::write(&size, "unknown").unwrap();
        assert!(matches!(
            restart().admit().unwrap(),
            Err(Refusal::Capacity(_))
        ));
        fs::write(&size, (70_u64 << 20).to_string()).unwrap();
        a.extend(disk(120)).unwrap().unwrap();

        // Growth beyond the existing claim cannot fund a larger extension.
        fs::write(&size, (150_u64 << 20).to_string()).unwrap();
        free(10);
        assert!(matches!(
            a.extend(disk(131)).unwrap(),
            Err(Refusal::Capacity(_))
        ));
        a.extend(disk(130)).unwrap().unwrap();
    }

    #[test]
    fn ledger_counts_only_live_reservations() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let hold = crate::executor::hold(home, "a").unwrap().unwrap();
        fs::create_dir_all(run_directory(home, "a").join("attempts/1")).unwrap();
        fs::write(home.join("settings.yaml"), "capacity: { memory: 1MiB }").unwrap();
        let demand = Demand {
            memory: 1 << 20,
            ..Demand::default()
        };
        let mut a = Admission::new(home, "a", 1, demand);
        let mut b = Admission::new(home, "b", 1, demand);
        a.admit().unwrap().unwrap();
        assert!(matches!(b.admit().unwrap(), Err(Refusal::Capacity(_))));
        a.release().unwrap();
        b.admit().unwrap().unwrap();
        b.release().unwrap();
        a.restore(demand).unwrap();
        drop(hold);
        b.extend(demand).unwrap().unwrap();
        assert!(!home.join("reservations/a.json").exists());
    }
}
