//! Screenshots through grim (and slurp for selecting an area).

use crate::{
    apps::executable,
    clock::LocalTime,
    events::{Event, Events},
    locale::text as tr,
};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    thread,
};

pub enum Target {
    Output(String),
    Area,
    Region {
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    },
}

fn home() -> Option<PathBuf> {
    env::var_os("HOME").map(PathBuf::from)
}

/// Reads `XDG_PICTURES_DIR` from `user-dirs.dirs`.
fn pictures_dir() -> Option<PathBuf> {
    let home = home()?;
    let config = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    let text = fs::read_to_string(config.join("user-dirs.dirs")).ok();
    let configured = text.as_deref().and_then(|text| {
        text.lines().find_map(|line| {
            let value = line.trim().strip_prefix("XDG_PICTURES_DIR=")?;
            let value = value.trim_matches('"');
            Some(match value.strip_prefix("$HOME") {
                Some(rest) => home.join(rest.trim_start_matches('/')),
                None => PathBuf::from(value),
            })
        })
    });
    Some(configured.unwrap_or_else(|| home.join("Pictures")))
}

pub fn directory(configured: Option<&Path>) -> Option<PathBuf> {
    configured
        .map(Path::to_path_buf)
        .or_else(|| pictures_dir().map(|dir| dir.join("Screenshots")))
}

pub fn take(target: Target, directory: Option<PathBuf>, events: Events) {
    thread::spawn(move || {
        let result = (|| {
            if !executable("grim".as_ref()) {
                return Err(tr(
                    "Install grim to take screenshots",
                    "スクリーンショットには grim が必要です",
                )
                .to_owned());
            }
            let directory = directory.ok_or("No home directory")?;
            fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
            let path = directory.join(format!("Screenshot_{}.png", LocalTime::now().stamp()));
            let geometry = match &target {
                Target::Area => {
                    if !executable("slurp".as_ref()) {
                        return Err(tr(
                            "Install slurp to select an area",
                            "範囲の選択には slurp が必要です",
                        )
                        .to_owned());
                    }
                    let output = Command::new("slurp")
                        .output()
                        .map_err(|error| format!("slurp: {error}"))?;
                    if !output.status.success() {
                        // Cancelled with Escape.
                        return Ok(None);
                    }
                    Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
                }
                Target::Region {
                    x,
                    y,
                    width,
                    height,
                } => Some(format!("{x},{y} {width}x{height}")),
                Target::Output(_) => None,
            };
            let mut command = Command::new("grim");
            match (&target, geometry) {
                (_, Some(geometry)) => {
                    command.arg("-g").arg(geometry);
                }
                (Target::Output(name), None) if !name.is_empty() => {
                    command.arg("-o").arg(name);
                }
                _ => {}
            }
            let output = command
                .arg(&path)
                .output()
                .map_err(|error| format!("grim: {error}"))?;
            if !output.status.success() {
                return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
            }
            Ok(Some(path))
        })();
        match result {
            Ok(Some(path)) => events.send(Event::Screenshot(Ok(path))),
            Ok(None) => {}
            Err(error) => events.send(Event::Screenshot(Err(error))),
        }
    });
}
