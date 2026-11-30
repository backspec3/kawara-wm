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
    name_key: String,
    search: String,
    desktop_file: Option<PathBuf>,
}

fn executable(program: &OsStr) -> bool {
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
    let mut ids = HashSet::new();
    let desktops = env::var("XDG_CURRENT_DESKTOP").unwrap_or_else(|_| "ProjectWorkspaceWM".into());
    let desktops: Vec<_> = desktops.split(':').collect();
    let mut apps: Vec<_> = Iter::new(default_paths())
        .filter_map(|path| DesktopEntry::from_path(path, None::<&[&str]>).ok())
        .filter(|entry| ids.insert(entry.appid.clone()))
        .filter(|entry| {
            entry.type_() == Some("Application")
                && !entry.hidden()
                && !entry.no_display()
                && entry.exec().is_some()
                && entry
                    .try_exec()
                    .is_none_or(|command| executable(OsStr::new(command)))
                && entry
                    .only_show_in()
                    .is_none_or(|names| names.iter().any(|name| desktops.contains(name)))
                && entry
                    .not_show_in()
                    .is_none_or(|names| names.iter().all(|name| !desktops.contains(name)))
        })
        .filter_map(|entry| {
            let name = entry.name::<&str>(&[])?.into_owned();
            let generic = entry.generic_name::<&str>(&[]).unwrap_or_default();
            let keywords = format!("{generic} {}", entry.appid);
            Some(App::new(name, &keywords, Some(entry.path)))
        })
        .collect();
    apps.sort_by(|a, b| a.name_key.cmp(&b.name_key));
    apps.insert(0, App::new("Terminal".into(), "shell console", None));
    apps
}

pub fn search(apps: &[App], query: &str) -> Vec<usize> {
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
            Some((rank, index))
        })
        .collect();
    ranked.sort_unstable();
    ranked.into_iter().map(|(_, index)| index).collect()
}

fn reap(mut child: Child) {
    thread::spawn(move || match child.wait() {
        Ok(status) if !status.success() => eprintln!("application exited with {status}"),
        Err(error) => eprintln!("could not wait for application: {error}"),
        _ => {}
    });
}

pub fn terminal() -> io::Result<()> {
    let terminal = env::var_os("NEXTWM_TERMINAL").filter(|value| !value.is_empty());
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
            "Install foot or set NEXTWM_TERMINAL",
        ));
    };
    reap(Command::new(terminal).spawn()?);
    Ok(())
}

impl App {
    fn new(name: String, keywords: &str, desktop_file: Option<PathBuf>) -> Self {
        let name_key = name.to_lowercase();
        let search = format!("{name_key} {}", keywords.to_lowercase());
        Self {
            name,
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

    #[test]
    fn matching_display_name_precedes_a_match_in_the_desktop_id() {
        let apps = [
            App::new("Bulk Rename".into(), "thunar-bulk-rename", None),
            App::new("Thunar File Manager".into(), "thunar", None),
            App::new("Thunar Preferences".into(), "thunar-settings", None),
        ];
        assert_eq!(search(&apps, "THUNAR"), [1, 2, 0]);
        assert_eq!(search(&apps, "file manager"), [1]);
        assert_eq!(search(&apps, "rename"), [0]);
    }
}
