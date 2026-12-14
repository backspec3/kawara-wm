//! Waydroid runs on the Linux host. Only its UI connects to KawaraWM's Wayland display.

use crate::{
    ensure_config_file,
    events::{Event, Events},
    locale::{self, tr},
    settings, AndroidOpening, WindowRequest, Wm,
};
use serde::{Deserialize, Serialize};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};
use wayland_client::backend::ObjectId;

const WAYDROID: &str = "/usr/bin/waydroid";
const SERVICE: &str = "waydroid-container.service";
const HOST_BRIDGES: [&str; 2] = [
    "/usr/bin/distrobox-host-exec",
    "/usr/local/bin/distrobox-host-exec",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Setup {
    Missing,
    Uninitialized,
    Ready,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Image {
    #[default]
    Vanilla,
    GooglePlay,
}

impl Image {
    fn system_type(self) -> &'static str {
        match self {
            Self::Vanilla => "VANILLA",
            Self::GooglePlay => "GAPPS",
        }
    }

    fn from_config(config: &str) -> Option<Self> {
        let ota = config_value(config, "system_ota")
            .strip_prefix("https://ota.waydro.id/system/lineage/")?;
        match ota.rsplit('/').next()? {
            "VANILLA.json" => Some(Self::Vanilla),
            "GAPPS.json" => Some(Self::GooglePlay),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Status {
    pub setup: Setup,
    automatic: bool,
    bazzite: bool,
    pub here: bool,
    pub elsewhere: bool,
    image: Option<Image>,
    can_change_image: bool,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Request {
    Refresh,
    Add {
        #[serde(default)]
        image: Image,
    },
    ChangeImage,
    Open,
    OpenWindowed,
    Disable,
    Stop,
    InstallApk {
        path: PathBuf,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Refresh,
    Add(Image),
    ChangeImage,
    Open,
    Stop,
    InstallApk,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MenuMode {
    Available,
    Opening,
    Active,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum View {
    Dedicated,
    Windowed,
}

#[derive(Clone, Copy, Default)]
struct WindowedPlacement {
    slot: Option<usize>,
    floating: bool,
    maximized: bool,
}

pub(super) struct DedicatedView {
    window: ObjectId,
    origin: usize,
    windowed: Option<WindowedPlacement>,
}

impl Operation {
    pub fn label(self) -> &'static str {
        match self {
            Self::Refresh => tr("Checking Waydroid…"),
            Self::Add(_) => tr("Preparing Android mode…"),
            Self::ChangeImage => tr("Waydroid image setup is open…"),
            Self::Open => tr("Opening Android…"),
            Self::Stop => tr("Stopping Android…"),
            Self::InstallApk => tr("Sending APK to Waydroid…"),
        }
    }
}

pub enum Message {
    Progress(&'static str),
    Finished(Operation, Option<Instant>, Result<Status, String>),
    LaunchFailed(Instant, String),
}

pub fn is_home(app_id: Option<&str>) -> bool {
    app_id.is_some_and(|id| id.eq_ignore_ascii_case("Waydroid"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Installer {
    Pacman,
    Dnf,
    Apt,
}

impl Installer {
    fn for_release(release: &str) -> Option<Self> {
        let id = config_value(release, "ID");
        let like = config_value(release, "ID_LIKE");
        if id == "fedora" {
            Some(Self::Dnf)
        } else if matches!(id, "arch" | "cachyos") || like.split_whitespace().any(|id| id == "arch")
        {
            Some(Self::Pacman)
        } else if matches!(id, "debian" | "ubuntu")
            || like
                .split_whitespace()
                .any(|id| matches!(id, "debian" | "ubuntu"))
        {
            Some(Self::Apt)
        } else {
            None
        }
    }

    fn command(self) -> &'static [&'static str] {
        match self {
            // Use pacman's existing package databases. Refreshing those requires a full system upgrade.
            Self::Pacman => &[
                "/usr/bin/pacman",
                "--sync",
                "--needed",
                "--noconfirm",
                "waydroid",
            ],
            Self::Dnf => &["/usr/bin/dnf", "--assumeyes", "install", "waydroid"],
            Self::Apt => &["/usr/bin/apt-get", "--assume-yes", "install", "waydroid"],
        }
    }

    fn available(self, host: &Host) -> bool {
        match self {
            Self::Pacman => host
                .command("/usr/bin/pacman", true)
                .args(["--sync", "--info", "waydroid"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success()),
            Self::Dnf => true,
            Self::Apt => host
                .command("/usr/bin/apt-cache", true)
                .args(["policy", "waydroid"])
                .output()
                .is_ok_and(|output| {
                    output.status.success()
                        && status_field(&String::from_utf8_lossy(&output.stdout), "Candidate")
                            .is_some_and(|candidate| !candidate.is_empty() && candidate != "(none)")
                }),
        }
    }
}

struct Host {
    bridge: Option<&'static str>,
    installer: Option<Installer>,
    bazzite: bool,
    uid: u32,
    socket: Option<PathBuf>,
}

impl Host {
    fn detect() -> Result<Self, String> {
        let container = env::var_os("container").is_some()
            || ["/run/.containerenv", "/.dockerenv", "/run/host/os-release"]
                .iter()
                .any(|path| Path::new(path).exists());
        let bridge = container
            .then(|| {
                HOST_BRIDGES
                    .into_iter()
                    .find(|path| Path::new(path).is_file())
            })
            .flatten();
        if container && bridge.is_none() {
            return Err(tr("Waydroid must be set up on the Linux host.").into());
        }
        let release = fs::read_to_string(if bridge.is_some() {
            "/run/host/etc/os-release"
        } else {
            "/etc/os-release"
        })
        .or_else(|_| fs::read_to_string("/run/host/os-release"))
        .unwrap_or_default();
        let id = config_value(&release, "ID");
        let variant = config_value(&release, "VARIANT_ID");
        let bazzite = id == "bazzite" || variant.contains("bazzite");
        let installer = if container || bazzite || Path::new("/run/ostree-booted").exists() {
            None
        } else {
            Installer::for_release(&release)
                .filter(|installer| Path::new(installer.command()[0]).is_file())
        };
        let socket = env::var_os("WAYLAND_DISPLAY")
            .filter(|name| !name.is_empty())
            .and_then(|name| {
                let name = PathBuf::from(name);
                if name.is_absolute() {
                    Some(name)
                } else {
                    env::var_os("XDG_RUNTIME_DIR").map(|dir| PathBuf::from(dir).join(name))
                }
            });
        Ok(Self {
            bridge,
            installer,
            bazzite,
            uid: unsafe { libc::getuid() },
            socket,
        })
    }

    fn command(&self, program: &str, bounded: bool) -> Command {
        let mut command = if let Some(bridge) = self.bridge {
            let mut command = Command::new(bridge);
            command.arg("/usr/bin/env").arg("LC_ALL=C");
            if let Some(socket) = &self.socket {
                let mut display = std::ffi::OsString::from("WAYLAND_DISPLAY=");
                display.push(socket);
                command.arg(display);
            }
            if bounded {
                command.args(["/usr/bin/timeout", "15s"]);
            }
            command.arg(program);
            command
        } else if bounded {
            let mut command = Command::new("/usr/bin/timeout");
            command.args(["15s", program]);
            command
        } else {
            Command::new(program)
        };
        command.env("LC_ALL", "C").stdin(Stdio::null());
        command
    }

    fn status(&self) -> Result<Status, String> {
        let mut status = Status {
            setup: Setup::Missing,
            automatic: false,
            bazzite: self.bazzite,
            here: false,
            elsewhere: false,
            image: None,
            can_change_image: false,
        };
        let installed = if self.bridge.is_some() {
            let output = self
                .command("/usr/bin/test", true)
                .args(["-x", WAYDROID])
                .output()
                .map_err(|error| error.to_string())?;
            match output.status.code() {
                Some(0) => true,
                Some(1) if output.stderr.is_empty() => false,
                _ => return Err(command_error("distrobox-host-exec", &output)),
            }
        } else {
            Path::new(WAYDROID).is_file()
        };
        if installed {
            let output = checked(
                self.command(WAYDROID, true).arg("status"),
                "waydroid status",
            )?;
            let text = String::from_utf8_lossy(&output.stdout);
            match status_field(&text, "Session") {
                Some("STOPPED") => status.setup = Setup::Ready,
                Some("RUNNING") => {
                    status.setup = Setup::Ready;
                    status.here = self.owns_session(&text);
                    status.elsewhere = !status.here;
                }
                _ if text
                    .to_ascii_lowercase()
                    .contains("waydroid is not initialized") =>
                {
                    status.setup = Setup::Uninitialized
                }
                _ => return Err(tr("Waydroid returned an unknown setup status.").into()),
            }
        }
        status.automatic = self
            .installer
            .is_some_and(|installer| installed || installer.available(self));
        if status.setup == Setup::Ready {
            let config = if self.bridge.is_some() {
                checked(
                    self.command("/usr/bin/cat", true)
                        .arg("/var/lib/waydroid/waydroid.cfg"),
                    "waydroid.cfg",
                )
                .ok()
                .and_then(|output| String::from_utf8(output.stdout).ok())
            } else {
                fs::read_to_string("/var/lib/waydroid/waydroid.cfg").ok()
            };
            let channel_image = config.as_deref().and_then(Image::from_config);
            // Waydroid records the new channel before it downloads the replacement image.
            status.image = channel_image.filter(|_| {
                config.as_deref().is_some_and(|config| {
                    config_value(config, "system_datetime")
                        .parse::<u64>()
                        .is_ok_and(|date| date > 0)
                })
            });
            status.can_change_image = channel_image.is_some()
                && status.image != Some(Image::GooglePlay)
                && self.bridge.is_none()
                && !self.bazzite
                && fs::read_to_string("/usr/share/applications/Waydroid.desktop").is_ok_and(
                    |entry| {
                        entry
                            .lines()
                            .any(|line| line.trim() == "Exec=waydroid init --client")
                    },
                );
        }
        Ok(status)
    }

    fn owns_session(&self, status: &str) -> bool {
        let uid = status_field(status, "Session user")
            .and_then(|user| user.strip_suffix(')')?.rsplit_once('(')?.1.parse().ok());
        uid == Some(self.uid)
            && self.socket.as_ref().is_some_and(|socket| {
                status_field(status, "Wayland display").is_some_and(|display| {
                    let display = Path::new(display);
                    if display.is_absolute() {
                        display == socket
                    } else {
                        socket.ends_with(display)
                    }
                })
            })
    }

    fn start_service(&self) -> Result<(), String> {
        let running = self
            .command("/usr/bin/systemctl", true)
            .args(["is-active", "--quiet", SERVICE])
            .status()
            .map_err(|error| error.to_string())?;
        if running.success() {
            return Ok(());
        }
        if self.bridge.is_some() || self.bazzite {
            return Err(tr(
                "Start the Waydroid container service on the Linux host, then try again.",
            )
            .into());
        }
        elevate(&["/usr/bin/systemctl", "start", SERVICE])
    }

    fn prepare(&self, status: Status, image: Image, events: &Events) -> Result<Status, String> {
        if status.setup == Setup::Ready {
            return Ok(status);
        }
        let Some(installer) = self.installer.filter(|_| status.automatic) else {
            return Err(tr(
                "Set up Waydroid using your distribution's instructions, then check again.",
            )
            .into());
        };
        if status.setup == Setup::Missing {
            events.send(Event::Android(Message::Progress(tr(
                "Installing Waydroid…",
            ))));
            elevate(installer.command())?;
        }
        if self.status()?.setup == Setup::Uninitialized {
            events.send(Event::Android(Message::Progress(tr(
                "Preparing the Android image…",
            ))));
            elevate(&[WAYDROID, "init", "-s", image.system_type()])?;
        }
        let status = self.status()?;
        if status.setup != Setup::Ready {
            return Err(
                tr("Waydroid setup did not complete. Check its status and try again.").into(),
            );
        }
        self.start_service()?;
        Ok(status)
    }

    fn change_image(&self, status: Status) -> Result<Status, String> {
        if !status.can_change_image || status.here || status.elsewhere {
            return Err(tr("Stop Android before changing its image in Waydroid.").into());
        }
        self.start_service()?;
        checked(
            self.command(WAYDROID, false)
                .args(["init", "--client"])
                .env("GDK_BACKEND", "wayland"),
            "waydroid init --client",
        )?;
        self.status()
    }
}

fn status_field<'a>(source: &'a str, key: &str) -> Option<&'a str> {
    source.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        (name.trim() == key).then(|| value.trim())
    })
}

fn config_value<'a>(source: &'a str, key: &str) -> &'a str {
    source
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once('=')?;
            (name.trim() == key).then(|| value.trim().trim_matches(['"', '\'']))
        })
        .unwrap_or_default()
}

fn command_error(name: &str, output: &Output) -> String {
    let error = if output.stderr.is_empty() {
        &output.stdout
    } else {
        &output.stderr
    };
    let error = String::from_utf8_lossy(error);
    let detail: String = error
        .trim()
        .lines()
        .last()
        .unwrap_or_default()
        .chars()
        .take(300)
        .collect();
    if detail.is_empty() {
        format!("{name} ({})", output.status)
    } else {
        format!("{name}: {detail}")
    }
}

fn checked(command: &mut Command, name: &str) -> Result<Output, String> {
    let output = command
        .output()
        .map_err(|error| format!("{name}: {error}"))?;
    output
        .status
        .success()
        .then_some(())
        .ok_or_else(|| command_error(name, &output))?;
    Ok(output)
}

fn elevate(args: &[&str]) -> Result<(), String> {
    let output = Command::new("/usr/bin/pkexec")
        .arg("--disable-internal-agent")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("pkexec: {error}"))?;
    match output.status.code() {
        Some(0) => Ok(()),
        Some(126) => Err(tr("Administrator authentication was canceled.").into()),
        _ => Err(command_error("pkexec", &output)),
    }
}

pub fn run(operation: Operation, attempt: Option<Instant>, apk: Option<PathBuf>, events: Events) {
    thread::spawn(move || {
        let result = (|| {
            let host = Host::detect()?;
            let status = host.status()?;
            match operation {
                Operation::Refresh => Ok(status),
                Operation::Add(image) => host.prepare(status, image, &events),
                Operation::ChangeImage => host.change_image(status),
                Operation::Open | Operation::Stop | Operation::InstallApk => {
                    if status.elsewhere {
                        return Err(tr("Waydroid is running on another desktop. Switch to that desktop or stop it there first.").into());
                    }
                    match operation {
                        Operation::Open => {
                            if status.setup != Setup::Ready || host.socket.is_none() {
                                return Err(
                                    tr("Set up Waydroid before opening Android mode.").into()
                                );
                            }
                            host.start_service()?;
                            let mut child = host
                                .command(WAYDROID, false)
                                .args(["--details-to-stdout", "show-full-ui"])
                                .stdout(Stdio::inherit())
                                .stderr(Stdio::inherit())
                                .spawn()
                                .map_err(|error| format!("waydroid show-full-ui: {error}"))?;
                            let events = events.clone();
                            // Waydroid can keep this process alive for the entire user session.
                            thread::spawn(move || {
                                if !child.wait().is_ok_and(|status| status.success()) {
                                    if let Some(attempt) = attempt {
                                        events.send(Event::Android(Message::LaunchFailed(attempt, tr("Waydroid failed to open. Check the Waydroid log for details.").into())));
                                    }
                                }
                            });
                            Ok(status)
                        }
                        Operation::Stop if !status.here => Ok(status),
                        Operation::Stop => {
                            checked(
                                host.command(WAYDROID, true).args([
                                    "--details-to-stdout",
                                    "session",
                                    "stop",
                                ]),
                                "waydroid session stop",
                            )?;
                            host.status()
                        }
                        Operation::InstallApk => {
                            if !status.here {
                                return Err(
                                    tr("Open Android mode before installing an APK.").into()
                                );
                            }
                            let path = apk
                                .filter(|path| {
                                    path.is_absolute()
                                        && path.is_file()
                                        && path
                                            .extension()
                                            .is_some_and(|ext| ext.eq_ignore_ascii_case("apk"))
                                })
                                .ok_or_else(|| {
                                    io::Error::new(
                                        io::ErrorKind::InvalidInput,
                                        tr("Choose a local APK file."),
                                    )
                                    .to_string()
                                })?;
                            checked(
                                host.command(WAYDROID, true)
                                    .args(["--details-to-stdout", "app", "install"])
                                    .arg(path),
                                "waydroid app install",
                            )?;
                            Ok(status)
                        }
                        _ => unreachable!(),
                    }
                }
            }
        })();
        events.send(Event::Android(Message::Finished(
            operation, attempt, result,
        )));
    });
}

impl Wm {
    pub(super) fn persisted_project(&self) -> usize {
        self.android_active
            .as_ref()
            .map_or(self.active_project, |active| active.origin)
    }

    pub(super) fn update_android_ui(&mut self) {
        use MenuMode::{Active, Available, Opening};
        let mode = if !self.config.android_mode.enabled {
            None
        } else if self.android_active.is_some() {
            Some(Active)
        } else if self.android_opening.is_some() {
            Some(Opening)
        } else {
            Some(Available)
        };
        if self.desktop.android_mode != mode {
            self.desktop.android_mode = mode;
            self.desktop.refresh_popup();
        }
        if let Some(sender) = &self.settings_window {
            let _ = sender.send(serde_json::json!({"android": {
                "enabled": self.config.android_mode.enabled,
                "active": self.android_active.is_some(),
                "windowed_supported": true,
                "project": self.config.android_mode.project,
                "status": self.android_status,
                "progress": self.android_progress.or_else(|| self.android_opening.as_ref().map(|_| Operation::Open.label())),
                "error": self.android_error,
            }}));
        }
    }

    fn start_android_work(
        &mut self,
        operation: Operation,
        attempt: Option<Instant>,
        apk: Option<PathBuf>,
    ) {
        self.android_busy = Some(operation);
        self.android_progress = Some(operation.label());
        self.android_error = None;
        self.update_android_ui();
        run(operation, attempt, apk, self.events.clone());
    }

    pub(super) fn toggle_android(&mut self, seat: &ObjectId) {
        self.desktop.close_menu();
        if self.android_active.is_some() {
            self.leave_android();
        } else {
            self.open_android(seat, View::Dedicated, self.config.android_mode.project - 1);
        }
    }

    pub(super) fn open_android_windowed(&mut self, seat: &ObjectId) {
        self.desktop.close_menu();
        if self.android_active.is_none() && !self.game_mode {
            if let Some(id) = self
                .android_windowed
                .clone()
                .filter(|id| self.is_visible(id))
            {
                self.raise(&id);
                self.focus(seat, Some(id));
                return;
            }
        }
        self.open_android(seat, View::Windowed, self.persisted_project());
    }

    fn open_android(&mut self, seat: &ObjectId, view: View, project: usize) {
        if self.game_mode {
            self.desktop
                .notice(locale::tr("End game mode before opening Android mode.").into());
            return;
        }
        let available = self.android_window().is_some();
        if self.android_opening.is_some()
            || self
                .android_busy
                .is_some_and(|operation| !available || operation != Operation::Refresh)
        {
            return;
        }
        let attempt = Instant::now();
        self.android_opening = Some(AndroidOpening {
            attempt,
            origin: Some(self.active_project),
            project,
            view,
            seat: seat.clone(),
            deadline: available.then(|| attempt + Duration::from_secs(90)),
        });
        if available {
            self.android_error = None;
            self.update_android_ui();
        } else {
            self.start_android_work(Operation::Open, Some(attempt), None);
        }
    }

    fn place_android(
        &mut self,
        id: &ObjectId,
        project: usize,
        windowed: Option<WindowedPlacement>,
    ) {
        self.android_parked = None;
        self.send_window_to_project(id, project);
        let window = self.windows.get_mut(id).unwrap();
        window.slot = windowed.and_then(|saved| saved.slot);
        window.floating = windowed.is_none_or(|saved| saved.floating);
        self.android_windowed = windowed.map(|_| id.clone());
        self.window_requests
            .push((id.clone(), WindowRequest::Unfullscreen));
        self.window_requests.push((
            id.clone(),
            WindowRequest::Maximize(windowed.is_none_or(|saved| saved.maximized)),
        ));
    }

    fn windowed_placement(&self, id: &ObjectId, project: usize) -> Option<WindowedPlacement> {
        let window = self.windows.get(id)?;
        (self.android_windowed.as_ref() == Some(id) && window.project == project).then_some(
            WindowedPlacement {
                slot: window.slot,
                floating: window.floating,
                maximized: window.maximized,
            },
        )
    }

    pub(super) fn leave_android(&mut self) {
        self.android_opening = None;
        if let Some(active) = self.android_active.take() {
            let id = active.window;
            if let Some(window) = self.windows.get(&id) {
                if let Some(placement) = active.windowed {
                    self.place_android(&id, active.origin, Some(placement));
                } else if window.project == active.origin {
                    self.android_parked = Some(id);
                }
            }
            self.switch_project(active.origin);
            self.restore_focus();
        }
        self.update_android_ui();
    }

    pub(super) fn is_android_parked(&self, id: &ObjectId) -> bool {
        self.android_parked
            .as_ref()
            .is_some_and(|parked| self.family_root(id.clone()) == *parked)
    }

    fn android_window(&self) -> Option<ObjectId> {
        self.android_active
            .iter()
            .map(|active| &active.window)
            .chain(self.android_windowed.iter())
            .chain(self.stack.iter().rev())
            .find(|id| {
                self.windows.get(*id).is_some_and(|window| {
                    window.mapped
                        && window.output.is_some()
                        && is_home(window.app_id.as_deref())
                        && self.family_root((*id).clone()) == **id
                })
            })
            .cloned()
    }

    pub(super) fn sync_android(&mut self) {
        if self.android_active.as_ref().is_some_and(|active| {
            self.windows.get(&active.window).is_none_or(|window| {
                window.project != self.active_project || window.output.is_none()
            })
        }) {
            self.leave_android();
        }
        let Some(deadline) = self
            .android_opening
            .as_ref()
            .and_then(|opening| opening.deadline)
        else {
            return;
        };
        let Some(id) = self.android_window() else {
            if Instant::now() >= deadline {
                self.android_opening = None;
                self.android_failed(locale::tr("Android did not appear on this desktop. Check the Waydroid log for details.").into());
            }
            return;
        };
        let opening = self.android_opening.take().unwrap();
        let restore = match opening.view {
            View::Dedicated => opening
                .origin
                .and_then(|origin| self.windowed_placement(&id, origin)),
            View::Windowed => self
                .android_active
                .take()
                .filter(|active| active.window == id)
                .and_then(|active| active.windowed),
        };
        let windowed = (opening.view == View::Windowed).then(|| restore.unwrap_or_default());
        self.place_android(&id, opening.project, windowed);
        if let Some(origin) = opening.origin {
            self.switch_project(opening.project);
            if opening.view == View::Dedicated {
                self.android_active = Some(DedicatedView {
                    window: id.clone(),
                    origin,
                    windowed: restore,
                });
            }
            self.raise(&id);
            if self.seats.contains_key(&opening.seat) {
                self.focus(&opening.seat, Some(id));
            }
        } else {
            self.desktop
                .notice(locale::tr("Android is ready on its project.").into());
        }
        self.update_android_ui();
        if self.android_busy.is_none() {
            self.start_android_work(Operation::Refresh, None, None);
        }
    }

    fn save_android_enabled(&mut self, enabled: bool) -> Result<(), String> {
        let path = ensure_config_file().map_err(|error| error.to_string())?;
        let source = fs::read_to_string(&path).map_err(|error| error.to_string())?;
        let (text, config) = settings::edit_android_enabled(&source, enabled)?;
        settings::write(&path, &text).map_err(|error| error.to_string())?;
        self.apply_config(config, None);
        Ok(())
    }

    fn android_failed(&mut self, error: String) {
        self.desktop.error(io::Error::other(error.clone()));
        self.android_error = Some(error);
        self.update_android_ui();
    }

    pub(super) fn android_request(&mut self, request: Request) {
        use {Operation, Request};
        if matches!(request, Request::Open | Request::OpenWindowed)
            && self.config.android_mode.enabled
        {
            if let Some(seat) = self.seats.keys().next().cloned() {
                if matches!(request, Request::OpenWindowed) {
                    self.open_android_windowed(&seat);
                } else {
                    self.toggle_android(&seat);
                }
            }
            return;
        }
        if self.android_busy.is_some() || self.android_opening.is_some() {
            self.update_android_ui();
            return;
        }
        match request {
            Request::Refresh => self.start_android_work(Operation::Refresh, None, None),
            Request::Add { image } => self.start_android_work(Operation::Add(image), None, None),
            Request::ChangeImage => self.start_android_work(Operation::ChangeImage, None, None),
            Request::Disable => {
                self.android_error = None;
                if let Err(error) = self.save_android_enabled(false) {
                    self.android_failed(error);
                }
                self.update_android_ui();
            }
            Request::Stop => self.start_android_work(Operation::Stop, None, None),
            Request::InstallApk { path } => {
                self.start_android_work(Operation::InstallApk, None, Some(path))
            }
            Request::Open | Request::OpenWindowed => {}
        }
    }

    pub(super) fn handle_android_messages(&mut self) {
        use {Message, Operation};
        for message in std::mem::take(&mut self.android_messages) {
            match message {
                Message::Progress(progress) => self.android_progress = Some(progress),
                Message::LaunchFailed(attempt, error) => {
                    if self
                        .android_opening
                        .as_ref()
                        .is_some_and(|opening| opening.attempt == attempt)
                    {
                        self.android_opening = None;
                        self.android_failed(error);
                    }
                }
                Message::Finished(operation, attempt, result) => {
                    self.android_busy = None;
                    self.android_progress = None;
                    match result {
                        Ok(status) => {
                            self.android_status = Some(status);
                            match operation {
                                Operation::Add(_) => match self.save_android_enabled(true) {
                                    Ok(()) => self.desktop.notice(locale::tr("Android mode is ready.").into()),
                                    Err(error) => self.android_failed(error),
                                },
                                Operation::Open => {
                                    if let Some(opening) = self.android_opening.as_mut().filter(|opening| Some(opening.attempt) == attempt) {
                                        opening.deadline = Some(Instant::now() + Duration::from_secs(90));
                                    }
                                }
                                Operation::Stop => self.leave_android(),
                                Operation::InstallApk => self.desktop.notice(locale::tr("Waydroid processed the APK request. Check the Android launcher for the app.").into()),
                                Operation::Refresh | Operation::ChangeImage => {}
                            }
                        }
                        Err(error) => {
                            if operation == Operation::Open {
                                self.android_opening = None;
                            }
                            self.android_failed(error);
                        }
                    }
                }
            }
            self.update_android_ui();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waydroid_session_belongs_to_the_current_user_and_socket() {
        let host = Host {
            bridge: None,
            installer: None,
            bazzite: false,
            uid: 1000,
            socket: Some("/run/user/1000/wayland-2".into()),
        };
        let status = "Session:\tRUNNING\nSession user:\tuser(1000)\nWayland display:\twayland-2\n";
        assert!(host.owns_session(status));
        assert!(host.owns_session(&status.replace("wayland-2", "/run/user/1000/wayland-2")));
        assert!(!host.owns_session(&status.replace("wayland-2", "wayland-1")));
        assert!(!host.owns_session(&status.replace("user(1000)", "someone(1001)")));
        assert!(!host.owns_session("Session:\tRUNNING"));
    }

    #[test]
    fn detects_google_play_on_a_standard_waydroid_channel() {
        let vanilla = "[waydroid]\nsystem_ota = https://ota.waydro.id/system/lineage/waydroid_x86_64/VANILLA.json\n";
        assert_eq!(Image::from_config(vanilla), Some(Image::Vanilla));
        assert_eq!(
            Image::from_config(&vanilla.replace("VANILLA", "GAPPS")),
            Some(Image::GooglePlay)
        );
        assert_eq!(
            Image::from_config(&vanilla.replace("ota.waydro.id", "example.com")),
            None
        );
        assert_eq!(Image::GooglePlay.system_type(), "GAPPS");
    }

    #[test]
    fn supported_distributions_select_the_native_waydroid_package_manager() {
        for (release, expected) in [
            ("ID=arch\n", Installer::Pacman),
            ("ID=cachyos\nID_LIKE=arch\n", Installer::Pacman),
            ("ID=endeavouros\nID_LIKE=\"arch\"\n", Installer::Pacman),
            ("ID=fedora\n", Installer::Dnf),
            ("ID=ubuntu\nID_LIKE=debian\n", Installer::Apt),
            ("ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n", Installer::Apt),
        ] {
            let installer = Installer::for_release(release).unwrap();
            assert!(installer == expected);
            assert_eq!(installer.command().last(), Some(&"waydroid"));
        }
        assert!(Installer::for_release("ID=opensuse\n").is_none());
    }
}
