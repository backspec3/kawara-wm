use crate::{apps, locale::tr, sound, tr, Wm};
use std::{
    collections::HashSet,
    env,
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::Duration,
};
use wayland_client::{Connection, QueueHandle};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Wifi,
    Bluetooth,
    Audio,
}

impl Kind {
    pub const ALL: [Self; 3] = [Self::Wifi, Self::Bluetooth, Self::Audio];

    pub fn title(self) -> &'static str {
        match self {
            Self::Wifi => "Wi-Fi",
            Self::Bluetooth => "Bluetooth",
            Self::Audio => tr("Volume"),
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Wifi => 0,
            Self::Bluetooth => 1,
            Self::Audio => 2,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation {
    WifiPower(bool),
    Scan,
    ConnectWifi { bssid: String, ask: bool },
    BluetoothPower(bool),
    BluetoothDevice { address: String, connect: bool },
    VolumeSlider,
    SetVolume(u8),
    Mute,
    Output(sound::Target),
    Settings(Kind),
}

pub type Entry = (String, Operation);

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Status {
    pub wifi: Option<bool>,
    pub wifi_connected: bool,
    pub bluetooth: Option<bool>,
    pub bluetooth_connected: bool,
    pub audio: Option<(u8, bool)>,
}

#[derive(Default, PartialEq, Eq)]
pub struct Menu {
    pub entries: Vec<Entry>,
    pub message: String,
}

enum Request {
    Watch(Option<Kind>),
    Apply(Kind, Operation),
}

struct Update {
    status: Status,
    menu: Option<(Kind, Menu)>,
    finished: Option<(Kind, Result<(), String>)>,
}

pub struct Quick {
    requests: Sender<Request>,
    updates: Receiver<Update>,
    pub status: Status,
    menus: [Option<Menu>; 3],
    pending: Option<Kind>,
    error: Option<(Kind, String)>,
}

impl Quick {
    pub fn new(connection: Connection, queue: QueueHandle<Wm>) -> Self {
        let (requests, request_rx) = mpsc::channel();
        let (update_tx, updates) = mpsc::channel();
        let _ = requests.send(Request::Watch(None));
        thread::spawn(move || worker(request_rx, update_tx, connection, queue));
        Self {
            requests,
            updates,
            status: Status::default(),
            menus: Default::default(),
            pending: None,
            error: None,
        }
    }

    pub fn watch(&mut self, kind: Option<Kind>) {
        let _ = self.requests.send(Request::Watch(kind));
    }

    pub fn apply(&mut self, kind: Kind, operation: Operation) -> bool {
        if self.pending.is_some() {
            return false;
        }
        if let Some(result) = launch(&operation) {
            self.error = result.err().map(|error| (kind, error));
            return self.error.is_none();
        }
        if self.requests.send(Request::Apply(kind, operation)).is_ok() {
            self.pending = Some(kind);
            self.error = None;
        }
        false
    }

    pub fn entries(&self, kind: Kind) -> &[Entry] {
        self.menus[kind.index()]
            .as_ref()
            .map_or(&[], |menu| &menu.entries)
    }

    pub fn message(&self, kind: Kind) -> &str {
        if let Some((_, error)) = self.error.as_ref().filter(|(failed, _)| *failed == kind) {
            return error;
        }
        if self.pending == Some(kind) {
            return tr("Applying…");
        }
        self.menus[kind.index()]
            .as_ref()
            .map_or(tr("Loading…"), |menu| menu.message.as_str())
    }

    pub fn update(&mut self) -> bool {
        let mut changed = false;
        while let Ok(update) = self.updates.try_recv() {
            changed |= self.status != update.status;
            self.status = update.status;
            if let Some((kind, menu)) = update.menu {
                let known = &mut self.menus[kind.index()];
                changed |= known.as_ref() != Some(&menu);
                *known = Some(menu);
            }
            if let Some((kind, result)) = update.finished {
                changed = true;
                self.pending = None;
                self.error = result.err().map(|error| (kind, error));
            }
        }
        changed
    }
}

fn worker(
    requests: Receiver<Request>,
    updates: Sender<Update>,
    connection: Connection,
    queue: QueueHandle<Wm>,
) {
    let mut watching = None;
    loop {
        let mut finished = None;
        let mut rescan = false;
        match requests.recv_timeout(Duration::from_secs(5)) {
            Ok(Request::Watch(kind)) => watching = kind,
            Ok(Request::Apply(kind, operation)) => {
                rescan = operation == Operation::Scan;
                finished = Some((kind, apply(operation)));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        let status = status();
        let menu = watching.map(|kind| (kind, menu(kind, &status, rescan)));
        if updates
            .send(Update {
                status,
                menu,
                finished,
            })
            .is_err()
        {
            break;
        }
        connection.display().sync(&queue, ());
        let _ = connection.flush();
    }
}

fn run(seconds: u8, program: &str, arguments: &[&str]) -> Result<String, String> {
    let output = Command::new("timeout")
        .args(["--kill-after=2s"])
        .arg(seconds.to_string())
        .arg(program)
        .args(arguments)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("{program}: {error}"))?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let detail = String::from_utf8_lossy(if output.stderr.is_empty() {
        &output.stdout
    } else {
        &output.stderr
    });
    let detail = detail.lines().find(|line| !line.trim().is_empty());
    Err(match (output.status.code(), detail) {
        (Some(124), _) => format!("{program}: timed out"),
        (_, Some(line)) => line.chars().filter(|c| !c.is_control()).take(200).collect(),
        _ => format!("{program}: {}", output.status),
    })
}

fn status() -> Status {
    let wifi = run(2, "nmcli", &["radio", "wifi"])
        .ok()
        .and_then(|value| match value.trim() {
            "enabled" => Some(true),
            "disabled" => Some(false),
            _ => None,
        });
    let wifi_connected = wifi == Some(true)
        && run(2, "nmcli", &["-t", "-f", "TYPE,STATE", "device", "status"])
            .is_ok_and(|value| value.lines().any(|line| line.starts_with("wifi:connected")));
    let bluetooth = run(2, "bluetoothctl", &["show"]).ok().and_then(|value| {
        value.lines().find_map(|line| match line.trim() {
            "Powered: yes" => Some(true),
            "Powered: no" => Some(false),
            _ => None,
        })
    });
    let bluetooth_connected = bluetooth == Some(true)
        && run(2, "bluetoothctl", &["devices", "Connected"])
            .is_ok_and(|value| devices(&value).next().is_some());
    let audio = run(2, "wpctl", &["get-volume", "@DEFAULT_AUDIO_SINK@"])
        .ok()
        .and_then(|value| parse_volume(&value));
    Status {
        wifi,
        wifi_connected,
        bluetooth,
        bluetooth_connected,
        audio,
    }
}

fn parse_volume(value: &str) -> Option<(u8, bool)> {
    let mut words = value.trim().strip_prefix("Volume:")?.split_whitespace();
    let volume: f32 = words.next()?.parse().ok()?;
    Some((
        (volume * 100.0).round().clamp(0.0, 255.0) as u8,
        words.any(|word| word == "[MUTED]"),
    ))
}

fn mac(value: &str) -> bool {
    value.len() == 17
        && value.split(':').count() == 6
        && value
            .split(':')
            .all(|part| part.len() == 2 && part.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

fn devices(value: &str) -> impl Iterator<Item = (&str, &str)> {
    value.lines().filter_map(|line| {
        let (address, name) = line.strip_prefix("Device ")?.split_once(' ')?;
        mac(address).then_some((address, name))
    })
}

// nmcli escapes both colons and backslashes in terse field output.
fn nm_fields(line: &str) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut chars = line.chars();
    while let Some(character) = chars.next() {
        match character {
            ':' => fields.push(String::new()),
            '\\' => {
                if let Some(escaped) = chars.next() {
                    fields.last_mut().unwrap().push(escaped);
                }
            }
            _ => fields.last_mut().unwrap().push(character),
        }
    }
    fields
}

fn wifi_entries(value: &str, saved: &HashSet<String>) -> Vec<Entry> {
    let mut networks: Vec<_> = value
        .lines()
        .filter_map(|line| {
            let fields = nm_fields(line);
            let [active, bssid, ssid, security] = fields.as_slice() else {
                return None;
            };
            if ssid.is_empty() || !mac(bssid) {
                return None;
            }
            Some((active == "*", ssid.clone(), bssid.clone(), security.clone()))
        })
        .collect();
    // Keep the connected access point ahead of other access points advertising its SSID.
    networks.sort_by_key(|(active, _, _, _)| !active);
    let mut seen = HashSet::new();
    networks
        .into_iter()
        .filter_map(|(active, ssid, bssid, security)| {
            if !seen.insert((ssid.clone(), security.clone())) {
                return None;
            }
            let secure = !matches!(security.as_str(), "" | "--" | "OWE");
            let label = if active {
                format!("✓  {ssid} · {}", tr("Connected"))
            } else if secure {
                format!("{ssid} · {security}")
            } else {
                ssid.clone()
            };
            Some((
                label,
                Operation::ConnectWifi {
                    bssid,
                    ask: secure && !saved.contains(&ssid),
                },
            ))
        })
        .collect()
}

fn saved_wifi() -> HashSet<String> {
    let Ok(profiles) = run(
        2,
        "nmcli",
        &["-t", "-f", "TYPE,UUID,NAME", "connection", "show"],
    ) else {
        return HashSet::new();
    };
    // The connection name usually matches the SSID. Custom profile names can
    // still use nmcli's normal secret prompt, which reuses any saved credentials.
    profiles
        .lines()
        .filter_map(|line| {
            let fields = nm_fields(line);
            let [kind, _, name] = fields.as_slice() else {
                return None;
            };
            matches!(kind.as_str(), "802-11-wireless" | "wifi").then(|| name.clone())
        })
        .collect()
}

fn audio_entries(outputs: Vec<sound::Output>) -> impl Iterator<Item = Entry> {
    outputs.into_iter().map(|output| {
        (
            if output.selected {
                format!("✓  {}", output.label)
            } else {
                output.label
            },
            Operation::Output(output.target),
        )
    })
}

/// The sinks `wpctl status` lists, for systems without `pw-dump`.
fn audio_outputs(value: &str) -> impl Iterator<Item = Entry> + '_ {
    let mut sinks = false;
    value.lines().filter_map(move |line| {
        let line = line.trim_start_matches([' ', '│', '├', '└', '─']);
        if line.ends_with(':') {
            sinks = line == "Sinks:";
            return None;
        }
        if !sinks {
            return None;
        }
        let selected = line.starts_with('*');
        let (id, label) = line.trim_start_matches(['*', ' ']).split_once(". ")?;
        let mut label = label.trim();
        if let Some((name, _)) = label.rsplit_once(" [vol:") {
            label = name.trim_end();
        }
        Some((
            if selected {
                format!("✓  {label}")
            } else {
                label.to_owned()
            },
            Operation::Output(sound::Target::Node(id.trim().parse().ok()?)),
        ))
    })
}

fn menu(kind: Kind, status: &Status, rescan: bool) -> Menu {
    let mut menu = Menu::default();
    let (settings, unavailable) = match kind {
        Kind::Wifi => (tr("Network settings…"), tr("Wi-Fi unavailable")),
        Kind::Bluetooth => (tr("Pair a new device…"), tr("Bluetooth unavailable")),
        Kind::Audio => (tr("Open sound mixer…"), tr("Audio unavailable")),
    };
    match kind {
        Kind::Wifi if status.wifi.is_some() => {
            let on = status.wifi == Some(true);
            menu.entries.push((
                if on {
                    tr("Turn Wi-Fi off")
                } else {
                    tr("Turn Wi-Fi on")
                }
                .into(),
                Operation::WifiPower(!on),
            ));
            menu.entries
                .push((settings.into(), Operation::Settings(kind)));
            if on {
                menu.entries
                    .push((tr("Scan for networks").into(), Operation::Scan));
                let scan = if rescan { "yes" } else { "auto" };
                match run(
                    8,
                    "nmcli",
                    &[
                        "--wait",
                        "6",
                        "-t",
                        "-f",
                        "IN-USE,BSSID,SSID,SECURITY",
                        "device",
                        "wifi",
                        "list",
                        "--rescan",
                        scan,
                    ],
                ) {
                    Ok(value) => {
                        let networks = wifi_entries(&value, &saved_wifi());
                        if networks.is_empty() {
                            menu.message = tr("No Wi-Fi networks found").into();
                        }
                        menu.entries.extend(networks);
                    }
                    Err(error) => menu.message = error,
                }
            }
        }
        Kind::Bluetooth if status.bluetooth.is_some() => {
            let on = status.bluetooth == Some(true);
            menu.entries.push((
                if on {
                    tr("Turn Bluetooth off")
                } else {
                    tr("Turn Bluetooth on")
                }
                .into(),
                Operation::BluetoothPower(!on),
            ));
            menu.entries
                .push((settings.into(), Operation::Settings(kind)));
            if on {
                let connected = run(2, "bluetoothctl", &["devices", "Connected"]);
                match (run(2, "bluetoothctl", &["devices", "Paired"]), connected) {
                    (Ok(paired), Ok(connected)) => {
                        let connected: HashSet<_> =
                            devices(&connected).map(|(address, _)| address).collect();
                        for (address, name) in devices(&paired) {
                            let active = connected.contains(address);
                            let action = if active {
                                tr("Disconnect")
                            } else {
                                tr("Connect")
                            };
                            menu.entries.push((
                                format!("{name} · {action}"),
                                Operation::BluetoothDevice {
                                    address: address.into(),
                                    connect: !active,
                                },
                            ));
                        }
                        if menu.entries.len() == 2 {
                            menu.message = tr("No paired devices").into();
                        }
                    }
                    (Err(error), _) | (_, Err(error)) => menu.message = error,
                }
            }
        }
        Kind::Audio if status.audio.is_some() => {
            let (_, muted) = status.audio.unwrap();
            menu.entries
                .push((tr("Volume").into(), Operation::VolumeSlider));
            menu.entries.push((
                (if muted { tr("Unmute") } else { tr("Mute") }).into(),
                Operation::Mute,
            ));
            menu.entries
                .push((settings.into(), Operation::Settings(kind)));
            match run(3, "pw-dump", &[]).and_then(|dump| sound::outputs(&dump)) {
                Ok(outputs) => menu.entries.extend(audio_entries(outputs)),
                Err(_) => match run(3, "wpctl", &["status"]) {
                    Ok(value) => menu.entries.extend(audio_outputs(&value)),
                    Err(error) => menu.message = error,
                },
            }
        }
        _ => {
            menu.message = unavailable.into();
            menu.entries
                .push((settings.into(), Operation::Settings(kind)));
        }
    }
    menu
}

fn apply(operation: Operation) -> Result<(), String> {
    match operation {
        Operation::WifiPower(on) => run(5, "nmcli", &["radio", "wifi", on_off(on)]).map(drop),
        Operation::Scan => Ok(()),
        Operation::ConnectWifi { bssid, .. } => {
            run(27, "nmcli", &wifi_connect_command(&bssid)).map(drop)
        }
        Operation::BluetoothPower(on) => run(5, "bluetoothctl", &["power", on_off(on)]).map(drop),
        Operation::BluetoothDevice { address, connect } => run(
            18,
            "bluetoothctl",
            &[
                "--timeout",
                "15",
                if connect { "connect" } else { "disconnect" },
                &address,
            ],
        )
        .map(drop),
        Operation::SetVolume(percent) => run(
            3,
            "wpctl",
            &["set-volume", "@DEFAULT_AUDIO_SINK@", &format!("{percent}%")],
        )
        .map(drop),
        Operation::Mute => {
            run(3, "wpctl", &["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]).map(drop)
        }
        Operation::Output(target) => select_output(target),
        Operation::Settings(_) | Operation::VolumeSlider => Ok(()),
    }
}

/// Switches the card to the output's profile and route if needed, waits for its sink
/// to appear and makes that sink the default.
fn select_output(target: sound::Target) -> Result<(), String> {
    let (device, route, profile) = match target {
        sound::Target::Node(id) => {
            return run(3, "wpctl", &["set-default", &id.to_string()]).map(drop);
        }
        sound::Target::Route {
            device,
            route,
            profile,
        } => (device, route, profile),
    };
    let device_id = device.to_string();
    if let Some(profile) = profile {
        run(
            3,
            "wpctl",
            &["set-profile", &device_id, &profile.to_string()],
        )?;
    }
    let mut routed = false;
    for _ in 0..20 {
        match sound::route_state(&run(3, "pw-dump", &[])?, device, route)? {
            sound::RouteState::Ready(sink) => {
                return run(3, "wpctl", &["set-default", &sink.to_string()]).map(drop);
            }
            sound::RouteState::Inactive { card_device } if !routed => {
                routed = true;
                let param = format!("{{ index: {route}, device: {card_device}, save: true }}");
                run(3, "pw-cli", &["set-param", &device_id, "Route", &param])?;
            }
            _ => {}
        }
        thread::sleep(Duration::from_millis(150));
    }
    Err(tr("The audio output did not start").into())
}

fn wifi_connect_command(bssid: &str) -> [&str; 6] {
    ["--wait", "25", "device", "wifi", "connect", bssid]
}

fn launch(operation: &Operation) -> Option<Result<(), String>> {
    match operation {
        Operation::ConnectWifi { bssid, ask: true } => {
            let mut args = wifi_connect_command(bssid);
            args[1] = "90";
            Some(apps::wifi_password(&args).map_err(|error| error.to_string()))
        }
        Operation::Settings(kind) => Some(open_settings(*kind)),
        _ => None,
    }
}

enum App {
    Program(&'static str, &'static [&'static str]),
    /// A flatpak application, started through the launcher flatpak exports for it.
    Flatpak(&'static str),
    /// A GNOME Settings panel.
    Gnome(&'static str),
}

/// The apps each menu's settings entry tries, in order. The first is suggested when none is installed.
fn settings_apps(kind: Kind) -> &'static [App] {
    match kind {
        Kind::Wifi => &[
            App::Program("nm-connection-editor", &[]),
            App::Gnome("wifi"),
            App::Program("systemsettings", &["kcm_networkmanagement"]),
        ],
        Kind::Bluetooth => &[
            App::Program("blueman-manager", &[]),
            App::Gnome("bluetooth"),
            App::Program("systemsettings", &["kcm_bluetooth"]),
        ],
        Kind::Audio => &[
            App::Program("pavucontrol", &[]),
            App::Program("pwvucontrol", &[]),
            App::Flatpak("org.pulseaudio.pavucontrol"),
            App::Flatpak("com.saivert.pwvucontrol"),
            App::Gnome("sound"),
            App::Program("systemsettings", &["kcm_pulseaudio"]),
        ],
    }
}

fn flatpak_launcher(id: &str) -> Option<PathBuf> {
    let user = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")));
    user.map(|data| data.join("flatpak"))
        .into_iter()
        .chain([PathBuf::from("/var/lib/flatpak")])
        .map(|root| root.join("exports/bin").join(id))
        .find(|launcher| apps::executable(launcher.as_os_str()))
}

fn open_settings(kind: Kind) -> Result<(), String> {
    for app in settings_apps(kind) {
        let started = match app {
            App::Program(program, args) if apps::executable(program.as_ref()) => {
                apps::spawn(program, args)
            }
            App::Flatpak(id) => match flatpak_launcher(id) {
                Some(launcher) => apps::spawn(&launcher.to_string_lossy(), &[]),
                None => continue,
            },
            // GNOME Settings exits at once unless it believes it runs under GNOME.
            App::Gnome(panel) if apps::executable("gnome-control-center".as_ref()) => apps::spawn(
                "env",
                &["XDG_CURRENT_DESKTOP=GNOME", "gnome-control-center", panel],
            ),
            _ => continue,
        };
        return started.map_err(|error| error.to_string());
    }
    let program = match settings_apps(kind).first() {
        Some(App::Program(program, _)) => program,
        _ => "",
    };
    Err(tr!(
        "Install {program} to open these settings",
        program = program
    ))
}

fn on_off(on: bool) -> &'static str {
    if on {
        "on"
    } else {
        "off"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wifi_keeps_the_active_access_point_and_decodes_escaped_names() {
        let rows = r":00\:11\:22\:33\:44\:55:Office\:East:WPA2
*:00\:11\:22\:33\:44\:AA:Office\:East:WPA2
:00\:11\:22\:33\:44\:66:Coffee\\Shop:--
:00\:11\:22\:33\:44\:77:Guest:WPA3";
        let entries = wifi_entries(rows, &HashSet::from(["Office:East".to_owned()]));
        assert_eq!(
            entries,
            [
                (
                    format!("✓  Office:East · {}", super::tr("Connected")),
                    Operation::ConnectWifi {
                        bssid: "00:11:22:33:44:AA".into(),
                        ask: false
                    }
                ),
                (
                    "Coffee\\Shop".into(),
                    Operation::ConnectWifi {
                        bssid: "00:11:22:33:44:66".into(),
                        ask: false
                    }
                ),
                (
                    "Guest · WPA3".into(),
                    Operation::ConnectWifi {
                        bssid: "00:11:22:33:44:77".into(),
                        ask: true
                    }
                )
            ]
        );
    }

    #[test]
    fn audio_lists_outputs_only_and_tracks_mute() {
        assert_eq!(parse_volume("Volume: 0.34 [MUTED]"), Some((34, true)));
        assert_eq!(
            audio_outputs("Audio\n ├─ Sinks:\n │  *  53. Headphones [vol: 0.34]\n │     59. Speakers [vol: 1.00]\n ├─ Sources:\n │  *  54. Mic [vol: 1.00]")
                .collect::<Vec<_>>(),
            [
                ("✓  Headphones".into(), Operation::Output(sound::Target::Node(53))),
                ("Speakers".into(), Operation::Output(sound::Target::Node(59)))
            ]
        );
    }
}
