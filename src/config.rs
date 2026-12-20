//! `$XDG_CONFIG_HOME/kawarawm/config.toml`

use crate::{
    desktop::Control, settings, tiling::LayoutKind, Action, Dir, MediaKey, PowerAction,
    ScreenshotKind, SessionAction, PROJECT_COUNT,
};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    env,
    ffi::CString,
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub general: General,
    pub appearance: Appearance,
    pub keyboard: Keyboard,
    pub touchpad: Pointer,
    pub mouse: Pointer,
    pub idle: Idle,
    pub night_light: NightLight,
    pub commands: Commands,
    pub display: DisplaySettings,
    pub game_mode: GameMode,
    pub android_mode: AndroidMode,
    pub session: SessionSettings,
    pub autostart: Vec<String>,
    pub bindings: BTreeMap<String, String>,
    #[serde(rename = "rule")]
    pub rules: Vec<Rule>,
    #[serde(rename = "output")]
    pub outputs: Vec<OutputConfig>,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct General {
    pub terminal: Option<String>,
    /// A command that opens a folder given as its last argument. Unset: the desktop's
    /// default app for folders.
    pub file_manager: Option<String>,
    pub animations: bool,
    pub layout: LayoutKind,
    pub gap: i32,
    pub master_ratio: f32,
    pub twelve_hour_clock: bool,
    pub default_bindings: bool,
    pub xdg_autostart: bool,
}

impl Default for General {
    fn default() -> Self {
        Self {
            terminal: None,
            file_manager: None,
            animations: true,
            layout: LayoutKind::Grid,
            gap: 8,
            master_ratio: 0.55,
            twelve_hour_clock: false,
            default_bindings: true,
            xdg_autostart: true,
        }
    }
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Appearance {
    pub theme: Theme,
    pub font: Option<PathBuf>,
    pub font_index: u32,
    pub wallpaper: Option<PathBuf>,
    pub wallpaper_mode: WallpaperMode,
    pub border_width: i32,
    pub border_color: String,
    pub cursor_theme: Option<String>,
    pub cursor_size: u32,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: Theme::Dark,
            font: None,
            font_index: 0,
            wallpaper: None,
            wallpaper_mode: WallpaperMode::Fill,
            border_width: 2,
            border_color: "#7ac3b8".into(),
            cursor_theme: None,
            cursor_size: 24,
        }
    }
}

