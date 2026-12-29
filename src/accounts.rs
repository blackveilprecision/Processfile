//! Which Claude Code login a turn uses, if the settings of the machine name several (§5).
//!
//! Each alias is the login directory `~/.claude-accounts/<alias>`. A ledger in the state directory remembers, across restarts,
//! which of them reached a usage limit, and until when. Nothing is reserved: turns may share an alias. A launch is bound to
//! its alias by `account.json` in its execution place, which `board` writes when it creates that place. The supervisor
//! checks the ledger once more before it claims the command, so a hold that became durable before then keeps it from
//! beginning.
//!
//! Only attempts with a binding, and only machines with `claude_accounts`, ever open the ledger.
//!
//! Lock order: `supervise` takes the lock of its place first, and then that of the ledger. Everything else here takes only
//! the lock of the ledger, and never a lock of a place while it holds it.

use crate::boundary::real;
use crate::cli;
use crate::fault;
use crate::git::Failure;
use crate::runtime::is_time;
use crate::settings::{self, ClaudeAccounts};
use crate::supervisor::{Gated, write_whole};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Within the state directory.
const DIRECTORY: &str = "accounts";
const LEDGER: &str = "ledger.json";
/// Within an execution place.
pub const BINDING: &str = "account.json";
/// What Claude Code keeps its login in.
pub const LOGIN: &str = ".credentials.json";

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    #[serde(default)]
    aliases: BTreeMap<String, Entry>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    /// How often the alias was released. A limit of a launch that was selected before is stale.
    #[serde(default)]
    generation: u64,
    #[serde(default)]
    hold: Option<Hold>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Hold {
    /// `None` if the reset is not known. Then it lasts until a release.
    until: Option<String>,
}

/// Which alias a launch uses. It holds no login, and nothing that leads to one but the name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub alias: String,
    pub generation: u64,
    /// The session that the turn continues.
    pub continues: Option<String>,
    /// The state directory of the engine, where the ledger is.
    pub state: PathBuf,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Choice {
    Eligible {
        alias: String,
        generation: u64,
    },
    /// Why none is, without any path.
    NoneEligible(String),
}

/// Seconds since 1970, now.
pub fn now() -> u64 {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    since.unwrap_or_default().as_secs()
}

fn ledger_file(state: &Path) -> PathBuf {
    state.join(DIRECTORY).join(LEDGER)
}

/// The lock of the ledger.
pub fn locked(state: &Path) -> Result<File, Failure> {
    let directory = state.join(DIRECTORY);
    fs::create_dir_all(&directory)?;
    let lock = File::create(directory.join("lock"))?;
    lock.lock()?;
    Ok(lock)
}

/// Missing is empty. Anything else that cannot be read, or holds a time that is not one, is damage and never empty.
fn read(state: &Path) -> Result<Ledger, Failure> {
    let file = ledger_file(state);
    let damaged = |why: String| -> Failure {
        let file = file.display();
        format!("{file} is damaged ({why}). Repair or remove it; until then no turn uses a Claude account").into()
    };
    let content = match fs::read(&file) {
        Ok(content) => content,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Ledger::default()),
        Err(e) => return Err(damaged(e.to_string())),
    };
    // A list would be read as the fields in order.
    let value: serde_json::Value =
        serde_json::from_slice(&content).map_err(|e| damaged(e.to_string()))?;
    if !value.is_object() {
        return Err(damaged("it is no object".into()));
    }
    let ledger: Ledger = serde_json::from_value(value).map_err(|e| damaged(e.to_string()))?;
    for (alias, entry) in &ledger.aliases {
        if let Some(Hold { until: Some(until) }) = &entry.hold
            && !is_time(until)
        {
            return Err(damaged(format!("the hold of `{alias}` has no time")));
        }
    }
    Ok(ledger)
}

fn write(state: &Path, ledger: &Ledger) -> Result<(), Failure> {
    write_whole(&ledger_file(state), ledger)
}

/// Both have passed `is_time`, or come from `cli::time` of a time before the year 10000, so neither is cut short.
fn later(a: &str, b: &str) -> bool {
    a.get(..19) > b.get(..19)
}

/// Whether the alias cannot be used now.
fn held(entry: Option<&Entry>, now: u64) -> bool {
    let hold = entry.and_then(|entry| entry.hold.as_ref());
    hold.is_some_and(|hold| match &hold.until {
        None => true,
        Some(until) => later(until, &cli::time(now)),
    })
}

