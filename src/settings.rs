use crate::{
    config::{self, Config, Theme, WallpaperMode},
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
use toml_edit::{value, Array, ArrayOfTables, DocumentMut, Item, Table};

pub const APP_ID: &str = "io.github.backspec3.KawaraWM.Settings";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Current,
    Wallpaper,
    Display,
    Shortcuts,
    Android,
}

impl Page {
    pub fn name(self) -> &'static str {
        match self {
            Self::Current => "",
            Self::Wallpaper => "wallpaper",
            Self::Display => "display",
            Self::Shortcuts => "shortcuts",
            Self::Android => "android",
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
    Android(crate::android::Request),
    Apply {
        page: String,
        changes: BTreeMap<String, Value>,
    },
}

pub enum Message {
    Request(Request),
    /// wlr-randr finished applying the display page; an error when it refused.
    DisplaysApplied(Option<String>),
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
        "theme": match config.appearance.theme { Theme::Dark => "dark", Theme::Light => "light" },
        "wallpaper_mode": match config.appearance.wallpaper_mode {
            WallpaperMode::Fill => "fill", WallpaperMode::Fit => "fit",
            WallpaperMode::Stretch => "stretch", WallpaperMode::Center => "center",
        },
        "font": config.appearance.font, "font_override": env::var_os("KAWARAWM_FONT").is_some_and(|value| !value.is_empty()),
        "keyboard_available": keyboard_available, "layout": config.keyboard.layout,
        "variant": config.keyboard.variant, "options": config.keyboard.options,
        "numlock": config.keyboard.numlock, "repeat_rate": config.keyboard.repeat_rate,
        "repeat_delay": config.keyboard.repeat_delay, "bindings": binding_list(config),
        "display_settings": config.commands.display_settings,
        "primary_output": config.display.primary,
        "game_output": config.game_mode.output,
        "restore_on_login": config.session.restore_on_login,
        "android_project": config.android_mode.project,
        "android_image_selection": true,
        "android_language_selection": crate::android::has_linux_language(),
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

/// Writes each display's settings into its `[[output]]` table, adding one when needed.
fn set_outputs(
    document: &mut DocumentMut,
    outputs: Vec<config::OutputConfig>,
) -> Result<(), String> {
    let item = &mut document["output"];
    if item.is_none() {
        *item = Item::ArrayOfTables(ArrayOfTables::new());
    }
    let tables = item
        .as_array_of_tables_mut()
        .ok_or("Invalid [[output]] list")?;
    for output in outputs {
        output.validate()?;
        let matching: Vec<usize> = tables
            .iter()
            .enumerate()
            .filter(|(_, table)| table.get("name").and_then(Item::as_str) == Some(&output.name))
            .map(|(index, _)| index)
            .collect();
        for &index in matching.iter().skip(1).rev() {
            tables.remove(index);
        }
        let table = match matching.first() {
            Some(&index) => tables.get_mut(index).unwrap(),
            None => {
                tables.push(Table::new());
                tables.get_mut(tables.len() - 1).unwrap()
            }
        };
        table.insert("name", value(output.name.as_str()));
        let mut set = |key: &str, item: Option<Item>| match item {
            Some(item) => {
                table.insert(key, item);
            }
            None => {
                table.remove(key);
            }
        };
        set("enabled", output.enabled.map(value));
        set("mode", output.mode.as_deref().map(value));
        set("scale", output.scale.map(value));
        set(
            "position",
            output
                .position
                .map(|[x, y]| value(Array::from_iter([i64::from(x), i64::from(y)]))),
        );
        set("transform", output.transform.as_deref().map(value));
    }
    Ok(())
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
            ("wallpaper", "wallpaper" | "wallpaper_mode" | "theme") => set_text(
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
            ("session", "restore_on_login") => {
                let restore = v.as_bool().ok_or("Expected a boolean")?;
                update_table(&mut document, "session")?.insert(&key, value(restore));
            }
            ("android", "project") => {
                let project = v.as_i64().ok_or("Expected a project number")?;
                update_table(&mut document, "android_mode")?.insert(&key, value(project));
            }
            ("display", "outputs") => set_outputs(
                &mut document,
                serde_json::from_value(v).map_err(|e| e.to_string())?,
            )?,
            ("display", "primary_output" | "game_output") => {
                let (section, field) = if key == "primary_output" {
                    ("display", "primary")
                } else {
                    ("game_mode", "output")
                };
                let name = if v.is_null() { None } else { Some(string()?) };
                set_text(update_table(&mut document, section)?, field, name);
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

pub fn edit_android_enabled(source: &str, enabled: bool) -> Result<(String, Config), String> {
    let mut document = source
        .parse::<DocumentMut>()
        .map_err(|error| error.to_string())?;
    update_table(&mut document, "android_mode")?.insert("enabled", value(enabled));
    let text = document.to_string();
    let config = config::parse(&text)?;
    Ok((text, config))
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
    use std::path::Path;

    #[test]
    fn android_settings_keep_enablement_and_project_independent() {
        let (source, config) = edit_android_enabled("[android_mode]\nproject = 6\n", true).unwrap();
        assert!(config.android_mode.enabled);
        assert_eq!(config.android_mode.project, 6);
        let changes = BTreeMap::from([("project".into(), json!(4))]);
        let (_, config) = edit(&source, "android", changes, false).unwrap();
        assert!(config.android_mode.enabled);
        assert_eq!(config.android_mode.project, 4);
        let invalid = BTreeMap::from([("project".into(), json!(0))]);
        assert!(edit(&source, "android", invalid, false).is_err());
    }

    #[test]
    fn android_request_reads_a_path_as_one_value() {
        let request = serde_json::from_value::<Request>(json!({
            "op": "android", "action": "install_apk", "path": "/tmp/app with spaces.apk",
        }))
        .unwrap();
        assert!(
            matches!(request, Request::Android(crate::android::Request::InstallApk { path })
            if path == Path::new("/tmp/app with spaces.apk"))
        );
    }

    #[test]
    fn android_setup_accepts_only_known_image_choices() {
        use crate::android::{Image, Request as AndroidRequest};
        let setup = |request| serde_json::from_value::<Request>(request);
        assert!(matches!(
            setup(json!({"op": "android", "action": "add"})),
            Ok(Request::Android(AndroidRequest::Add {
                image: Image::Vanilla,
                match_language: false,
                allow_repository: false
            }))
        ));
        assert!(matches!(
            setup(json!({"op": "android", "action": "add", "image": "google_play"})),
            Ok(Request::Android(AndroidRequest::Add {
                image: Image::GooglePlay,
                ..
            }))
        ));
        assert!(setup(json!({"op": "android", "action": "add", "image": "custom"})).is_err());
    }

    #[test]
    fn session_edit_saves_restore_on_login() {
        let changes = BTreeMap::from([("restore_on_login".into(), json!(true))]);
        let (_, config) = edit(crate::DEFAULT_CONFIG, "session", changes, false).unwrap();
        assert!(config.session.restore_on_login);
        let changes = BTreeMap::from([("restore_on_login".into(), json!("yes"))]);
        assert!(edit("", "session", changes, false).is_err());
    }

    #[test]
    fn theme_edit_saves_the_choice() {
        let changes = BTreeMap::from([("theme".into(), json!("light"))]);
        let (updated, config) = edit(crate::DEFAULT_CONFIG, "wallpaper", changes, false).unwrap();
        assert!(updated.contains("theme = \"light\""));
        assert_eq!(config.appearance.theme, Theme::Light);
        let changes = BTreeMap::from([("theme".into(), json!("purple"))]);
        assert!(edit("", "wallpaper", changes, false).is_err());
    }

    #[test]
    fn shortcut_edit_preserves_unrelated_configuration() {
        let source =
            "# Keep this comment\n[general]\ngap = 12\n[bindings]\n\"Super+Z\" = \"lock\"\n";
        let changes = BTreeMap::from([("bindings".into(), json!([["Super+Q", "Super+w"]]))]);
        let (updated, config) = edit(source, "shortcuts", changes, false).unwrap();
        assert!(updated.contains("# Keep this comment\n[general]\ngap = 12"));
        assert_eq!(config.bindings["Super+Z"], "lock");
        assert_eq!(config.bindings["Super+Q"], "none");
        assert_eq!(config.bindings["Super+w"], "close");
    }

    #[test]
    fn display_edit_updates_one_output_table() {
        let source = "[general]\ngap = 4\n\n[[output]]\nname = \"DP-1\"\nscale = 2.0\n\n[[output]]\nname = \"HDMI-A-1\"\nmode = \"1280x1024\"\n";
        let changes = BTreeMap::from([(
            "outputs".into(),
            json!([
                {"name": "HDMI-A-1", "enabled": true, "mode": "1920x1080@59.939",
                 "scale": 1.25, "position": [1920, 0], "transform": "90"},
                {"name": "eDP-1", "enabled": false},
            ]),
        )]);
        let (updated, config) = edit(source, "display", changes, false).unwrap();
        assert!(updated.contains("[general]\ngap = 4"));
        assert_eq!(config.outputs.len(), 3);
        assert_eq!(config.outputs[0].scale, Some(2.0));
        let hdmi = &config.outputs[1];
        assert_eq!(hdmi.mode.as_deref(), Some("1920x1080@59.939"));
        assert_eq!(hdmi.position, Some([1920, 0]));
        assert_eq!(hdmi.transform.as_deref(), Some("90"));
        assert_eq!(config.outputs[2].enabled, Some(false));
        assert_eq!(config.outputs[2].mode, None);
    }

    #[test]
    fn display_edit_rejects_an_invalid_mode() {
        let changes =
            BTreeMap::from([("outputs".into(), json!([{"name": "DP-1", "mode": "big"}]))]);
        assert!(edit("", "display", changes, false)
            .unwrap_err()
            .contains("invalid mode"));
    }

    #[test]
    fn display_targets_can_be_set_and_cleared_independently() {
        let source = "[game_mode]\nproject = 7\napp_ids = [\"my-game*\"]\n";
        let changes = BTreeMap::from([
            ("primary_output".into(), json!("eDP-1")),
            ("game_output".into(), json!("DP-1")),
        ]);
        let (updated, config) = edit(source, "display", changes, false).unwrap();
        assert_eq!(config.display.primary.as_deref(), Some("eDP-1"));
        assert_eq!(config.game_mode.output.as_deref(), Some("DP-1"));
        assert_eq!(config.game_mode.project, 7);
        assert!(config.game_mode.matches_game(Some("my-game-demo")));
        assert!(!config.game_mode.matches_game(Some("steam_app_570")));
        assert!(config.outputs.is_empty());

        let changes = BTreeMap::from([("game_output".into(), Value::Null)]);
        let (_, config) = edit(&updated, "display", changes, false).unwrap();
        assert_eq!(config.display.primary.as_deref(), Some("eDP-1"));
        assert_eq!(config.game_mode.output, None);
    }

    #[test]
    fn shortcut_edit_rejects_a_conflicting_alias() {
        let changes = BTreeMap::from([("bindings".into(), json!([["Super+Q", "Win+Space"]]))]);
        assert!(edit("", "shortcuts", changes, false)
            .unwrap_err()
            .contains("already in use"));
    }
}
