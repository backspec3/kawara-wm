use freedesktop_desktop_entry::{default_paths, DesktopEntry, Iter};
use std::{
    collections::HashSet,
    env,
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
    process::{Child, Command},
    thread,
};

pub struct App {
    pub name: String,
    pub id: Option<String>,
    /// The icon name or path from the desktop file.
    pub icon: Option<String>,
    window_class: Option<String>,
    name_key: String,
    search: String,
    desktop_file: Option<PathBuf>,
}

pub fn executable(program: &OsStr) -> bool {
    use std::os::unix::fs::PermissionsExt;

    let exists = |path: &Path| {
        path.metadata()
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    };
    let path = Path::new(program);
    if path.components().count() > 1 {
        return exists(path);
    }
    env::var_os("PATH").is_some_and(|paths| {
        env::split_paths(&paths).any(|directory| exists(&directory.join(path)))
    })
}

pub fn catalog() -> Vec<App> {
    entries(false)
}

pub fn session_catalog() -> Vec<App> {
    entries(true)
}

fn entries(for_session: bool) -> Vec<App> {
    let mut ids = HashSet::new();
    let locales: &[&str] = if crate::locale::japanese() {
        &["ja_JP", "ja"]
    } else {
        &[]
    };
    let desktops = env::var("XDG_CURRENT_DESKTOP").unwrap_or_else(|_| "KawaraWM".into());
    let desktops: Vec<_> = desktops.split(':').collect();
    let mut apps: Vec<_> = Iter::new(default_paths())
        .filter_map(|path| DesktopEntry::from_path(path, None::<&[&str]>).ok())
        .filter(|entry| ids.insert(entry.appid.clone()))
        .filter(|entry| {
            entry.type_() == Some("Application")
                && !entry.hidden()
                && (for_session || !entry.no_display())
                && entry.exec().is_some()
                && entry
                    .try_exec()
                    .is_none_or(|command| executable(OsStr::new(command)))
                && (for_session
                    || entry
                        .only_show_in()
                        .is_none_or(|names| names.iter().any(|name| desktops.contains(name))))
                && (for_session
                    || entry
                        .not_show_in()
                        .is_none_or(|names| names.iter().all(|name| !desktops.contains(name))))
        })
        .filter_map(|entry| {
            let name = entry.name(locales)?.into_owned();
            let generic = entry.generic_name(locales).unwrap_or_default();
            let default_name = entry.desktop_entry("Name").unwrap_or_default();
            let default_generic = entry.desktop_entry("GenericName").unwrap_or_default();
            let keywords = format!("{generic} {default_name} {default_generic} {}", entry.appid);
            let window_class = entry.startup_wm_class().map(str::to_owned);
            let icon = entry
                .icon()
                .map(str::to_owned)
                .filter(|icon| !icon.is_empty());
            let id = entry.appid;
            let mut app = App::new(name, &keywords, Some(entry.path));
            app.id = Some(id);
            app.icon = icon;
            app.window_class = window_class;
            Some(app)
        })
        .collect();
    apps.sort_by(|a, b| a.name_key.cmp(&b.name_key));
    let mut terminal = App::new(
        crate::locale::text("Terminal", "端末").into(),
        "terminal shell console",
        None,
    );
    terminal.icon = Some("utilities-terminal".into());
    apps.insert(0, terminal);
    apps
}

pub fn for_window<'a>(apps: &'a [App], id: &str) -> Option<&'a App> {
    use crate::session::same_app_id;
    apps.iter()
        .find(|app| {
            app.id
                .as_deref()
                .is_some_and(|app_id| same_app_id(app_id, id))
        })
        .or_else(|| {
            apps.iter().find(|app| {
                app.window_class
                    .as_deref()
                    .is_some_and(|class| same_app_id(class, id))
            })
        })
}

pub fn launch_session_app(apps: &[App], placement: &crate::session::Placement) -> io::Result<()> {
    if let Some(app) = placement
        .desktop_id
        .as_deref()
        .and_then(|id| for_window(apps, id))
        .or_else(|| {
            placement
                .app_id
                .as_deref()
                .and_then(|id| for_window(apps, id))
        })
    {
        return app.launch();
    }
    // These terminals can create toplevels even on systems without their desktop files.
    let program = match placement.app_id.as_deref() {
        Some("foot") => "foot",
        Some("org.gnome.Ptyxis") => "ptyxis",
        Some("org.gnome.Console") => "kgx",
        Some("org.gnome.Terminal") => "gnome-terminal",
        Some("org.kde.konsole") => "konsole",
        Some("xterm") | Some("XTerm") => "xterm",
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "No launcher for this window",
            ))
        }
    };
    spawn(program, &[])
}

