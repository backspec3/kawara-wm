use freedesktop_desktop_entry::{DesktopEntry, Iter};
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
    launcher_visible: bool,
    /// A FileManager app that opens folders (inode/directory).
    file_manager: bool,
    name_key: String,
    search: String,
    desktop_file: Option<PathBuf>,
}

/// Chromium's Linux desktop IDs encode both the web app and the browser profile.
fn pwa_parts(id: &str) -> Option<(&str, &str)> {
    let id = desktop_base(id);
    let suffix = id.strip_prefix("chrome-").or_else(|| {
        let (browser, suffix) = id.split_once(".chrome-")?;
        (!browser.is_empty()).then_some(suffix)
    })?;
    let (app, profile) = suffix.split_once('-')?;
    (app.len() == 32
        && app.bytes().all(|byte| (b'a'..=b'p').contains(&byte))
        && !profile.is_empty())
    .then_some((app, profile))
}

fn desktop_base(id: &str) -> &str {
    id.strip_suffix(".desktop").unwrap_or(id)
}

fn legacy_web_app_id(id: &str) -> Option<&str> {
    desktop_base(id)
        .trim_start_matches('_')
        .strip_prefix("crx_")
        .filter(|app| app.len() == 32 && app.bytes().all(|byte| (b'a'..=b'p').contains(&byte)))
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
    let mut ids = HashSet::new();
    let locales = crate::locale::requested();
    let desktops = env::var("XDG_CURRENT_DESKTOP").unwrap_or_else(|_| "KawaraWM".into());
    let desktops: Vec<_> = desktops.split(':').collect();
    let paths = crate::icons::data_dirs()
        .into_iter()
        .map(|dir| dir.join("applications"));
    let mut apps: Vec<_> = Iter::new(paths)
        .filter_map(|path| DesktopEntry::from_path(path, None::<&[&str]>).ok())
        .filter(|entry| ids.insert(entry.appid.clone()))
        .filter(|entry| {
            entry.type_() == Some("Application")
                && !entry.hidden()
                && entry.exec().is_some()
                && entry
                    .try_exec()
                    .is_none_or(|command| executable(OsStr::new(command)))
        })
        .filter_map(|entry| {
            let name = entry.name(locales)?.into_owned();
            let generic = entry.generic_name(locales).unwrap_or_default();
            let default_name = entry.desktop_entry("Name").unwrap_or_default();
            let default_generic = entry.desktop_entry("GenericName").unwrap_or_default();
            let keywords = format!("{generic} {default_name} {default_generic} {}", entry.appid);
            let window_class = entry.startup_wm_class().map(str::to_owned);
            let file_manager = entry
                .categories()
                .is_some_and(|categories| categories.contains(&"FileManager"))
                && entry
                    .mime_type()
                    .is_some_and(|types| types.contains(&FOLDER_TYPE));
            let icon = entry
                .icon()
                .map(str::to_owned)
                .filter(|icon| !icon.is_empty());
            let launcher_visible = !entry.no_display()
                && entry
                    .only_show_in()
                    .is_none_or(|names| names.iter().any(|name| desktops.contains(name)))
                && entry
                    .not_show_in()
                    .is_none_or(|names| names.iter().all(|name| !desktops.contains(name)));
            let id = entry.appid;
            let mut app = App::new(name, &keywords, Some(entry.path));
            app.id = Some(id);
            app.icon = icon;
            app.window_class = window_class;
            app.launcher_visible = launcher_visible;
            app.file_manager = file_manager;
            Some(app)
        })
        .collect();
    apps.sort_by(|a, b| a.name_key.cmp(&b.name_key));
    let mut terminal = App::new(
        crate::locale::tr("Terminal").into(),
        "terminal shell console",
        None,
    );
    terminal.icon = Some("utilities-terminal".into());
    apps.insert(0, terminal);
    apps
}

fn desktop_app<'a>(apps: &'a [App], id: &str) -> Option<&'a App> {
    apps.iter()
        .find(|app| app.id.as_deref() == Some(desktop_base(id)))
}

