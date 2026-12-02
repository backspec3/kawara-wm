//! Window placement kept in `$XDG_RUNTIME_DIR` so a restarted KawaraWM can put every window
//! back where it was. River keeps windows alive while the window manager restarts and gives
//! them the same identifier.

use crate::{session::TileProfile, tiling::LayoutKind};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, env, fs, io, path::PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct WindowState {
    pub project: usize,
    pub output: Option<String>,
    pub slot: Option<usize>,
    pub order: u64,
    pub floating: bool,
    pub maximized: bool,
    pub offset: Option<(i32, i32)>,
    pub size: Option<(i32, i32)>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct RuntimeState {
    pub active_project: usize,
    pub layouts: Vec<(LayoutKind, f32)>,
    #[serde(default)]
    pub tile_profiles: Vec<Vec<TileProfile>>,
    pub windows: HashMap<String, WindowState>,
    #[serde(default)]
    pub game_mode: bool,
}

pub fn path() -> Option<PathBuf> {
    let runtime = env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)?;
    let display = env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland".into());
    let display: String = display
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    Some(
        runtime
            .join("kawarawm")
            .join(format!("state-{display}.json")),
    )
}

pub fn load() -> Option<RuntimeState> {
    let text = fs::read_to_string(path()?).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn encode(state: &RuntimeState) -> String {
    serde_json::to_string(state).unwrap_or_default()
}

pub fn save(text: &str) -> io::Result<()> {
    let path = path().ok_or_else(|| io::Error::other("XDG_RUNTIME_DIR is not set"))?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, text)?;
    fs::rename(temporary, path)
}

pub fn remove() {
    if let Some(path) = path() {
        let _ = fs::remove_file(path);
    }
}