/// Indices of the apps matching `query`: better name matches first, then apps launched
/// often and recently, then alphabetical order.
pub fn search(apps: &[App], query: &str, history: &crate::launches::History) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    let words: Vec<_> = query.split_whitespace().collect();
    let mut ranked: Vec<_> = apps
        .iter()
        .enumerate()
        .filter_map(|(index, app)| {
            if !words.iter().all(|word| app.search.contains(word)) {
                return None;
            }
            let rank = if app.name_key == query {
                0
            } else if app.name_key.starts_with(&query) {
                1
            } else if words.iter().all(|word| app.name_key.contains(word)) {
                2
            } else {
                3
            };
            let score = history.score(&app.key());
            Some((rank, std::cmp::Reverse((score * 1000.0) as u64), index))
        })
        .collect();
    ranked.sort_unstable();
    ranked.into_iter().map(|(_, _, index)| index).collect()
}

pub fn reap_child(child: Child) {
    reap(child);
}

/// Runs a command line through `sh -c`, as written in the configuration.
pub fn spawn_shell(command: &str) -> io::Result<()> {
    reap(Command::new("sh").arg("-c").arg(command).spawn()?);
    Ok(())
}

fn reap(mut child: Child) {
    thread::spawn(move || match child.wait() {
        Ok(status) if !status.success() => eprintln!("application exited with {status}"),
        Err(error) => eprintln!("could not wait for application: {error}"),
        _ => {}
    });
}

pub fn spawn(program: &str, args: &[&str]) -> io::Result<()> {
    reap(Command::new(program).args(args).spawn()?);
    Ok(())
}

pub fn wifi_password(arguments: &[&str]) -> io::Result<()> {
    for (terminal, prefix) in [
        ("foot", "--"),
        ("ptyxis", "--"),
        ("kgx", "--"),
        ("gnome-terminal", "--"),
        ("konsole", "-e"),
        ("xterm", "-e"),
    ] {
        if executable(terminal.as_ref()) {
            let args: Vec<_> = [prefix, "nmcli", "--ask"]
                .into_iter()
                .chain(arguments.iter().copied())
                .collect();
            return spawn(terminal, &args);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "A terminal is needed for the Wi-Fi password prompt",
    ))
}

pub fn terminal() -> io::Result<()> {
    let terminal = env::var_os("KAWARAWM_TERMINAL").filter(|value| !value.is_empty());
    let mut candidates = terminal.into_iter().chain(
        [
            "foot",
            "ptyxis",
            "kgx",
            "gnome-terminal",
            "konsole",
            "xterm",
        ]
        .map(OsString::from),
    );
    let Some(terminal) = candidates.find(|candidate| executable(candidate)) else {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Install foot or set KAWARAWM_TERMINAL",
        ));
    };
    reap(Command::new(terminal).spawn()?);
    Ok(())
}

/// The launch history key of the built-in Terminal entry.
pub fn terminal_key() -> String {
    format!(
        "kawarawm:{}",
        crate::locale::text("Terminal", "端末").to_lowercase()
    )
}

impl App {
    /// A stable key for the launch history.
    pub fn key(&self) -> String {
        self.id
            .clone()
            .unwrap_or_else(|| format!("kawarawm:{}", self.name_key))
    }

    fn new(name: String, keywords: &str, desktop_file: Option<PathBuf>) -> Self {
        let name_key = name.to_lowercase();
        let search = format!("{name_key} {}", keywords.to_lowercase());
        Self {
            name,
            id: None,
            icon: None,
            window_class: None,
            name_key,
            search,
            desktop_file,
        }
    }

    pub fn launch(&self) -> io::Result<()> {
        if let Some(path) = &self.desktop_file {
            reap(Command::new("gio").arg("launch").arg(path).spawn()?);
            Ok(())
        } else {
            terminal()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{search, App};
    use crate::launches::History;

    #[test]
    fn matching_display_name_precedes_a_match_in_the_desktop_id() {
        let apps = [
            App::new("Bulk Rename".into(), "thunar-bulk-rename", None),
            App::new("Thunar File Manager".into(), "thunar", None),
            App::new("Thunar Preferences".into(), "thunar-settings", None),
        ];
        let history = History::default();
        assert_eq!(search(&apps, "THUNAR", &history), [1, 2, 0]);
        assert_eq!(search(&apps, "file manager", &history), [1]);
        assert_eq!(search(&apps, "rename", &history), [0]);
    }

    #[test]
    fn launch_history_orders_equal_matches() {
        let apps = [
            App::new("Alpha".into(), "", None),
            App::new("Beta".into(), "", None),
            App::new("Gamma".into(), "", None),
        ];
        let mut history = History::default();
        history.record_at(&apps[2].key(), u64::MAX / 2);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        history.record_at(&apps[1].key(), now);
        history.record_at(&apps[1].key(), now);
        assert_eq!(search(&apps, "", &history)[0], 1);
        // A better name match still wins over history.
        assert_eq!(search(&apps, "alpha", &history), [0]);
    }
}
