//! Sends standard error to a log file that survives window manager restarts.
//!
//! The file descriptor is shared with launched applications. A pipe would make
//! them receive SIGPIPE if KawaraWM crashed, so the file is attached directly.

use crate::clock::LocalTime;
use std::{
    env,
    fs::{self, OpenOptions},
    io::Write,
    os::fd::AsRawFd,
    path::PathBuf,
    sync::OnceLock,
};

const ROTATE_AT_START: u64 = 2 * 1024 * 1024;
const ROTATE_WHILE_RUNNING: u64 = 8 * 1024 * 1024;

static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();

pub fn state_dir() -> Option<PathBuf> {
    env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|home| home.join(".local/state"))
        })
        .map(|state| state.join("kawarawm"))
}

pub fn path() -> Option<&'static PathBuf> {
    PATH.get().and_then(Option::as_ref)
}

fn attach(path: &PathBuf) -> std::io::Result<()> {
    let file = OpenOptions::new().create(true).append(true).open(path)?;
    // dup2 replaces descriptor 2 atomically; the original file handle is closed afterwards.
    if unsafe { libc::dup2(file.as_raw_fd(), libc::STDERR_FILENO) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Redirects standard error unless `KAWARAWM_LOG=stderr`, and records panics with a backtrace.
pub fn init() {
    let target = env::var("KAWARAWM_LOG").unwrap_or_default();
    let path = match target.as_str() {
        "stderr" => None,
        "" => state_dir().map(|dir| dir.join("kawarawm.log")),
        custom => Some(PathBuf::from(custom)),
    };
    let path = path.filter(|path| {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if fs::metadata(path).is_ok_and(|meta| meta.len() > ROTATE_AT_START) {
            let _ = fs::rename(path, path.with_extension("log.old"));
        }
        attach(path).is_ok()
    });
    PATH.get_or_init(|| path);
    eprintln!(
        "=== KawaraWM {} started {} (pid {}) ===",
        env!("CARGO_PKG_VERSION"),
        LocalTime::now().log_stamp(),
        std::process::id()
    );
    std::panic::set_hook(Box::new(|info| {
        let backtrace = std::backtrace::Backtrace::force_capture();
        let mut stderr = std::io::stderr().lock();
        let _ = writeln!(
            stderr,
            "[{}] KawaraWM panicked: {info}\n{backtrace}",
            LocalTime::now().log_stamp()
        );
    }));
}

/// Starts a fresh file when the log grows too large during a long session.
pub fn rotate_if_needed() {
    let Some(path) = path() else { return };
    if fs::metadata(path).is_ok_and(|meta| meta.len() > ROTATE_WHILE_RUNNING) {
        let _ = fs::rename(path, path.with_extension("log.old"));
        let _ = attach(path);
    }
}

/// Writes a timestamped line to the log.
#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => {
        eprintln!("[{}] {}", $crate::clock::LocalTime::now().log_stamp(), format_args!($($arg)*))
    };
}
