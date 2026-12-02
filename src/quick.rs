use crate::{apps, locale::text as tr, Wm};
use std::{
    collections::HashSet,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::Duration,
};
use wayland_client::{protocol::wl_callback, Connection, Dispatch, QueueHandle};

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
            Self::Audio => tr("Sound", "音量"),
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
    Output(u32),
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
            return tr("Applying…", "適用中…");
        }
        self.menus[kind.index()]
            .as_ref()
            .map_or(tr("Loading…", "読み込み中…"), |menu| {
                menu.message.as_str()
            })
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

impl Dispatch<wl_callback::WlCallback, ()> for Wm {
    fn event(
        wm: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        wm.desktop.update_quick_settings();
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
                format!("✓  {ssid} · {}", tr("Connected", "接続済み"))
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
            Operation::Output(id.trim().parse().ok()?),
        ))
    })
}

fn menu(kind: Kind, status: &Status, rescan: bool) -> Menu {
    let mut menu = Menu::default();
    let (settings, unavailable) = match kind {
        Kind::Wifi => (
            tr("Network settings…", "ネットワーク設定…"),
            tr("Wi-Fi unavailable", "Wi-Fi を利用できません"),
        ),
        Kind::Bluetooth => (
            tr("Pair a new device…", "新しい機器をペアリング…"),
            tr("Bluetooth unavailable", "Bluetooth を利用できません"),
        ),
        Kind::Audio => (
            tr("Open sound mixer…", "音量ミキサーを開く…"),
            tr("Audio unavailable", "音量を調整できません"),
        ),
    };
    match kind {
        Kind::Wifi if status.wifi.is_some() => {
            let on = status.wifi == Some(true);
            menu.entries.push((
                if on {
                    tr("Turn Wi-Fi off", "Wi-Fi をオフにする")
                } else {
                    tr("Turn Wi-Fi on", "Wi-Fi をオンにする")
                }
                .into(),
                Operation::WifiPower(!on),
            ));
            menu.entries
                .push((settings.into(), Operation::Settings(kind)));
            if on {
                menu.entries.push((
                    tr("Scan for networks", "ネットワークを検索").into(),
                    Operation::Scan,
                ));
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
                            menu.message = tr(
                                "No Wi-Fi networks found",
                                "Wi-Fi ネットワークが見つかりません",
                            )
                            .into();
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
                    tr("Turn Bluetooth off", "Bluetooth をオフにする")
                } else {
                    tr("Turn Bluetooth on", "Bluetooth をオンにする")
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
                                tr("Disconnect", "切断")
                            } else {
                                tr("Connect", "接続")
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
                            menu.message =
                                tr("No paired devices", "ペアリング済みの機器がありません").into();
                        }
                    }
                    (Err(error), _) | (_, Err(error)) => menu.message = error,
                }
            }
        }
        Kind::Audio if status.audio.is_some() => {
            let (_, muted) = status.audio.unwrap();
            menu.entries
                .push((tr("Volume", "音量").into(), Operation::VolumeSlider));
            menu.entries.push((
                (if muted {
                    tr("Unmute", "ミュート解除")
                } else {
                    tr("Mute", "ミュート")
                })
                .into(),
                Operation::Mute,
            ));
            menu.entries
                .push((settings.into(), Operation::Settings(kind)));
            match run(3, "wpctl", &["status"]) {
                Ok(value) => menu.entries.extend(audio_outputs(&value)),
                Err(error) => menu.message = error,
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
        Operation::Output(id) => run(3, "wpctl", &["set-default", &id.to_string()]).map(drop),
        Operation::Settings(_) | Operation::VolumeSlider => Ok(()),
    }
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
        Operation::Settings(kind) => {
            let program = match kind {
                Kind::Wifi => "nm-connection-editor",
                Kind::Bluetooth => "blueman-manager",
                Kind::Audio => "pavucontrol",
            };
            Some(apps::spawn(program, &[]).map_err(|error| format!("{program}: {error}")))
        }
        _ => None,
    }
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
                    format!("✓  Office:East · {}", super::tr("Connected", "接続済み")),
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
            [("✓  Headphones".into(), Operation::Output(53)), ("Speakers".into(), Operation::Output(59))]
        );
    }
}