pub fn for_window<'a>(apps: &'a [App], id: &str) -> Option<&'a App> {
    use crate::session::same_app_id;
    if is_pwa_window_id(id) {
        return desktop_app(apps, pwa_desktop_id(apps, id)?);
    }
    let mut ordinary = apps.iter().filter(|app| app.pwa_profile().is_none());
    ordinary
        .clone()
        .find(|app| {
            app.id
                .as_deref()
                .is_some_and(|app_id| same_app_id(app_id, id))
        })
        .or_else(|| {
            ordinary.find(|app| {
                app.window_class
                    .as_deref()
                    .is_some_and(|class| same_app_id(class, id))
            })
        })
}

fn is_pwa_window_id(id: &str) -> bool {
    pwa_parts(id).is_some() || legacy_web_app_id(id).is_some()
}

pub fn pwa_desktop_id<'a>(apps: &'a [App], id: &'a str) -> Option<&'a str> {
    let id = desktop_base(id);
    if pwa_parts(id).is_some() {
        if !id.starts_with("chrome-") {
            return Some(id);
        }
        // Flextop prefixes the installed desktop entry, while Chromium can
        // still advertise the unprefixed Wayland ID. The profile must match.
        let mut matches = apps
            .iter()
            .filter_map(|app| app.id.as_deref())
            .filter(|candidate| {
                *candidate == id
                    || candidate
                        .split_once(".flextop.")
                        .is_some_and(|(_, suffix)| suffix == id)
            });
        let matched = matches.next().unwrap_or(id);
        return matches.next().is_none().then_some(matched);
    }
    let token = legacy_web_app_id(id)?;
    // An older X11 class may omit the profile. Require a single registration.
    let mut matches = apps
        .iter()
        .filter_map(|app| app.id.as_deref())
        .filter(|candidate| pwa_parts(candidate).is_some_and(|(app, _)| app == token));
    let matched = matches.next()?;
    matches.next().is_none().then_some(matched)
}

fn saved_pwa_id(placement: &crate::session::Placement) -> Option<(&str, bool)> {
    if let Some(id) = placement
        .desktop_id
        .as_deref()
        .filter(|id| pwa_parts(id).is_some())
    {
        return Some((desktop_base(id), true));
    }
    placement
        .app_id
        .as_deref()
        .filter(|id| is_pwa_window_id(id))
        .map(|id| (id, false))
}

pub fn matches_placement(
    apps: &[App],
    placement: &crate::session::Placement,
    candidate: Option<&str>,
) -> bool {
    if let Some((id, registered)) = saved_pwa_id(placement) {
        let saved = if registered {
            Some(id)
        } else {
            pwa_desktop_id(apps, id)
        };
        return saved
            .zip(candidate.and_then(|id| pwa_desktop_id(apps, id)))
            .is_some_and(|(left, right)| left == right);
    }
    placement.matches(candidate)
}

pub fn launch_session_app(apps: &[App], placement: &crate::session::Placement) -> io::Result<()> {
    if let Some((saved, registered)) = saved_pwa_id(placement) {
        let app = if registered {
            desktop_app(apps, saved)
        } else {
            for_window(apps, saved)
        };
        return app
            .ok_or_else(|| {
                let message =
                    crate::locale::tr("The installed web app or browser profile is unavailable");
                io::Error::new(io::ErrorKind::NotFound, message)
            })?
            .launch();
    }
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
            if !app.launcher_visible || !words.iter().all(|word| app.search.contains(word)) {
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

const FOLDER_TYPE: &str = "inode/directory";

/// The `mimeapps.list` files in the order the XDG MIME Applications spec reads them.
fn mimeapps_lists() -> Vec<PathBuf> {
    let desktops: Vec<String> = env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .split(':')
        .filter(|name| !name.is_empty())
        .map(str::to_lowercase)
        .collect();
    let config_home = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));
    let config_dirs = env::var("XDG_CONFIG_DIRS")
        .ok()
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| "/etc/xdg".into());
    let mut dirs: Vec<PathBuf> = config_home.into_iter().collect();
    dirs.extend(
        config_dirs
            .split(':')
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute()),
    );
    dirs.extend(
        crate::icons::data_dirs()
            .into_iter()
            .map(|dir| dir.join("applications")),
    );
    dirs.iter()
        .flat_map(|dir| {
            desktops
                .iter()
                .map(|desktop| dir.join(format!("{desktop}-mimeapps.list")))
                .chain(std::iter::once(dir.join("mimeapps.list")))
        })
        .collect()
}

