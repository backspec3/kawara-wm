//! Notices when the configuration file is saved, so changes apply without Super+Alt+R.
//!
//! The folder is watched rather than the file: editors and other programs often save by
//! writing a new file and renaming it over the old one, which a watch on the file misses.
//! When the path is a symbolic link, the folder of the file it points to is watched too.

use std::{
    ffi::OsString,
    fs,
    mem::MaybeUninit,
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

use rustix::{
    event::{poll, PollFd, PollFlags, Timespec},
    fs::inotify::{self, CreateFlags, ReadFlags, WatchFlags},
    io::Errno,
};

/// How long the file must stay quiet before it is read: one save can be several writes.
const SETTLE: Duration = Duration::from_millis(300);

/// Calls `changed` from a background thread after each save of the file at `path`.
pub fn start(path: PathBuf, changed: impl Fn() + Send + 'static) {
    thread::spawn(move || {
        if let Err(error) = run(&path, &changed) {
            crate::log!("not watching {} for changes: {error}", path.display());
        }
    });
}

fn run(path: &Path, changed: &dyn Fn()) -> Result<(), Errno> {
    let fd = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
    let flags = WatchFlags::CLOSE_WRITE | WatchFlags::MOVED_TO | WatchFlags::CREATE;
    let mut names: Vec<OsString> = Vec::new();
    for target in targets(path) {
        let (Some(folder), Some(name)) = (target.parent(), target.file_name()) else {
            continue;
        };
        if folder.as_os_str().is_empty() {
            continue;
        }
        let _ = fs::create_dir_all(folder);
        inotify::add_watch(&fd, folder, flags)?;
        names.push(name.to_owned());
    }
    if names.is_empty() {
        return Err(Errno::NOENT);
    }

    let mut buffer = [MaybeUninit::<u8>::uninit(); 4096];
    let mut pending = false;
    loop {
        let timeout = pending.then(|| Timespec {
            tv_sec: SETTLE.as_secs() as i64,
            tv_nsec: SETTLE.subsec_nanos().into(),
        });
        let mut poll_fd = [PollFd::new(&fd, PollFlags::IN)];
        match poll(&mut poll_fd, timeout.as_ref()) {
            Ok(0) => {
                pending = false;
                changed();
                continue;
            }
            Ok(_) => {}
            Err(Errno::INTR) => continue,
            Err(error) => return Err(error),
        }
        let mut reader = inotify::Reader::new(&fd, &mut buffer);
        loop {
            match reader.next() {
                Ok(event) => {
                    let ours = event.file_name().is_some_and(|file| {
                        names
                            .iter()
                            .any(|name| name.as_encoded_bytes() == file.to_bytes())
                    });
                    if ours && !event.events().contains(ReadFlags::ISDIR) {
                        pending = true;
                    }
                }
                Err(Errno::AGAIN | Errno::INTR) => break,
                Err(error) => return Err(error),
            }
            if reader.is_buffer_empty() {
                break;
            }
        }
    }
}

/// The path itself and, for a symbolic link, the file it points to.
fn targets(path: &Path) -> Vec<PathBuf> {
    let mut targets = vec![path.to_path_buf()];
    if let Ok(real) = fs::canonicalize(path) {
        if real != path {
            targets.push(real);
        }
    }
    targets
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn reports_saves_of_the_file_only() {
        let dir = std::env::temp_dir().join(format!("kawarawm-watch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        fs::write(&path, "a = 1\n").unwrap();

        let (sender, receiver) = mpsc::channel();
        start(path.clone(), move || {
            let _ = sender.send(());
        });
        thread::sleep(Duration::from_millis(200));
        let wait = Duration::from_secs(3);
        let quiet = Duration::from_millis(800);

        // Written in place, in several writes: one report.
        fs::write(&path, "a = 2\n").unwrap();
        fs::write(&path, "a = 3\n").unwrap();
        receiver.recv_timeout(wait).expect("in-place save");
        assert!(receiver.recv_timeout(quiet).is_err());

        // Replaced by renaming another file over it.
        let temp = dir.join("config.toml.tmp");
        fs::write(&temp, "a = 4\n").unwrap();
        fs::rename(&temp, &path).unwrap();
        receiver.recv_timeout(wait).expect("rename over the file");

        // Other files in the folder.
        assert!(receiver.recv_timeout(quiet).is_err());
        fs::write(dir.join("other.toml"), "b = 1\n").unwrap();
        assert!(receiver.recv_timeout(quiet).is_err());

        fs::remove_dir_all(&dir).unwrap();
    }
}
