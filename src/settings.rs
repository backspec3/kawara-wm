use crate::{
    config::{self, Config, WallpaperMode},
    desktop::Wallpaper,
    events::{Event, Events},
    input, paint, PROJECT_COUNT,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{self, BufRead, BufReader, Write},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc::{self, Sender},
    thread,
};
use toml_edit::{value, DocumentMut, Item, Table};

pub const APP_ID: &str = "io.github.backspec3.KawaraWM.Settings";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Current,
    Wallpaper,
    Shortcuts,
}

impl Page {
    pub fn name(self) -> &'static str {
        match self {
            Self::Current => "",
            Self::Wallpaper => "wallpaper",
            Self::Shortcuts => "shortcuts",
        }
    }

    pub fn show_existing(self, config: &Config) -> Value {
        let mut message = json!({"show": self.name()});
        if self == Self::Shortcuts {
            message["bindings"] = json!(binding_list(config));
        }
        message
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    Preview {
        path: Option<String>,
        mode: String,
    },
    CancelPreview,
    Apply {
        page: String,
        changes: BTreeMap<String, Value>,
    },
}

pub enum Message {
    Request(Request),
    Closed(bool),
}

pub fn start(mut initial: Value, events: Events) -> io::Result<Sender<Value>> {
    initial["translations"] = json!(crate::locale::catalog());
    let path = env::var_os("KAWARAWM_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data"))
        .join("settings.py");
    let mut child = Command::new("python3")
        .arg(path)
        .env("GDK_BACKEND", "wayland")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel::<Value>();
    thread::spawn(move || {
        for message in std::iter::once(initial).chain(rx) {
            if serde_json::to_writer(&mut stdin, &message).is_err()
                || stdin.write_all(b"\n").is_err()
                || stdin.flush().is_err()
            {
                break;
            }
        }
    });
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Ok(request) = serde_json::from_str(&line) {
                events.send(Event::Settings(Message::Request(request)));
            }
        }
        let failed = !child.wait().is_ok_and(|status| status.success());
        events.send(Event::Settings(Message::Closed(failed)));
    });
    Ok(tx)
}

fn effective_bindings(config: &Config) -> BTreeMap<config::Chord, (String, String)> {
    let mut result = BTreeMap::new();
    let mut insert = |key: &str, action: &str| {
        if let (Ok(chord), Ok(mapped)) = (config::parse_chord(key), config::parse_action(action)) {
            if mapped.is_some() {
                result.insert(chord, (key.to_owned(), action.to_owned()));
            } else {
                result.remove(&chord);
            }
        }
    };
    if config.general.default_bindings {
        for &(key, action) in config::DEFAULT_BINDINGS {
            insert(key, action);
        }
        for n in 1..=PROJECT_COUNT {
            insert(&format!("Super+Alt+{n}"), &format!("project {n}"));
            insert(
                &format!("Super+Alt+Shift+{n}"),
                &format!("send-to-project {n}"),
            );
        }
    }
    for (key, action) in &config.bindings {
        insert(key, action);
    }
    result
}

pub fn binding_list(config: &Config) -> Vec<(String, String)> {
    effective_bindings(config).into_values().collect()
}

pub fn snapshot(config: &Config, page: &str, keyboard_available: bool) -> Value {
    json!({
        "page": page, "wallpaper": config.appearance.wallpaper,
        "wallpaper_mode": match config.appearance.wallpaper_mode {
            WallpaperMode::Fill => "fill", WallpaperMode::Fit => "fit",
            WallpaperMode::Stretch => "stretch", WallpaperMode::Center => "center",
        },
        "font": config.appearance.font, "font_override": env::var_os("KAWARAWM_FONT").is_some_and(|value| !value.is_empty()),
        "keyboard_available": keyboard_available, "layout": config.keyboard.layout,
        "variant": config.keyboard.variant, "options": config.keyboard.options,
        "numlock": config.keyboard.numlock, "repeat_rate": config.keyboard.repeat_rate,
        "repeat_delay": config.keyboard.repeat_delay, "bindings": binding_list(config),
    })
}

pub fn wallpaper(path: Option<String>, mode: &str) -> Result<Wallpaper, String> {
    let mode = match mode {
        "fill" => WallpaperMode::Fill,
        "fit" => WallpaperMode::Fit,
        "stretch" => WallpaperMode::Stretch,
        "center" => WallpaperMode::Center,
        _ => return Err("Unknown wallpaper mode".into()),
    };
    Ok(Wallpaper {
        path: path
            .filter(|path| !path.is_empty())
            .map(|path| config::expand_home(&PathBuf::from(path))),
        mode,
    })
}

fn update_table<'a>(
    document: &'a mut DocumentMut,
    section: &str,
) -> Result<&'a mut dyn toml_edit::TableLike, String> {
    let item = &mut document[section];
    if item.is_none() {
        *item = Item::Table(Table::new());
    }
    item.as_table_like_mut()
        .ok_or_else(|| format!("Invalid [{section}] table"))
}

fn set_text(table: &mut dyn toml_edit::TableLike, key: &str, text: Option<&str>) {
    if let Some(text) = text.filter(|text| !text.is_empty()) {
        table.insert(key, value(text));
    } else {
        table.remove(key);
    }
}

