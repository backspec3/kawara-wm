//! Programs started with the session: the configuration's `autostart` list, a polkit agent
//! and XDG autostart entries.

use crate::{apps, config::Config, log, power};
use freedesktop_desktop_entry::DesktopEntry;
use std::{
    collections::BTreeMap,
    env,
    path::{Path, PathBuf},
    process::Command,
};

const DESKTOP_NAMES: [&str; 2] = ["KawaraWM", "wlroots"];

fn autostart_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(config) = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
    {
        dirs.push(config.join("autostart"));
    }
    let system = env::var("XDG_CONFIG_DIRS").unwrap_or_else(|_| "/etc/xdg".into());
    dirs.extend(
        system
            .split(':')
            .filter(|dir| !dir.is_empty())
            .map(|dir| Path::new(dir).join("autostart")),
    );
    dirs
}

/// Whether an autostart entry should run in this session.
pub fn should_start(entry: &DesktopEntry) -> bool {
    let list = |key: &str| {
        entry
            .desktop_entry(key)
            .map(|value| {
                value
                    .split(';')
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    if entry.hidden() || entry.desktop_entry("X-GNOME-Autostart-enabled") == Some("false") {
        return false;
    }
    let only = list("OnlyShowIn");
    if !only.is_empty()
        && !only
            .iter()
            .any(|name| DESKTOP_NAMES.contains(&name.as_str()))
    {
        return false;
    }
    if list("NotShowIn")
        .iter()
        .any(|name| DESKTOP_NAMES.contains(&name.as_str()))
    {
        return false;
    }
    if let Some(try_exec) = entry.desktop_entry("TryExec") {
        if !apps::executable(try_exec.as_ref()) {
            return false;
        }
    }
    entry.exec().is_some()
}

/// XDG autostart entries in priority order: user files override system files of the same name.
pub fn xdg_entries() -> Vec<PathBuf> {
    let mut chosen: BTreeMap<String, PathBuf> = BTreeMap::new();
    for dir in autostart_dirs() {
        let Ok(files) = std::fs::read_dir(&dir) else {
            continue;
        };
        for file in files.flatten() {
            let name = file.file_name().to_string_lossy().into_owned();
            if name.ends_with(".desktop") && !chosen.contains_key(&name) {
                chosen.insert(name, file.path());
            }
        }
    }
    chosen
        .into_values()
        .filter(|path| {
            DesktopEntry::from_path(path, None::<&[&str]>).is_ok_and(|entry| should_start(&entry))
        })
        .collect()
}

fn shell(command: &str) {
    match Command::new("sh").arg("-c").arg(command).spawn() {
        Ok(child) => apps::reap_child(child),
        Err(error) => log!("autostart {command:?}: {error}"),
    }
}

/// Starts the Secret Service that browsers, editors and `gh` keep passwords in. GNOME starts
/// it from its own session target, so it is not running under KawaraWM otherwise.
fn start_secret_service() {
    std::thread::spawn(|| {
        let started = Command::new("systemctl")
            .args(["--user", "start", "dbus-org.freedesktop.secrets.service"])
            .status()
            .is_ok_and(|status| status.success());
        if started {
            log!("started the Secret Service through systemd");
        } else if apps::executable("gnome-keyring-daemon".as_ref()) {
            log!("starting gnome-keyring-daemon for the Secret Service");
            shell("gnome-keyring-daemon --start --components=secrets");
        } else {
            log!("no Secret Service is available; saved passwords will not be found");
        }
    });
}

/// Runs once per session (not again after a window manager restart).
pub fn run(config: &Config) {
    start_secret_service();
    if let Some(agent) = power::polkit_agent(config.commands.polkit_agent.as_deref()) {
        log!("starting polkit agent {agent}");
        shell(&agent);
    }
    if config.general.xdg_autostart {
        for path in xdg_entries() {
            log!("autostart {}", path.display());
            match Command::new("gio").arg("launch").arg(&path).spawn() {
                Ok(child) => apps::reap_child(child),
                Err(error) => log!("autostart {}: {error}", path.display()),
            }
        }
    }
    for command in &config.autostart {
        log!("autostart {command}");
        shell(command);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(text: &str) -> bool {
        let path = env::temp_dir().join(format!(
            "kawarawm-autostart-{}-{}.desktop",
            std::process::id(),
            text.len()
        ));
        std::fs::write(
            &path,
            format!("[Desktop Entry]\nType=Application\nName=x\n{text}"),
        )
        .unwrap();
        let entry = DesktopEntry::from_path(&path, None::<&[&str]>).unwrap();
        let result = should_start(&entry);
        std::fs::remove_file(path).unwrap();
        result
    }

    #[test]
    fn filters_autostart_entries() {
        assert!(entry("Exec=true\n"));
        assert!(!entry("Exec=true\nOnlyShowIn=GNOME;\n"));
        assert!(entry("Exec=true\nOnlyShowIn=GNOME;KawaraWM;\n"));
        assert!(!entry("Exec=true\nNotShowIn=KawaraWM;\n"));
        assert!(!entry("Exec=true\nHidden=true\n"));
        assert!(!entry("Exec=true\nX-GNOME-Autostart-enabled=false\n"));
        assert!(!entry("Exec=true\nTryExec=/nonexistent/program\n"));
    }
}
