use crate::{
    apps::App,
    tiling::{LayoutKind, TileSizes},
    Point,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    env,
    fs::{self, File, OpenOptions},
    io,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::Instant,
};
use wayland_client::backend::ObjectId;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Monitor {
    pub name: Option<String>,
    pub position: Point,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TileProfile {
    pub monitor: Monitor,
    pub kind: LayoutKind,
    pub count: usize,
    pub sizes: TileSizes,
}

impl TileProfile {
    pub fn matches(&self, monitor: &Monitor, kind: LayoutKind, count: usize) -> bool {
        self.kind == kind
            && self.count == count
            && match (&self.monitor.name, &monitor.name) {
                (Some(saved), Some(current)) => saved == current,
                _ => self.monitor.position == monitor.position,
            }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placement {
    pub app_id: Option<String>,
    pub desktop_id: Option<String>,
    pub monitor: Option<Monitor>,
    pub maximized: bool,
    pub fullscreen: bool,
}

impl Placement {
    pub fn matches(&self, app_id: Option<&str>) -> bool {
        app_id.is_some_and(|id| {
            self.app_id
                .as_deref()
                .is_some_and(|saved| same_app_id(saved, id))
                || self
                    .desktop_id
                    .as_deref()
                    .is_some_and(|saved| same_app_id(saved, id))
        })
    }
}

pub fn same_app_id(left: &str, right: &str) -> bool {
    left.strip_suffix(".desktop")
        .unwrap_or(left)
        .eq_ignore_ascii_case(right.strip_suffix(".desktop").unwrap_or(right))
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    version: u32,
    pub windows: Vec<Placement>,
    pub focused: Option<usize>,
    #[serde(default)]
    pub layout: Option<(LayoutKind, f32)>,
    #[serde(default)]
    pub tile_profiles: Vec<TileProfile>,
}

impl Session {
    pub fn new(windows: Vec<Placement>, focused: Option<usize>) -> Self {
        Self {
            version: 1,
            windows,
            focused,
            layout: None,
            tile_profiles: Vec::new(),
        }
    }
}

pub struct Pending {
    pub slot: usize,
    pub first_order: u64,
    pub deadline: Instant,
}

pub struct Restore {
    pub project: usize,
    pub seat: ObjectId,
    pub session: Session,
    pub apps: Vec<App>,
    pub remaining: VecDeque<usize>,
    pub pending: Option<Pending>,
    pub skipped: usize,
}

pub fn state_path(project: usize) -> io::Result<PathBuf> {
    let state = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|home| home.join(".local/state"))
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "No home directory for project sessions",
            )
        })?;
    Ok(state
        .join("kawarawm")
        .join(format!("project-{}.json", project + 1)))
}

pub fn load(path: &Path) -> io::Result<Session> {
    let session: Session = serde_json::from_reader(io::BufReader::new(File::open(path)?))?;
    if session.version != 1
        || session
            .focused
            .is_some_and(|slot| slot >= session.windows.len())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid project session format",
        ));
    }
    Ok(session)
}

pub fn save(path: &Path, session: &Session) -> io::Result<()> {
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Missing session directory"))?;
    fs::create_dir_all(directory)?;
    for index in 0..1024 {
        let temporary = directory.join(format!(".session-{}-{index}.tmp", std::process::id()));
        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        let result = (|| {
            serde_json::to_writer(&mut file, session)?;
            file.sync_all()?;
            fs::rename(&temporary, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        return result;
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "Could not create a temporary session file",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_and_replaces_a_projects_layout() {
        let root = env::temp_dir().join(format!("kawarawm-session-test-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let path = root.join("project-2.json");
        let mut session = Session::new(
            vec![Placement {
                app_id: Some("foot".into()),
                desktop_id: Some("foot.desktop".into()),
                monitor: Some(Monitor {
                    name: Some("DP-1".into()),
                    position: (0, 0),
                }),
                maximized: true,
                fullscreen: false,
            }],
            Some(0),
        );
        save(&path, &session).unwrap();
        assert_eq!(load(&path).unwrap(), session);
        assert!(session.windows[0].matches(Some("Foot.desktop")));
        assert!(!session.windows[0].matches(Some("foot-server")));
        session.windows[0].monitor = None;
        session.layout = Some((LayoutKind::Grid, 0.6));
        let mut sizes = TileSizes::default();
        sizes.columns.insert(0, 0.4);
        session.tile_profiles.push(TileProfile {
            monitor: Monitor {
                name: Some("DP-1".into()),
                position: (0, 0),
            },
            kind: LayoutKind::Grid,
            count: 2,
            sizes,
        });
        save(&path, &session).unwrap();
        assert_eq!(load(&path).unwrap(), session);
        fs::remove_file(path).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
