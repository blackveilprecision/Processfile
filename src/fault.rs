//! Points at which a test can end this program as abruptly as a crash does. Only the Cargo feature `faults` makes them do
//! anything.

/// The variable that names the point. `merge-moved` is that point, and `#7` the seventh one that the engine reaches,
/// whichever it is. Points of a supervisor, which runs besides the engine, are only found by their names.
pub const VARIABLE: &str = "PROCESSFILE_FAULT";

#[cfg(not(feature = "faults"))]
#[inline(always)]
pub fn point(_name: &str) {}

#[cfg(feature = "faults")]
pub fn point(name: &str) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static REACHED: AtomicU32 = AtomicU32::new(0);
    let Ok(wanted) = std::env::var(VARIABLE) else {
        return;
    };
    let number = match name.starts_with("supervisor-") {
        true => 0,
        false => REACHED.fetch_add(1, Ordering::SeqCst) + 1,
    };
    if wanted == name || wanted == format!("#{number}") {
        eprintln!("killed at {name} (#{number})");
        let process = std::process::id().to_string();
        let _ = std::process::Command::new("kill")
            .args(["-s", "KILL", &process])
            .status();
        // Nothing after this point may happen, even if the signal takes a moment.
        loop {
            std::thread::park();
        }
    }
}

pub(crate) fn pause(directory: &std::path::Path) {
    if cfg!(feature = "faults")
        && let Some(name) = directory.file_name().and_then(|s| s.to_str())
        && std::env::var("PROCESSFILE_PAUSE").ok() == Some(format!("supervisor-started:{name}"))
        && let Some(file) = std::env::var_os("PROCESSFILE_PAUSE_FILE")
    {
        while directory.exists() && !std::path::Path::new(&file).exists() {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}

pub(crate) fn no_boundary(name: &str) -> bool {
    cfg!(feature = "faults") && std::env::var("PROCESSFILE_NO_BOUNDARY").as_deref() == Ok(name)
}