/// Colors of the panel, menus and notifications.
#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Theme {
    #[default]
    Dark,
    Light,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum WallpaperMode {
    #[default]
    Fill,
    Fit,
    Stretch,
    Center,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Keyboard {
    pub layout: Option<String>,
    pub variant: Option<String>,
    pub model: Option<String>,
    pub options: Option<String>,
    pub repeat_rate: i32,
    pub repeat_delay: i32,
    /// None follows GNOME's remembered Num Lock state.
    pub numlock: Option<bool>,
}

impl Default for Keyboard {
    fn default() -> Self {
        Self {
            layout: None,
            variant: None,
            model: None,
            options: None,
            repeat_rate: 25,
            repeat_delay: 600,
            numlock: None,
        }
    }
}

/// Reads `Option "XkbLayout" "jp"` style lines from an X11 keyboard configuration, as
/// written by `localectl set-x11-keymap`.
pub fn parse_x11_keyboard(text: &str) -> [Option<String>; 4] {
    let mut found: [Option<String>; 4] = Default::default();
    for line in text.lines() {
        let mut parts = line.split('"').skip(1).step_by(2);
        let (Some(key), Some(value)) = (parts.next(), parts.next()) else {
            continue;
        };
        let slot = match key {
            "XkbLayout" => 0,
            "XkbModel" => 1,
            "XkbVariant" => 2,
            "XkbOptions" => 3,
            _ => continue,
        };
        if !value.is_empty() {
            found[slot] = Some(value.to_owned());
        }
    }
    found
}

/// Reads `XKBLAYOUT=jp` style lines from `/etc/vconsole.conf`.
pub fn parse_vconsole(text: &str) -> [Option<String>; 4] {
    let mut found: [Option<String>; 4] = Default::default();
    for line in text.lines() {
        let Some((key, value)) = line.trim().split_once('=') else {
            continue;
        };
        let slot = match key {
            "XKBLAYOUT" => 0,
            "XKBMODEL" => 1,
            "XKBVARIANT" => 2,
            "XKBOPTIONS" => 3,
            _ => continue,
        };
        let value = value.trim().trim_matches('"');
        if !value.is_empty() {
            found[slot] = Some(value.to_owned());
        }
    }
    found
}

impl Keyboard {
    /// The keyboard to use: the configuration when it names a layout, otherwise the system
    /// settings (`XKB_DEFAULT_*`, then `localectl`'s X11 keymap, then `/etc/vconsole.conf`).
    pub fn with_system_defaults(&self) -> Self {
        if self.layout.is_some()
            || self.model.is_some()
            || self.variant.is_some()
            || self.options.is_some()
        {
            return self.clone();
        }
        let from_env = [
            "XKB_DEFAULT_LAYOUT",
            "XKB_DEFAULT_MODEL",
            "XKB_DEFAULT_VARIANT",
            "XKB_DEFAULT_OPTIONS",
        ]
        .map(|key| env::var(key).ok().filter(|value| !value.is_empty()));
        let system = if from_env[0].is_some() {
            from_env
        } else if let Ok(text) = fs::read_to_string("/etc/X11/xorg.conf.d/00-keyboard.conf") {
            parse_x11_keyboard(&text)
        } else {
            fs::read_to_string("/etc/vconsole.conf")
                .map(|text| parse_vconsole(&text))
                .unwrap_or_default()
        };
        let [layout, model, variant, options] = system;
        Self {
            layout,
            model,
            variant,
            options,
            ..self.clone()
        }
    }

    /// Whether to turn Num Lock on: the configuration, otherwise GNOME's remembered state.
    pub fn numlock_on(&self) -> bool {
        self.numlock.unwrap_or_else(|| {
            std::process::Command::new("gsettings")
                .args([
                    "get",
                    "org.gnome.desktop.peripherals.keyboard",
                    "numlock-state",
                ])
                .output()
                .is_ok_and(|output| String::from_utf8_lossy(&output.stdout).trim() == "true")
        })
    }

    pub fn layouts(&self) -> Vec<String> {
        self.layout
            .as_deref()
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|layout| !layout.is_empty())
            .map(str::to_owned)
            .collect()
    }
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Pointer {
    pub natural_scroll: Option<bool>,
    pub tap: Option<bool>,
    pub tap_drag: Option<bool>,
    pub disable_while_typing: Option<bool>,
    pub middle_emulation: Option<bool>,
    pub left_handed: Option<bool>,
    pub accel_speed: Option<f64>,
    pub accel_profile: Option<AccelProfile>,
    pub click_method: Option<ClickMethod>,
    pub scroll_factor: Option<f64>,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum AccelProfile {
    Flat,
    Adaptive,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ClickMethod {
    None,
    ButtonAreas,
    Clickfinger,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Idle {
    /// Seconds without input before locking; 0 disables.
    pub lock_after: u32,
    /// Seconds without input before turning displays off; 0 disables.
    pub screen_off_after: u32,
    pub lock_before_sleep: bool,
}

impl Default for Idle {
    fn default() -> Self {
        Self {
            lock_after: 300,
            screen_off_after: 600,
            lock_before_sleep: true,
        }
    }
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct NightLight {
    pub enabled: bool,
    pub start: String,
    pub end: String,
    pub temperature: u32,
}

impl Default for NightLight {
    fn default() -> Self {
        Self {
            enabled: false,
            start: "20:00".into(),
            end: "06:30".into(),
            temperature: 4000,
        }
    }
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Commands {
    pub lock: Option<String>,
    pub polkit_agent: Option<String>,
    pub display_settings: String,
    pub screenshot_dir: Option<PathBuf>,
    pub backlight: Option<String>,
}

impl Default for Commands {
    fn default() -> Self {
        Self {
            lock: None,
            polkit_agent: None,
            display_settings: "wdisplays".into(),
            screenshot_dir: None,
            backlight: None,
        }
    }
}

/// Window placement saved automatically while the session runs.
#[derive(Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct SessionSettings {
    /// Open the windows of the previous session again at login.
    pub restore_on_login: bool,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct AndroidMode {
    pub enabled: bool,
    pub project: usize,
}

impl Default for AndroidMode {
    fn default() -> Self {
        Self {
            enabled: false,
            project: 8,
        }
    }
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct GameMode {
    /// The project games are placed in and shown on (1–9).
    pub project: usize,
    /// Display connector used for new game windows.
    pub output: Option<String>,
    /// Game window app IDs (with optional wildcards) used for display placement.
    pub app_ids: Vec<String>,
    /// Windows kept open when game mode starts (app_id patterns, `*` allowed).
    pub keep: Vec<String>,
    /// Put Steam games on the game project and float Steam's small windows.
    pub steam_rules: bool,
}

impl Default for GameMode {
    fn default() -> Self {
        Self {
            project: PROJECT_COUNT,
            output: None,
            app_ids: ["steam_app_*", "gamescope*"].map(str::to_owned).to_vec(),
            keep: [
                "steam",
                "steam_app_*",
                "gamescope*",
                "heroic",
                "com.heroicgameslauncher.hgl",
                "lutris",
                "net.lutris.Lutris",
            ]
            .map(str::to_owned)
            .to_vec(),
            steam_rules: true,
        }
    }
}

impl GameMode {
    pub fn matches_game(&self, app_id: Option<&str>) -> bool {
        app_id.is_some_and(|id| self.app_ids.iter().any(|pattern| glob(pattern, id)))
    }

    pub fn keeps(&self, app_id: Option<&str>) -> bool {
        app_id.is_some_and(|id| self.keep.iter().any(|pattern| glob(pattern, id)))
    }
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct DisplaySettings {
    pub primary: Option<String>,
}

/// Steam's own windows other than the main window (friends list, settings, sign-in,
/// notifications) are small and float better than they tile.
pub fn is_steam_popup(app_id: Option<&str>, title: &str) -> bool {
    app_id.is_some_and(|id| id.eq_ignore_ascii_case("steam"))
        && !title.is_empty()
        && title != "Steam"
}

pub fn is_steam_game(app_id: Option<&str>) -> bool {
    app_id.is_some_and(|id| id.starts_with("steam_app_"))
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Rule {
    pub app_id: Option<String>,
    pub title: Option<String>,
    pub project: Option<usize>,
    pub output: Option<String>,
    pub floating: Option<bool>,
    pub maximized: Option<bool>,
    pub fullscreen: Option<bool>,
    pub size: Option<[i32; 2]>,
}

impl Rule {
    pub fn matches(&self, app_id: Option<&str>, title: &str) -> bool {
        if self.app_id.is_none() && self.title.is_none() {
            return false;
        }
        self.app_id
            .as_deref()
            .is_none_or(|pattern| app_id.is_some_and(|id| glob(pattern, id)))
            && self
                .title
                .as_deref()
                .is_none_or(|pattern| glob(pattern, title))
    }
}

/// Case-insensitive match where `*` stands for any text.
pub fn glob(pattern: &str, text: &str) -> bool {
    let pattern = pattern.to_lowercase();
    let text = text.to_lowercase();
    let parts: Vec<_> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == text;
    }
    let mut rest = text.as_str();
    for (index, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if index == 0 {
            let Some(stripped) = rest.strip_prefix(part) else {
                return false;
            };
            rest = stripped;
        } else if index == parts.len() - 1 {
            return rest.ends_with(part);
        } else {
            let Some(position) = rest.find(part) else {
                return false;
            };
            rest = &rest[position + part.len()..];
        }
    }
    true
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct OutputConfig {
    pub name: String,
    pub enabled: Option<bool>,
    pub mode: Option<String>,
    pub scale: Option<f64>,
    pub position: Option<[i32; 2]>,
    pub transform: Option<String>,
}

pub const TRANSFORMS: &[&str] = &[
    "normal",
    "90",
    "180",
    "270",
    "flipped",
    "flipped-90",
    "flipped-180",
    "flipped-270",
];

impl OutputConfig {
    /// Rejects values wlr-randr would refuse, so a bad entry is not saved.
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("A display needs a name".into());
        }
        if let Some(scale) = self.scale {
            if !(0.25..=8.0).contains(&scale) {
                return Err(format!("{}: scale must be 0.25–8", self.name));
            }
        }
        if let Some(transform) = &self.transform {
            if !TRANSFORMS.contains(&transform.as_str()) {
                return Err(format!("{}: unknown rotation {transform}", self.name));
            }
        }
        if let Some(mode) = &self.mode {
            let (size, refresh) = mode.split_once('@').unwrap_or((mode, ""));
            let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
            let size_ok = size
                .split_once('x')
                .is_some_and(|(width, height)| digits(width) && digits(height));
            let refresh = refresh.strip_suffix("Hz").unwrap_or(refresh);
            let refresh_ok = !mode.contains('@')
                || refresh
                    .parse::<f64>()
                    .is_ok_and(|rate| rate > 0.0 && rate < 1000.0);
            if !size_ok || !refresh_ok {
                return Err(format!("{}: invalid mode {mode}", self.name));
            }
        }
        Ok(())
    }

    pub fn wlr_randr_args(&self) -> Vec<String> {
        let mut args = vec!["--output".into(), self.name.clone()];
        if self.enabled == Some(false) {
            args.push("--off".into());
            return args;
        }
        if self.enabled == Some(true) {
            args.push("--on".into());
        }
        if let Some(mode) = &self.mode {
            args.extend(["--mode".into(), mode.clone()]);
        }
        if let Some(scale) = self.scale {
            args.extend(["--scale".into(), scale.to_string()]);
        }
        if let Some([x, y]) = self.position {
            args.extend(["--pos".into(), format!("{x},{y}")]);
        }
        if let Some(transform) = &self.transform {
            args.extend(["--transform".into(), transform.clone()]);
        }
        args
    }
}

pub fn path() -> Option<PathBuf> {
    if let Some(path) = env::var_os("KAWARAWM_CONFIG") {
        return Some(PathBuf::from(path));
    }
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|home| home.join(".config"))
        })
        .map(|config| config.join("kawarawm/config.toml"))
}

/// Expands a leading `~/` to the home directory.
pub fn expand_home(path: &Path) -> PathBuf {
    match (path.strip_prefix("~"), env::var_os("HOME")) {
        (Ok(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => path.to_path_buf(),
    }
}

pub fn parse(text: &str) -> Result<Config, String> {
    let mut config: Config = toml::from_str(text).map_err(|error| error.to_string())?;
    for path in [
        &mut config.appearance.font,
        &mut config.appearance.wallpaper,
        &mut config.commands.screenshot_dir,
    ]
    .into_iter()
    .flatten()
    {
        *path = expand_home(path);
    }
    config.general.gap = config.general.gap.clamp(0, 64);
    config.general.master_ratio = config.general.master_ratio.clamp(0.1, 0.9);
    config.appearance.border_width = config.appearance.border_width.clamp(0, 16);
    config.appearance.cursor_size = config.appearance.cursor_size.clamp(8, 256);
    config.keyboard.repeat_rate = config.keyboard.repeat_rate.clamp(0, 200);
    config.keyboard.repeat_delay = config.keyboard.repeat_delay.clamp(0, 5000);
    if !(1..=PROJECT_COUNT).contains(&config.game_mode.project) {
        return Err(format!("game_mode project must be 1–{PROJECT_COUNT}"));
    }
    if !(1..=PROJECT_COUNT).contains(&config.android_mode.project) {
        return Err(format!("android_mode project must be 1–{PROJECT_COUNT}"));
    }
    for rule in &config.rules {
        if rule
            .project
            .is_some_and(|project| !(1..=PROJECT_COUNT).contains(&project))
        {
            return Err(format!("rule project must be 1–{PROJECT_COUNT}"));
        }
    }
    Ok(config)
}

/// Loads the configuration. A missing file yields the defaults; a broken file yields the
/// defaults and an error message to show.
pub fn load() -> (Config, Option<String>) {
    let Some(path) = path() else {
        return (Config::default(), None);
    };
    load_from(&path)
}

pub fn load_from(path: &Path) -> (Config, Option<String>) {
    match fs::read_to_string(path) {
        Ok(text) => match parse(&text) {
            Ok(config) => (config, None),
            Err(error) => (
                Config::default(),
                Some(format!("{}: {error}", path.display())),
            ),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => (Config::default(), None),
        Err(error) => (
            Config::default(),
            Some(format!("{}: {error}", path.display())),
        ),
    }
}

pub fn parse_color(value: &str) -> Option<u32> {
    let hex = value.trim().strip_prefix('#')?;
    (hex.len() == 6)
        .then(|| u32::from_str_radix(hex, 16).ok())
        .flatten()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Chord {
    pub keysym: u32,
    pub modifiers: u32,
}

pub const SHIFT: u32 = 1;
pub const CTRL: u32 = 4;
pub const ALT: u32 = 8;
pub const SUPER: u32 = 64;

fn keysym(name: &str) -> Option<u32> {
    let library = xkbcommon_dl::xkbcommon_option()?;
    let name = CString::new(name).ok()?;
    // xkb_keysym_from_name only reads the NUL-terminated name.
    let lookup = |flags| unsafe { (library.xkb_keysym_from_name)(name.as_ptr(), flags) };
    let sym = lookup(xkbcommon_dl::xkb_keysym_flags::XKB_KEYSYM_NO_FLAGS);
    let sym = if sym == 0 {
        lookup(xkbcommon_dl::xkb_keysym_flags::XKB_KEYSYM_CASE_INSENSITIVE)
    } else {
        sym
    };
    (sym != 0).then_some(sym)
}

/// Parses chords such as `Super+Shift+Return` or `XF86AudioRaiseVolume`.
pub fn parse_chord(text: &str) -> Result<Chord, String> {
    let mut modifiers = 0;
    let parts: Vec<_> = text.split('+').map(str::trim).collect();
    let Some((key, mods)) = parts.split_last() else {
        return Err(format!("empty key binding: {text:?}"));
    };
    for modifier in mods {
        modifiers |= match modifier.to_lowercase().as_str() {
            "super" | "logo" | "win" | "mod4" => SUPER,
            "alt" | "mod1" => ALT,
            "ctrl" | "control" => CTRL,
            "shift" => SHIFT,
            _ => return Err(format!("unknown modifier {modifier:?} in {text:?}")),
        };
    }
    let key = match key.to_lowercase().as_str() {
        "enter" => "Return",
        "esc" => "Escape",
        "space" => "space",
        "tab" => "Tab",
        _ => key,
    };
    let keysym = if key.chars().count() == 1 {
        let c = key.chars().next().unwrap().to_ascii_lowercase();
        if c.is_ascii_graphic() {
            u32::from(c)
        } else {
            keysym(key).ok_or_else(|| format!("unknown key {key:?}"))?
        }
    } else {
        keysym(key).ok_or_else(|| format!("unknown key {key:?}"))?
    };
    Ok(Chord { keysym, modifiers })
}

fn direction(value: &str) -> Result<Dir, String> {
    match value {
        "left" => Ok(Dir::Left),
        "right" => Ok(Dir::Right),
        "up" => Ok(Dir::Up),
        "down" => Ok(Dir::Down),
        _ => Err(format!("unknown direction {value:?}")),
    }
}

fn project(value: &str) -> Result<usize, String> {
    value
        .parse::<usize>()
        .ok()
        .filter(|project| (1..=PROJECT_COUNT).contains(project))
        .map(|project| project - 1)
        .ok_or_else(|| format!("project must be 1–{PROJECT_COUNT}"))
}

/// Parses a binding action. `None` unbinds the chord.
pub fn parse_action(text: &str) -> Result<Option<Action>, String> {
    let text = text.trim();
    let (name, argument) = text
        .split_once(char::is_whitespace)
        .map_or((text, ""), |(name, rest)| (name, rest.trim()));
    let action = match (name, argument) {
        ("none", "") => return Ok(None),
        ("spawn", command) if !command.is_empty() => Action::Spawn(command.into()),
        ("terminal", "") => Action::Desktop(Control::Terminal, None),
        ("files", folder) => Action::OpenFolder(
            Some(folder)
                .filter(|folder| !folder.is_empty())
                .map(|folder| expand_home(Path::new(folder))),
        ),
        ("launcher", "") => Action::Desktop(Control::Apps, None),
        ("settings", "") => Action::Desktop(Control::Settings(settings::Page::Current), None),
        ("shortcuts", "") => Action::Desktop(Control::Settings(settings::Page::Shortcuts), None),
        ("power-menu", "") => Action::Desktop(Control::Power, None),
        ("clipboard", "") => Action::Desktop(Control::Clipboard, None),
        ("notifications", "") => Action::Desktop(Control::Notifications, None),
        ("dismiss-notifications", "") => Action::DismissNotifications,
        ("close", "") => Action::CloseFocused,
        ("maximize", "") => Action::ToggleMaximize,
        ("fullscreen", "") => Action::ToggleFullscreen,
        ("float", "") => Action::ToggleFloating,
        ("cycle-windows", "") => Action::CycleWindow,
        ("focus", dir) => Action::FocusDir(direction(dir)?),
        ("swap", dir) => Action::SwapDir(direction(dir)?),
        ("promote", "") => Action::Promote,
        ("layout", "next") => Action::NextLayout,
        ("layout", "grid") => Action::SetLayout(LayoutKind::Grid),
        ("layout", "master") => Action::SetLayout(LayoutKind::Master),
        ("layout", "monocle") => Action::SetLayout(LayoutKind::Monocle),
        ("master-ratio", delta) => {
            let delta: f32 = delta
                .parse()
                .map_err(|_| format!("master-ratio needs a number such as +0.05: {delta:?}"))?;
            Action::MasterRatio((delta * 100.0).round() as i32)
        }
        ("project", "next") => Action::StepProject(1),
        ("project", "previous" | "prev") => Action::StepProject(-1),
        ("project", value) => Action::SwitchProject(project(value)?),
        ("send-to-project", value) => Action::SendToProject(project(value)?),
        ("next-output", "") => Action::NextOutput,
        ("save-project", "") => Action::ProjectSession(SessionAction::Save),
        ("restore-project", "") => Action::ProjectSession(SessionAction::Restore),
        ("close-project", "") => Action::ProjectSession(SessionAction::Close),
        ("lock", "") => Action::Power(PowerAction::Lock),
        ("logout", "") => Action::Power(PowerAction::Logout),
        ("suspend", "") => Action::Power(PowerAction::Suspend),
        ("screenshot", "" | "output") => Action::Screenshot(ScreenshotKind::Output),
        ("screenshot", "area") => Action::Screenshot(ScreenshotKind::Area),
        ("screenshot", "window") => Action::Screenshot(ScreenshotKind::Window),
        ("volume", "up") => Action::Media(MediaKey::VolumeUp),
        ("volume", "down") => Action::Media(MediaKey::VolumeDown),
        ("volume", "mute") => Action::Media(MediaKey::Mute),
        ("mic", "mute") => Action::Media(MediaKey::MicMute),
        ("brightness", "up") => Action::Media(MediaKey::BrightnessUp),
        ("brightness", "down") => Action::Media(MediaKey::BrightnessDown),
        ("media", "play-pause") => Action::Media(MediaKey::PlayPause),
        ("media", "next") => Action::Media(MediaKey::Next),
        ("media", "previous") => Action::Media(MediaKey::Previous),
        ("media", "stop") => Action::Media(MediaKey::Stop),
        ("night-light", "") => Action::NightLight,
        ("game-mode", "") => Action::GameMode,
        ("android-mode", "") => Action::AndroidMode,
        ("keyboard-layout", "" | "next") => Action::KeyboardLayout,
        ("reload-config", "") => Action::ReloadConfig,
        _ => return Err(format!("unknown action {text:?}")),
    };
    Ok(Some(action))
}

/// The built-in bindings, written in the same syntax as the configuration file.
pub const DEFAULT_BINDINGS: &[(&str, &str)] = &[
    ("Super+Return", "terminal"),
    ("Super+E", "files"),
    ("Super+Space", "launcher"),
    ("Super+comma", "settings"),
    ("Super+F1", "shortcuts"),
    ("Super+Q", "close"),
    ("Super+F", "maximize"),
    ("Super+F11", "fullscreen"),
    ("Super+Shift+Space", "float"),
    ("Super+Alt+Tab", "cycle-windows"),
    ("Super+Left", "focus left"),
    ("Super+Right", "focus right"),
    ("Super+Up", "focus up"),
    ("Super+Down", "focus down"),
    ("Super+Shift+Left", "swap left"),
    ("Super+Shift+Right", "swap right"),
    ("Super+Shift+Up", "swap up"),
    ("Super+Shift+Down", "swap down"),
    ("Super+Shift+Return", "promote"),
    ("Super+Tab", "layout next"),
    ("Super+Ctrl+Left", "master-ratio -0.05"),
    ("Super+Ctrl+Right", "master-ratio +0.05"),
    ("Super+Alt+Down", "project next"),
    ("Super+Alt+Up", "project previous"),
    ("Super+Alt+M", "next-output"),
    ("Super+Alt+S", "save-project"),
    ("Super+Alt+O", "restore-project"),
    ("Super+Alt+X", "close-project"),
    ("Super+L", "lock"),
    ("Ctrl+Alt+Delete", "power-menu"),
    ("Super+V", "clipboard"),
    ("Super+N", "notifications"),
    ("Super+Shift+N", "dismiss-notifications"),
    ("Super+Alt+N", "night-light"),
    ("Super+Alt+G", "game-mode"),
    ("Super+Alt+Space", "keyboard-layout next"),
    ("Super+Alt+R", "reload-config"),
    ("Print", "screenshot"),
    ("Shift+Print", "screenshot area"),
    ("Alt+Print", "screenshot window"),
    ("Super+Shift+S", "screenshot area"),
    ("XF86AudioRaiseVolume", "volume up"),
    ("XF86AudioLowerVolume", "volume down"),
    ("XF86AudioMute", "volume mute"),
    ("XF86AudioMicMute", "mic mute"),
    ("XF86MonBrightnessUp", "brightness up"),
    ("XF86MonBrightnessDown", "brightness down"),
    ("XF86AudioPlay", "media play-pause"),
    ("XF86AudioPause", "media play-pause"),
    ("XF86AudioNext", "media next"),
    ("XF86AudioPrev", "media previous"),
    ("XF86AudioStop", "media stop"),
];

/// Resolves the final binding table: defaults (unless disabled), overridden by the user's
/// `[bindings]`, plus the numbered project keys. Returns the table and any parse errors.
pub fn bindings(config: &Config) -> (BTreeMap<Chord, Action>, Vec<String>) {
    let mut table = BTreeMap::new();
    let mut errors = Vec::new();
    let mut insert = |key: &str, action: &str, table: &mut BTreeMap<Chord, Action>| match (
        parse_chord(key),
        parse_action(action),
    ) {
        (Ok(chord), Ok(Some(action))) => {
            table.insert(chord, action);
        }
        (Ok(chord), Ok(None)) => {
            table.remove(&chord);
        }
        (Err(error), _) | (_, Err(error)) => errors.push(error),
    };
    if config.general.default_bindings {
        for (key, action) in DEFAULT_BINDINGS {
            insert(key, action, &mut table);
        }
        for project in 1..=PROJECT_COUNT {
            insert(
                &format!("Super+Alt+{project}"),
                &format!("project {project}"),
                &mut table,
            );
            insert(
                &format!("Super+Alt+Shift+{project}"),
                &format!("send-to-project {project}"),
                &mut table,
            );
        }
    }
    for (key, action) in &config.bindings {
        insert(key, action, &mut table);
    }
    (table, errors)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_full_configuration() {
        let config = parse(
            r##"
            autostart = ["nm-applet"]
            [general]
            terminal = "foot"
            layout = "master"
            gap = 100
            [appearance]
            wallpaper = "/tmp/w.png"
            border_color = "#ff0000"
            [keyboard]
            layout = "jp,us"
            repeat_rate = 30
            [touchpad]
            tap = true
            natural_scroll = true
            accel_profile = "flat"
            [idle]
            lock_after = 0
            [night_light]
            enabled = true
            [bindings]
            "Super+Return" = "spawn foot -e htop"
            "Super+Q" = "none"
            [[rule]]
            app_id = "org.gnome.Calculator"
            floating = true
            [[rule]]
            app_id = "firefox*"
            project = 2
            [[output]]
            name = "eDP-1"
            scale = 1.5
            "##,
        )
        .unwrap();
        assert_eq!(config.general.layout, LayoutKind::Master);
        assert_eq!(config.general.gap, 64);
        assert_eq!(config.keyboard.layouts(), ["jp", "us"]);
        assert_eq!(config.touchpad.accel_profile, Some(AccelProfile::Flat));
        assert_eq!(config.idle.lock_after, 0);
        assert_eq!(config.rules.len(), 2);
        assert_eq!(
            config.outputs[0].wlr_randr_args(),
            ["--output", "eDP-1", "--scale", "1.5"]
        );
        assert_eq!(parse_color(&config.appearance.border_color), Some(0xff0000));
        assert_eq!(
            expand_home(Path::new("~/w.png")),
            PathBuf::from(env::var_os("HOME").unwrap()).join("w.png")
        );
        assert!(parse("[general]\nunknown = 1").is_err());
        assert!(parse("[[rule]]\napp_id = \"x\"\nproject = 10").is_err());
    }

    #[test]
    fn reads_the_system_keyboard_layout() {
        let x11 = "Section \"InputClass\"\n        Identifier \"system-keyboard\"\n        MatchIsKeyboard \"on\"\n        Option \"XkbLayout\" \"jp,us\"\n        Option \"XkbOptions\" \"ctrl:nocaps\"\nEndSection\n";
        assert_eq!(
            parse_x11_keyboard(x11),
            [Some("jp,us".into()), None, None, Some("ctrl:nocaps".into())]
        );
        assert_eq!(
            parse_vconsole("KEYMAP=jp\nXKBLAYOUT=\"jp\"\n"),
            [Some("jp".into()), None, None, None]
        );
        let configured = Keyboard {
            layout: Some("us".into()),
            ..Keyboard::default()
        };
        assert_eq!(
            configured.with_system_defaults().layout.as_deref(),
            Some("us")
        );
    }

    #[test]
    fn recognises_games_and_steam_windows() {
        let game = GameMode::default();
        assert!(game.keeps(Some("steam_app_1091500")));
        assert!(game.keeps(Some("steam")));
        assert!(!game.keeps(Some("code")));
        assert!(!game.keeps(None));
        assert!(is_steam_game(Some("steam_app_570")));
        assert!(is_steam_popup(Some("steam"), "Friends List"));
        assert!(!is_steam_popup(Some("steam"), "Steam"));
        assert!(!is_steam_popup(Some("steam"), ""));
        assert!(parse("[game_mode]\nproject = 0").is_err());
        assert!(!parse("").unwrap().session.restore_on_login);
        assert!(
            parse("[session]\nrestore_on_login = true")
                .unwrap()
                .session
                .restore_on_login
        );
    }

    #[test]
    fn matches_rules_with_globs() {
        assert!(glob("firefox*", "firefox-esr"));
        assert!(glob("*calc*", "org.gnome.Calculator"));
        assert!(glob("Steam", "steam"));
        assert!(!glob("steam", "steamwebhelper"));
        let rule = Rule {
            app_id: Some("org.gnome.*".into()),
            title: Some("*Preferences*".into()),
            ..Rule::default()
        };
        assert!(rule.matches(Some("org.gnome.Nautilus"), "Preferences"));
        assert!(!rule.matches(Some("org.gnome.Nautilus"), "Home"));
        assert!(!Rule::default().matches(Some("x"), "y"));
    }

    #[test]
    fn parses_actions() {
        assert!(matches!(
            parse_action("spawn foot -e htop"),
            Ok(Some(Action::Spawn(command))) if command == "foot -e htop"
        ));
        assert!(matches!(
            parse_action("project 3"),
            Ok(Some(Action::SwitchProject(2)))
        ));
        assert!(matches!(
            parse_action("master-ratio -0.05"),
            Ok(Some(Action::MasterRatio(-5)))
        ));
        assert!(matches!(parse_action("none"), Ok(None)));
        assert!(parse_action("project 0").is_err());
        assert!(parse_action("fly").is_err());
    }

    #[test]
    fn parses_chords_when_xkbcommon_is_available() {
        if xkbcommon_dl::xkbcommon_option().is_none() {
            return;
        }
        assert_eq!(
            parse_chord("Super+Shift+Return"),
            Ok(Chord {
                keysym: 0xff0d,
                modifiers: SUPER | SHIFT
            })
        );
        assert_eq!(parse_chord("Super+Q").unwrap().keysym, u32::from(b'q'));
        assert_eq!(
            parse_chord("XF86AudioRaiseVolume").unwrap().keysym,
            0x1008ff13
        );
        assert!(parse_chord("Hyper+Q").is_err());
        let (table, errors) = bindings(&Config::default());
        assert!(errors.is_empty(), "{errors:?}");
        assert!(table.len() > 60);
    }
}