/// The desktop IDs a `mimeapps.list` names as defaults for `mime_type`, in order.
fn default_apps(text: &str, mime_type: &str) -> Vec<String> {
    let mut in_defaults = false;
    let mut ids = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_defaults = line == "[Default Applications]";
        } else if let Some((key, value)) = line.split_once('=').filter(|_| in_defaults) {
            if key.trim() == mime_type {
                ids.extend(
                    value
                        .split(';')
                        .map(str::trim)
                        .filter(|id| !id.is_empty())
                        .map(str::to_owned),
                );
            }
        }
    }
    ids
}

/// The app to open folders with: the first installed default from `mimeapps.list`, so the
/// user's and the distribution's choice wins; otherwise any installed file manager. Apps
/// that merely accept folders, such as editors, are only used when named as the default.
fn folder_app<'a>(apps: &'a [App], defaults: &[String]) -> Option<&'a App> {
    defaults
        .iter()
        .find_map(|id| desktop_app(apps, id))
        .or_else(|| {
            let mut managers = apps.iter().filter(|app| app.file_manager);
            managers
                .clone()
                .find(|app| app.launcher_visible)
                .or_else(|| managers.next())
        })
}

/// Opens `directory` in a file manager: `command` when one is configured, otherwise the
/// desktop's default app for folders. Reads desktop files, so call it off the main thread.
pub fn open_folder(command: Option<&str>, directory: &Path) -> io::Result<()> {
    if let Some(command) = command.map(str::trim).filter(|command| !command.is_empty()) {
        let script = format!("{command} \"$1\"");
        reap(
            Command::new("sh")
                .arg("-c")
                .arg(script)
                .arg("sh")
                .arg(directory)
                .spawn()?,
        );
        return Ok(());
    }
    let apps = catalog();
    let defaults: Vec<String> = mimeapps_lists()
        .iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .flat_map(|text| default_apps(&text, FOLDER_TYPE))
        .collect();
    let Some(path) = folder_app(&apps, &defaults).and_then(|app| app.desktop_file.as_ref()) else {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            crate::locale::tr(
                "No file manager was found; install one or set file_manager in [general]",
            ),
        ));
    };
    reap(
        Command::new("gio")
            .arg("launch")
            .arg(path)
            .arg(directory)
            .spawn()?,
    );
    Ok(())
}

/// The launch history key of the built-in Terminal entry.
pub fn terminal_key() -> String {
    format!("kawarawm:{}", crate::locale::tr("Terminal").to_lowercase())
}

impl App {
    pub fn pwa_profile(&self) -> Option<&str> {
        self.id
            .as_deref()
            .and_then(pwa_parts)
            .map(|(_, profile)| profile)
    }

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
            launcher_visible: true,
            file_manager: false,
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
    use super::*;
    use crate::{launches::History, session::Placement};

    const TEST_WEB_APP: &str = "abcdefghijklmnopabcdefghijklmnop";

    fn desktop(id: &str, file_manager: bool) -> App {
        let mut app = App::new(
            id.into(),
            "",
            Some(PathBuf::from(format!("/apps/{id}.desktop"))),
        );
        app.id = Some(id.into());
        app.file_manager = file_manager;
        app
    }

    #[test]
    fn mimeapps_defaults_are_read_from_their_section() {
        let text = "[Added Associations]\ninode/directory=code.desktop;\n\n[Default Applications]\ntext/plain=org.gnome.TextEditor.desktop\ninode/directory = thunar.desktop;org.gnome.Nautilus.desktop;\n";
        assert_eq!(
            default_apps(text, FOLDER_TYPE),
            ["thunar.desktop", "org.gnome.Nautilus.desktop"]
        );
    }