fn choose(ledger: &Ledger, accounts: &ClaudeAccounts, now: u64) -> Choice {
    let candidates = accounts.candidates();
    for alias in &candidates {
        let entry = ledger.aliases.get(*alias);
        if !held(entry, now) {
            let generation = entry.map_or(0, |entry| entry.generation);
            let alias = alias.to_string();
            return Choice::Eligible { alias, generation };
        }
    }
    let reasons: Vec<_> = candidates
        .iter()
        .map(|alias| {
            let hold = ledger.aliases[*alias].hold.as_ref();
            match hold.and_then(|hold| hold.until.as_deref()) {
                Some(until) => format!("`{alias}` held until {until}"),
                None => format!("`{alias}` held, reset unknown"),
            }
        })
        .collect();
    let pinned = match accounts.pin {
        Some(_) => " (pinned)",
        None => "",
    };
    Choice::NoneEligible(reasons.join(", ") + pinned)
}

/// The first alias that is not held, in the order of the settings, or only the pinned one. Holds that have ended are
/// forgotten.
pub fn select(state: &Path, accounts: &ClaudeAccounts, now: u64) -> Result<Choice, Failure> {
    let _lock = locked(state)?;
    let mut ledger = read(state)?;
    let mut changed = false;
    for entry in ledger.aliases.values_mut() {
        if entry.hold.is_some() && !held(Some(entry), now) {
            entry.hold = None;
            changed = true;
        }
    }
    if changed {
        write(state, &ledger)?;
    }
    Ok(choose(&ledger, accounts, now))
}

/// The same, but it changes nothing, and creates nothing either.
pub fn peek(state: &Path, accounts: &ClaudeAccounts, now: u64) -> Result<Choice, Failure> {
    Ok(choose(&read(state)?, accounts, now))
}

fn refused(ledger: &Ledger, binding: &Binding, now: u64) -> bool {
    let entry = ledger.aliases.get(&binding.alias);
    held(entry, now) || entry.map_or(0, |entry| entry.generation) != binding.generation
}

/// Creates the execution place of a launch, with its binding, unless its alias is held or was released since it was
/// selected. A ledger that cannot be read refuses it as well, as it does at the claim. Any other failure is passed on. The
/// caller writes the request before it lets go of the lock that it gets.
pub fn board(state: &Path, binding: &Binding, place: &Path, now: u64) -> Result<Gated, Failure> {
    let lock = locked(state)?;
    match read(state) {
        Ok(ledger) if !refused(&ledger, binding, now) => {}
        Ok(_) | Err(_) => return Ok(Gated::Refused),
    }
    match fs::create_dir(place) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::AlreadyExists => return Ok(Gated::Exists),
        Err(e) => return Err(e.into()),
    }
    write_whole(&place.join(BINDING), binding)?;
    fault::point("account-placed");
    Ok(Gated::Created(lock))
}

/// The same test as `board`, at the claim of the command. The caller holds the lock of the ledger.
pub fn claimable(binding: &Binding, now: u64) -> Result<bool, Failure> {
    Ok(!refused(&read(&binding.state)?, binding, now))
}

/// Remembers that the alias of a launch has reached its usage limit, until `resets_at`. A time that is not one is an
/// unknown reset. A limit of a launch selected before the latest release, or with a reset that is over, is not recorded.
/// A hold is never shortened, so the same observation once more changes nothing.
pub fn hold(
    state: &Path,
    binding: &Binding,
    resets_at: Option<&str>,
    now: u64,
) -> Result<(), Failure> {
    let _lock = locked(state)?;
    let resets_at = resets_at.filter(|time| is_time(time));
    let mut ledger = read(state)?;
    let entry = ledger.aliases.get(&binding.alias).cloned();
    let entry = entry.unwrap_or_default();
    if entry.generation != binding.generation {
        return Ok(());
    }
    if resets_at.is_some_and(|time| !later(time, &cli::time(now))) {
        return Ok(());
    }
    let until = match (entry.hold.as_ref().map(|hold| &hold.until), resets_at) {
        (Some(None), _) | (_, None) => None,
        (Some(Some(old)), Some(new)) if later(old, new) => Some(old.clone()),
        (_, Some(new)) => Some(new.to_string()),
    };
    let hold = Some(Hold { until });
    if entry.hold == hold {
        return Ok(());
    }
    let generation = entry.generation;
    let entry = Entry { generation, hold };
    ledger.aliases.insert(binding.alias.clone(), entry);
    write(state, &ledger)?;
    fault::point("account-held");
    Ok(())
}

/// Makes the alias eligible again. A limit of a launch that was selected before is stale from now on.
pub fn release(state: &Path, alias: &str) -> Result<(), Failure> {
    let _lock = locked(state)?;
    let mut ledger = read(state)?;
    let entry = ledger.aliases.entry(alias.into()).or_default();
    entry.hold = None;
    entry.generation += 1;
    write(state, &ledger)
}