pub fn edit(
    source: &str,
    page: &str,
    changes: BTreeMap<String, Value>,
    keyboard_available: bool,
) -> Result<(String, Config), String> {
    let mut document = source.parse::<DocumentMut>().map_err(|e| e.to_string())?;
    let before = config::parse(source)?;
    for (key, v) in changes {
        let string = || v.as_str().ok_or_else(|| format!("{key} must be text"));
        match (page, key.as_str()) {
            ("wallpaper", "wallpaper" | "wallpaper_mode") => set_text(
                update_table(&mut document, "appearance")?,
                &key,
                Some(string()?),
            ),
            ("font", "font") => {
                if env::var_os("KAWARAWM_FONT").is_some_and(|value| !value.is_empty()) {
                    return Err("KAWARAWM_FONT overrides this setting".into());
                }
                let table = update_table(&mut document, "appearance")?;
                let pattern = string()?;
                if pattern.is_empty() {
                    table.remove("font");
                    table.remove("font_index");
                } else {
                    let (path, index) = paint::match_font(pattern)?;
                    paint::load_configured_font(Some((&path, index)))?;
                    table.insert("font", value(path.to_str().ok_or("Invalid font path")?));
                    table.insert("font_index", value(i64::from(index)));
                }
            }
            ("keyboard", "layout" | "variant" | "options") if keyboard_available => {
                set_text(
                    update_table(&mut document, "keyboard")?,
                    &key,
                    Some(string()?),
                );
            }
            ("keyboard", "repeat_rate" | "repeat_delay") if keyboard_available => {
                let number = v.as_i64().ok_or("Expected an integer")?;
                update_table(&mut document, "keyboard")?.insert(&key, value(number));
            }
            ("keyboard", "numlock") if keyboard_available => {
                let table = update_table(&mut document, "keyboard")?;
                if v.is_null() {
                    table.remove(&key);
                } else {
                    table.insert(&key, value(v.as_bool().ok_or("Expected a boolean")?));
                }
            }
            ("keyboard" | "shortcuts", "bindings") => {
                let changes: Vec<(String, String)> =
                    serde_json::from_value(v).map_err(|e| e.to_string())?;
                let table = update_table(&mut document, "bindings")?;
                let mut active = effective_bindings(&before);
                for (old, new) in changes {
                    let old_chord = config::parse_chord(&old)?;
                    let new_chord = config::parse_chord(&new)?;
                    if old_chord == new_chord {
                        continue;
                    }
                    if active.contains_key(&new_chord) {
                        return Err(format!("Shortcut {new} is already in use"));
                    }
                    let (key, action) = active
                        .remove(&old_chord)
                        .ok_or("The original shortcut has changed")?;
                    let aliases: Vec<_> = table
                        .iter()
                        .filter(|(key, _)| {
                            config::parse_chord(key)
                                .is_ok_and(|chord| chord == old_chord || chord == new_chord)
                        })
                        .map(|(key, _)| key.to_owned())
                        .collect();
                    for alias in aliases {
                        table.remove(&alias);
                    }
                    table.insert(&key, value("none"));
                    table.insert(&new, value(action.clone()));
                    active.insert(new_chord, (new, action));
                }
            }
            _ => return Err(format!("Unsupported setting: {key}")),
        }
    }
    let text = document.to_string();
    let candidate = config::parse(&text)?;
    if candidate.keyboard != before.keyboard
        && input::compile_keymap(&candidate.keyboard.with_system_defaults()).is_none()
    {
        return Err("Invalid keyboard layout, variant, or options".into());
    }
    if page == "wallpaper" {
        if let Some(path) = &candidate.appearance.wallpaper {
            crate::image::load(path)?;
        }
    }
    Ok((text, candidate))
}

pub fn write(path: &std::path::Path, text: &str) -> io::Result<()> {
    let mut temp = path.as_os_str().to_os_string();
    temp.push(format!(".settings-{}", std::process::id()));
    let temp = PathBuf::from(temp);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)?;
    let result = file
        .write_all(text.as_bytes())
        .and_then(|_| file.sync_all())
        .and_then(|_| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_edit_preserves_unrelated_configuration() {
        let source =
            "# Keep this comment\n[general]\ngap = 12\n[bindings]\n\"Super+Z\" = \"lock\"\n";
        let changes = BTreeMap::from([("bindings".into(), json!([["Super+Q", "Super+e"]]))]);
        let (updated, config) = edit(source, "shortcuts", changes, false).unwrap();
        assert!(updated.contains("# Keep this comment\n[general]\ngap = 12"));
        assert_eq!(config.bindings["Super+Z"], "lock");
        assert_eq!(config.bindings["Super+Q"], "none");
        assert_eq!(config.bindings["Super+e"], "close");
    }

    #[test]
    fn shortcut_edit_rejects_a_conflicting_alias() {
        let changes = BTreeMap::from([("bindings".into(), json!([["Super+Q", "Win+Space"]]))]);
        assert!(edit("", "shortcuts", changes, false)
            .unwrap_err()
            .contains("already in use"));
    }
}