    #[test]
    fn folders_open_in_the_default_or_a_file_manager() {
        let apps = [desktop("code", false), desktop("org.kde.dolphin", true)];
        let id = |app: Option<&App>| app.and_then(|app| app.id.clone());
        // An editor that accepts folders is used only when it is the chosen default.
        assert_eq!(
            id(folder_app(&apps, &[])).as_deref(),
            Some("org.kde.dolphin")
        );
        assert_eq!(
            id(folder_app(&apps, &["code.desktop".into()])).as_deref(),
            Some("code")
        );
        // A default that is not installed falls through to the next choice.
        assert_eq!(
            id(folder_app(&apps, &["thunar.desktop".into()])).as_deref(),
            Some("org.kde.dolphin")
        );
        assert!(folder_app(&apps[..1], &[]).is_none());
    }

    fn test_web_app(prefix: &str, profile: &str) -> App {
        let mut app = App::new("Test web app".into(), "", None);
        app.id = Some(format!("{prefix}chrome-{TEST_WEB_APP}-{profile}"));
        app
    }

    #[test]
    fn web_apps_are_identified_by_package_and_profile() {
        let apps = [
            test_web_app("", "Default"),
            test_web_app("", "Profile_1"),
            test_web_app("org.chromium.Chromium.", "Default"),
        ];
        for app in &apps {
            let id = app.id.as_deref().unwrap();
            assert_eq!(
                for_window(&apps, &format!("{id}.desktop")).unwrap().id,
                app.id
            );
        }
        assert!(for_window(&apps, "org.chromium.Chromium").is_none());
        assert!(for_window(&apps, &format!("chrome-{TEST_WEB_APP}-Profile_2")).is_none());
    }

    #[test]
    fn bare_wayland_id_can_match_one_flextop_registration() {
        let apps = [
            test_web_app("com.google.Chrome.flextop.", "Default"),
            test_web_app("com.google.Chrome.flextop.", "Profile_1"),
            test_web_app("com.brave.Browser.flextop.", "Profile_1"),
        ];
        let default = format!("chrome-{TEST_WEB_APP}-Default");
        let profile = format!("chrome-{TEST_WEB_APP}-Profile_1");
        assert_eq!(for_window(&apps, &default).unwrap().id, apps[0].id);
        assert!(for_window(&apps, &profile).is_none());
        assert_eq!(
            for_window(&apps, apps[2].id.as_deref().unwrap())
                .unwrap()
                .id,
            apps[2].id
        );
        let placement = Placement {
            app_id: Some(default.clone()),
            desktop_id: apps[0].id.clone(),
            monitor: None,
            maximized: false,
            fullscreen: false,
        };
        assert!(matches_placement(&apps, &placement, Some(&default)));
        assert!(!matches_placement(&apps, &placement, Some(&profile)));
    }

    #[test]
    fn legacy_web_app_class_requires_an_unambiguous_profile() {
        let mut apps = [test_web_app("", "Default"), test_web_app("", "Profile_1")];
        apps[1].launcher_visible = false;
        let class = format!("crx_{TEST_WEB_APP}");
        assert_eq!(for_window(&apps[..1], &class).unwrap().id, apps[0].id);
        assert!(for_window(&apps, &class).is_none());
        assert_eq!(search(&apps, "test web app", &History::default()), [0]);
    }

    #[test]
    fn saved_web_app_never_matches_a_different_profile_or_normal_browser() {
        let apps = [
            test_web_app("", "Default"),
            test_web_app("org.chromium.Chromium.", "Profile_1"),
        ];
        let legacy = format!("crx_{TEST_WEB_APP}");
        let mut placement = Placement {
            app_id: Some(legacy.clone()),
            desktop_id: apps[1].id.clone(),
            monitor: None,
            maximized: false,
            fullscreen: false,
        };
        assert!(matches_placement(&apps, &placement, apps[1].id.as_deref()));
        assert!(matches_placement(&[], &placement, apps[1].id.as_deref()));
        assert!(!matches_placement(&apps, &placement, apps[0].id.as_deref()));
        assert!(!matches_placement(
            &apps,
            &placement,
            Some("org.chromium.Chromium")
        ));
        assert!(!matches_placement(&apps, &placement, Some(&legacy)));
        assert_eq!(
            launch_session_app(&apps[..1], &placement)
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound,
        );
        placement.desktop_id = None;
        assert!(matches_placement(
            &apps[..1],
            &placement,
            apps[0].id.as_deref()
        ));
        assert!(!matches_placement(&apps, &placement, apps[0].id.as_deref()));
    }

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