/// The binding of the launch in this place, if it has one.
pub fn binding(place: &Path) -> Result<Option<Binding>, Failure> {
    match fs::read(place.join(BINDING)) {
        Ok(content) => Ok(Some(serde_json::from_slice(&content)?)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// The login directory of the alias, without links. Only a directory of its own, directly below the root, with a login file
/// of its own counts. A link could lead to another login, or let another stage see this one.
pub fn confined(home: &Path, name: &str) -> Result<PathBuf, String> {
    let root = home.join(settings::ACCOUNTS);
    let directory = settings::login(home, name);
    let shown = format!("~/{}/{name}", settings::ACCOUNTS);
    let refuse = |why: &str| Err(format!("Claude account `{name}`: {shown} {why}"));
    match fs::symlink_metadata(&directory) {
        Ok(meta) if meta.is_dir() => {}
        Ok(meta) if meta.is_symlink() => return refuse("is a link, which is not supported"),
        Ok(_) => return refuse("is no directory"),
        Err(_) => return refuse("does not exist. Log in with `claude auth login` there"),
    }
    if real(&directory) != real(&root).join(name) {
        return refuse("leads somewhere else, which is not supported");
    }
    // `is_file` would follow a link.
    match fs::symlink_metadata(directory.join(LOGIN)) {
        Ok(meta) if meta.file_type().is_file() => Ok(real(&directory)),
        Ok(_) => refuse(&format!("has a {LOGIN} that is no file of its own")),
        Err(_) => refuse(&format!(
            "has no {LOGIN}. Log in with `claude auth login` there"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::sync::{Arc, Barrier};

    /// 2030-01-31T18:00:00Z
    const T: u64 = 1_896_112_800;

    fn pool(names: &[&str], pin: Option<&str>) -> ClaudeAccounts {
        ClaudeAccounts {
            order: names.iter().map(|name| name.to_string()).collect(),
            pin: pin.map(String::from),
        }
    }

    fn bound(state: &Path, alias: &str, generation: u64) -> Binding {
        Binding {
            alias: alias.into(),
            generation,
            continues: None,
            state: state.into(),
        }
    }

    fn eligible(choice: Choice) -> String {
        match choice {
            Choice::Eligible { alias, .. } => alias,
            Choice::NoneEligible(reason) => panic!("{reason}"),
        }
    }

    fn ledger_bytes(state: &Path) -> Option<Vec<u8>> {
        fs::read(ledger_file(state)).ok()
    }

    #[test]
    fn time_is_the_one_that_the_cli_names() {
        assert_eq!(cli::time(T), "2030-01-31T18:00:00Z");
        assert_eq!(cli::time(253_402_300_800), "10000-01-01T00:00:00Z");
    }

    #[test]
    fn order_and_pin_are_followed_and_holds_end() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let both = pool(&["a", "b"], None);
        assert_eq!(eligible(select(state, &both, T).unwrap()), "a");
        hold(state, &bound(state, "a", 0), Some(&cli::time(T + 60)), T).unwrap();
        assert_eq!(eligible(select(state, &both, T).unwrap()), "b");
        assert_eq!(eligible(peek(state, &both, T + 59).unwrap()), "b");
        // A pin never falls back.
        let pinned = pool(&["a", "b"], Some("a"));
        let Choice::NoneEligible(reason) = select(state, &pinned, T).unwrap() else {
            panic!()
        };
        assert_eq!(reason, "`a` held until 2030-01-31T18:01:00Z (pinned)");
        // At its end, it is over.
        assert_eq!(eligible(peek(state, &pinned, T + 60).unwrap()), "a");
        assert!(
            ledger_bytes(state)
                .unwrap()
                .windows(4)
                .any(|w| w == b"hold")
        );
        assert_eq!(eligible(select(state, &both, T + 60).unwrap()), "a");
        let read = read(state).unwrap();
        assert_eq!(read.aliases["a"].hold, None);
        // Without anything held, nothing is written.
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(eligible(peek(empty.path(), &both, T).unwrap()), "a");
        assert!(!empty.path().join(DIRECTORY).exists());
        select(empty.path(), &both, T).unwrap();
        assert_eq!(ledger_bytes(empty.path()), None);
    }

    #[test]
    fn holds_are_never_shortened_and_an_unknown_reset_wins() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let a = bound(state, "a", 0);
        let until = || {
            read(state).unwrap().aliases["a"]
                .hold
                .clone()
                .unwrap()
                .until
        };
        hold(state, &a, Some(&cli::time(T + 100)), T).unwrap();
        hold(state, &a, Some(&cli::time(T + 50)), T).unwrap();
        assert_eq!(until(), Some(cli::time(T + 100)));
        hold(state, &a, Some(&cli::time(T + 200)), T).unwrap();
        assert_eq!(until(), Some(cli::time(T + 200)));
        let before = ledger_bytes(state);
        hold(state, &a, Some(&cli::time(T + 200)), T).unwrap();
        assert_eq!(ledger_bytes(state), before);
        hold(state, &a, None, T).unwrap();
        assert_eq!(until(), None);
        hold(state, &a, Some(&cli::time(T + 900)), T).unwrap();
        assert_eq!(until(), None);
        assert!(held(
            read(state).unwrap().aliases.get("a"),
            u64::from(u32::MAX) * 2
        ));
    }

    #[test]
    fn a_reset_that_is_no_time_is_unknown() {
        for resets_at in ["10000-01-01T00:00:00Z", "garbage", "2030", "ü"] {
            let temp = tempfile::tempdir().unwrap();
            let state = temp.path();
            hold(state, &bound(state, "a", 0), Some(resets_at), T).unwrap();
            let ledger = read(state).unwrap();
            assert_eq!(ledger.aliases["a"].hold, Some(Hold { until: None }));
            for now in [0, u64::from(u32::MAX) * 2] {
                assert!(held(ledger.aliases.get("a"), now), "{resets_at}");
            }
        }
    }

    #[test]
    fn damaged_ledger_is_never_taken_for_empty() {
        let damaged = [
            "{".to_string(),
            "[]".into(),
            r#"{ "aliases": { "a": { "generation": 0, "hold": { "until": "2030" } } } }"#.into(),
            r#"{ "aliases": { "a": { "hold": { "until": "2030-01-31T18:00:00Zé" } } } }"#.into(),
            r#"{ "aliases": { "a": { "hold": { "until": "ü" } } } }"#.into(),
            r#"{ "aliases": { "a": { "hold": { "until": "10000-01-01T00:00:00Z" } } } }"#.into(),
            r#"{ "aliases": {}, "flights": [] }"#.into(),
        ];
        for content in damaged {
            let temp = tempfile::tempdir().unwrap();
            let state = temp.path();
            fs::create_dir(state.join(DIRECTORY)).unwrap();
            fs::write(ledger_file(state), &content).unwrap();
            let a = bound(state, "a", 0);
            let place = state.join("place");
            let errors = [
                select(state, &pool(&["a"], None), T).unwrap_err(),
                peek(state, &pool(&["a"], None), T).unwrap_err(),
                claimable(&a, T).unwrap_err(),
                hold(state, &a, None, T).unwrap_err(),
                release(state, "a").unwrap_err(),
            ];
            for error in errors {
                let error = error.to_string();
                assert!(
                    error.contains("ledger.json is damaged"),
                    "{content}: {error}"
                );
            }
            // The account was selected before, so this launch is only refused.
            let gated = board(state, &a, &place, T).unwrap();
            assert!(matches!(gated, Gated::Refused), "{content}: {gated:?}");
            assert!(!place.exists());
            assert_eq!(fs::read_to_string(ledger_file(state)).unwrap(), content);
        }
    }

    #[test]
    fn boarding_passes_on_failures_that_are_not_of_the_ledger() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let a = bound(state, "a", 0);
        // The place cannot be created.
        assert!(board(state, &a, &state.join("missing/place"), T).is_err());
        // There can be no lock.
        fs::remove_dir_all(state.join(DIRECTORY)).unwrap();
        fs::write(state.join(DIRECTORY), "").unwrap();
        let place = state.join("place");
        assert!(board(state, &a, &place, T).is_err());
        assert!(!place.exists());
    }

    #[test]
    fn limit_of_a_launch_selected_before_a_release_is_stale() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let Choice::Eligible { generation, .. } = select(state, &pool(&["a"], None), T).unwrap()
        else {
            panic!()
        };
        assert_eq!(generation, 0);
        release(state, "a").unwrap();
        hold(state, &bound(state, "a", 0), None, T).unwrap();
        assert_eq!(read(state).unwrap().aliases["a"].hold, None);
        hold(state, &bound(state, "a", 1), None, T).unwrap();
        assert_eq!(
            read(state).unwrap().aliases["a"].hold,
            Some(Hold { until: None })
        );
        release(state, "a").unwrap();
        let entry = &read(state).unwrap().aliases["a"];
        assert_eq!((entry.generation, &entry.hold), (2, &None));
    }

    #[test]
    fn reset_that_is_over_is_not_recorded_even_once_more() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let a = bound(state, "a", 0);
        hold(state, &a, Some(&cli::time(T)), T).unwrap();
        hold(state, &a, Some(&cli::time(T - 1)), T).unwrap();
        assert_eq!(ledger_bytes(state), None);
        hold(state, &a, Some(&cli::time(T + 2)), T).unwrap();
        let before = ledger_bytes(state);
        // The same observation, replayed after the hold has ended.
        hold(state, &a, Some(&cli::time(T + 2)), T + 2).unwrap();
        assert_eq!(ledger_bytes(state), before);
        let _lock = locked(state).unwrap();
        assert!(claimable(&a, T + 2).unwrap());
        drop(_lock);
        assert_eq!(
            eligible(select(state, &pool(&["a"], None), T + 2).unwrap()),
            "a"
        );
    }

    #[test]
    fn board_and_claim_agree() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path();
        let a = bound(state, "a", 0);
        let place = state.join("place");
        let Gated::Created(lock) = board(state, &a, &place, T).unwrap() else {
            panic!()
        };
        drop(lock);
        assert_eq!(binding(&place).unwrap(), Some(a.clone()));
        assert!(matches!(
            board(state, &a, &place, T).unwrap(),
            Gated::Exists
        ));
        assert_eq!(binding(&state.join("other")).unwrap(), None);
        assert!(claimable(&a, T).unwrap());
        hold(state, &a, Some(&cli::time(T + 10)), T).unwrap();
        let other = state.join("other");
        for (now, binding, allowed) in [
            (T, a.clone(), false),
            (T + 10, a.clone(), true),
            (T + 10, bound(state, "a", 1), false),
        ] {
            assert_eq!(claimable(&binding, now).unwrap(), allowed);
            let gated = board(state, &binding, &other, now).unwrap();
            assert_eq!(matches!(gated, Gated::Created(_)), allowed);
            assert_eq!(other.exists(), allowed);
            if allowed {
                fs::remove_dir_all(&other).unwrap();
            }
        }
    }

    #[test]
    fn only_a_login_of_its_own_below_the_root_is_confined() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = home.join(settings::ACCOUNTS);
        let outside = temp.path().join("outside");
        for directory in ["a", "b", "missing", "linked"] {
            fs::create_dir_all(root.join(directory)).unwrap();
        }
        fs::create_dir_all(&outside).unwrap();
        for directory in [root.join("a"), root.join("b"), outside.clone()] {
            fs::write(directory.join(LOGIN), "{}").unwrap();
        }
        symlink(&outside, root.join("out")).unwrap();
        symlink(root.join("b"), root.join("c")).unwrap();
        symlink(outside.join(LOGIN), root.join("linked").join(LOGIN)).unwrap();
        assert_eq!(confined(&home, "a").unwrap(), real(&root.join("a")));
        for name in ["out", "c", "linked", "missing", "none"] {
            let error = confined(&home, name).unwrap_err();
            assert!(
                error.starts_with(&format!("Claude account `{name}`: ")),
                "{error}"
            );
            assert!(!error.contains("{}"), "{error}");
        }
        // The root itself may be a link.
        let moved = temp.path().join("moved");
        fs::create_dir(&moved).unwrap();
        fs::rename(&root, moved.join("accounts")).unwrap();
        symlink(moved.join("accounts"), &root).unwrap();
        assert_eq!(
            confined(&home, "a").unwrap(),
            real(&moved.join("accounts/a"))
        );
    }

    #[test]
    fn concurrent_selections_and_holds_keep_the_ledger_whole() {
        let temp = tempfile::tempdir().unwrap();
        let state: Arc<PathBuf> = Arc::new(temp.path().into());
        let barrier = Arc::new(Barrier::new(8));
        let threads: Vec<_> = (0..8u64)
            .map(|n| {
                let (state, barrier) = (state.clone(), barrier.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    let both = pool(&["a", "b"], None);
                    let alias =
                        eligible(select(&state, &both, T).unwrap_or_else(|e| panic!("{e}")));
                    let binding = bound(&state, &alias, 0);
                    let place = state.join(format!("place-{n}"));
                    let _ = board(&state, &binding, &place, T).unwrap();
                    hold(&state, &bound(&state, "a", 0), Some(&cli::time(T + n)), T).unwrap();
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        let ledger = read(&state).unwrap();
        assert_eq!(
            ledger.aliases["a"].hold,
            Some(Hold {
                until: Some(cli::time(T + 7))
            })
        );
    }
}
