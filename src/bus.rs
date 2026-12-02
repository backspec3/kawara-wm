//! D-Bus services: notifications, the tray watcher, screensaver inhibition, MPRIS, and
//! logind (power actions, sleep, brightness).

use crate::{
    events::{Event, Events},
    log,
    notify::{strip_markup, Notification, Urgency},
    tray, MediaKey, PowerAction,
};
use std::{
    collections::HashMap,
    os::fd::OwnedFd,
    sync::{
        atomic::{AtomicU32, Ordering},
        mpsc::{self, Sender},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};
use zbus::{
    blocking::{connection::Builder, Connection, MessageIterator},
    fdo::RequestNameFlags,
    interface,
    message::Header,
    object_server::SignalEmitter,
    zvariant::{OwnedFd as DbusFd, OwnedObjectPath, OwnedValue},
    MatchRule,
};

const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";
const NOTIFICATIONS: &str = "org.freedesktop.Notifications";

struct NotificationServer {
    events: Events,
    next_id: Arc<AtomicU32>,
}

#[interface(name = "org.freedesktop.Notifications")]
impl NotificationServer {
    fn get_capabilities(&self) -> Vec<&'static str> {
        vec!["body", "actions", "persistence"]
    }

    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: String,
        replaces_id: u32,
        _app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: HashMap<String, OwnedValue>,
        expire_timeout: i32,
    ) -> u32 {
        let id = if replaces_id != 0 {
            replaces_id
        } else {
            self.next_id.fetch_add(1, Ordering::Relaxed)
        };
        let urgency = match hints
            .get("urgency")
            .and_then(|value| u8::try_from(value.clone()).ok())
        {
            Some(0) => Urgency::Low,
            Some(2) => Urgency::Critical,
            _ => Urgency::Normal,
        };
        let string = |name: &str| {
            hints
                .get(name)
                .and_then(|value| String::try_from(value.clone()).ok())
        };
        let value = hints
            .get("value")
            .and_then(|value| i32::try_from(value.clone()).ok())
            .map(|value| value.clamp(0, 100) as u8);
        let transient = hints
            .get("transient")
            .and_then(|value| bool::try_from(value.clone()).ok())
            .unwrap_or(false);
        let actions = actions
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| (pair[0].clone(), pair[1].clone()))
            .collect();
        self.events.send(Event::Notify(Notification {
            id,
            app_name,
            summary: strip_markup(&summary),
            body: strip_markup(&body),
            actions,
            urgency,
            value,
            desktop_entry: string("desktop-entry"),
            transient,
            timeout: match expire_timeout {
                ..0 => None,
                0 => Some(Duration::ZERO),
                ms => Some(Duration::from_millis(ms as u64)),
            },
            internal: false,
        }));
        id
    }

    fn close_notification(&self, id: u32) {
        self.events.send(Event::CloseNotification(id));
    }

    fn get_server_information(&self) -> (&'static str, &'static str, &'static str, &'static str) {
        ("KawaraWM", "KawaraWM", env!("CARGO_PKG_VERSION"), "1.2")
    }
}

struct Watcher {
    items: Arc<Mutex<Vec<String>>>,
    host: Sender<tray::Command>,
}

#[interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    async fn register_status_notifier_item(
        &self,
        service: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) {
        let sender = header
            .sender()
            .map(|sender| sender.to_string())
            .unwrap_or_default();
        let key = if service.starts_with('/') {
            format!("{sender}{service}")
        } else {
            service.clone()
        };
        {
            let mut items = self.items.lock().unwrap();
            if !items.contains(&key) {
                items.push(key.clone());
            }
        }
        let _ = self.host.send(tray::Command::Register { service, sender });
        let _ = Self::status_notifier_item_registered(&emitter, &key).await;
    }

    async fn register_status_notifier_host(
        &self,
        _service: String,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) {
        let _ = Self::status_notifier_host_registered(&emitter).await;
    }

    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        self.items.lock().unwrap().clone()
    }

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn protocol_version(&self) -> i32 {
        0
    }

    #[zbus(signal)]
    async fn status_notifier_item_registered(
        emitter: &SignalEmitter<'_>,
        service: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_item_unregistered(
        emitter: &SignalEmitter<'_>,
        service: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_host_registered(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

#[derive(Clone)]
struct ScreenSaver {
    cookies: Arc<Mutex<HashMap<u32, String>>>,
    next: Arc<AtomicU32>,
    events: Events,
}

impl ScreenSaver {
    fn publish(&self) {
        let inhibited = !self.cookies.lock().unwrap().is_empty();
        self.events.send(Event::Inhibited(inhibited));
    }
}

#[interface(name = "org.freedesktop.ScreenSaver")]
impl ScreenSaver {
    fn inhibit(
        &self,
        application_name: String,
        reason: String,
        #[zbus(header)] header: Header<'_>,
    ) -> u32 {
        let cookie = self.next.fetch_add(1, Ordering::Relaxed);
        let sender = header
            .sender()
            .map(|sender| sender.to_string())
            .unwrap_or_default();
        log!("idle inhibited by {application_name}: {reason}");
        self.cookies.lock().unwrap().insert(cookie, sender);
        self.publish();
        cookie
    }

    fn un_inhibit(&self, cookie: u32) {
        self.cookies.lock().unwrap().remove(&cookie);
        self.publish();
    }

    #[zbus(name = "SimulateUserActivity")]
    fn simulate_user_activity(&self) {}
}

/// The session bus side. Cloning shares the connection.
#[derive(Clone)]
pub struct Session {
    connection: Connection,
    tray: Sender<tray::Command>,
}

fn claim(connection: &Connection, name: &'static str) -> bool {
    match connection.request_name_with_flags(name, RequestNameFlags::DoNotQueue.into()) {
        Ok(zbus::fdo::RequestNameReply::PrimaryOwner)
        | Ok(zbus::fdo::RequestNameReply::AlreadyOwner) => true,
        Ok(reply) => {
            log!("D-Bus name {name} is owned by another program ({reply:?})");
            false
        }
        Err(error) => {
            log!("D-Bus name {name}: {error}");
            false
        }
    }
}

impl Session {
    pub fn start(events: &Events) -> Result<Self, String> {
        let (tray_tx, tray_rx) = mpsc::channel();
        let items = Arc::new(Mutex::new(Vec::new()));
        let screensaver = ScreenSaver {
            cookies: Arc::default(),
            next: Arc::new(AtomicU32::new(1)),
            events: events.clone(),
        };
        let connection = Builder::session()
            .and_then(|builder| {
                builder.serve_at(
                    NOTIFICATIONS_PATH,
                    NotificationServer {
                        events: events.clone(),
                        next_id: Arc::new(AtomicU32::new(1)),
                    },
                )
            })
            .and_then(|builder| {
                builder.serve_at(
                    "/StatusNotifierWatcher",
                    Watcher {
                        items: items.clone(),
                        host: tray_tx.clone(),
                    },
                )
            })
            .and_then(|builder| {
                builder.serve_at("/org/freedesktop/ScreenSaver", screensaver.clone())
            })
            .and_then(|builder| builder.serve_at("/ScreenSaver", screensaver.clone()))
            .and_then(Builder::build)
            .map_err(|error| format!("session bus: {error}"))?;
        claim(&connection, NOTIFICATIONS);
        claim(&connection, "org.freedesktop.ScreenSaver");
        let own_watcher = claim(&connection, "org.kde.StatusNotifierWatcher");
        let host_name = format!("org.kde.StatusNotifierHost-{}", std::process::id());
        let _ = connection.request_name(host_name.as_str());

        {
            let connection = connection.clone();
            let events = events.clone();
            thread::spawn(move || tray::host(connection, tray_rx, events));
        }
        if !own_watcher {
            // Another watcher runs (for example inside a nested session); register as a host.
            let connection = connection.clone();
            let tray = tray_tx.clone();
            thread::spawn(move || adopt_external_watcher(&connection, &host_name, &tray));
        }
        {
            let connection = connection.clone();
            let tray = tray_tx.clone();
            thread::spawn(move || watch_item_signals(&connection, &tray));
        }
        {
            let connection = connection.clone();
            let tray = tray_tx.clone();
            let items = items.clone();
            let screensaver = screensaver.clone();
            thread::spawn(move || watch_names(&connection, &tray, &items, &screensaver));
        }
        Ok(Self {
            connection,
            tray: tray_tx,
        })
    }

    pub fn notification_closed(&self, id: u32, reason: u32) {
        let _ = self.connection.emit_signal(
            None::<&str>,
            NOTIFICATIONS_PATH,
            NOTIFICATIONS,
            "NotificationClosed",
            &(id, reason),
        );
    }

    pub fn action_invoked(&self, id: u32, key: &str) {
        let _ = self.connection.emit_signal(
            None::<&str>,
            NOTIFICATIONS_PATH,
            NOTIFICATIONS,
            "ActionInvoked",
            &(id, key),
        );
    }

    pub fn tray(&self, command: tray::Command) {
        let _ = self.tray.send(command);
    }

    /// Sends a playback command to the playing MPRIS player, or the first one.
    pub fn media(&self, key: MediaKey) {
        let method = match key {
            MediaKey::PlayPause => "PlayPause",
            MediaKey::Next => "Next",
            MediaKey::Previous => "Previous",
            MediaKey::Stop => "Stop",
            _ => return,
        };
        let connection = self.connection.clone();
        thread::spawn(move || {
            let names: Vec<String> = connection
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "ListNames",
                    &(),
                )
                .and_then(|reply| reply.body().deserialize())
                .unwrap_or_default();
            let players: Vec<_> = names
                .into_iter()
                .filter(|name| name.starts_with("org.mpris.MediaPlayer2."))
                .collect();
            let status = |name: &str| -> String {
                connection
                    .call_method(
                        Some(name),
                        "/org/mpris/MediaPlayer2",
                        Some("org.freedesktop.DBus.Properties"),
                        "Get",
                        &("org.mpris.MediaPlayer2.Player", "PlaybackStatus"),
                    )
                    .ok()
                    .and_then(|reply| reply.body().deserialize::<OwnedValue>().ok())
                    .and_then(|value| String::try_from(value).ok())
                    .unwrap_or_default()
            };
            let target = players
                .iter()
                .find(|name| status(name) == "Playing")
                .or_else(|| players.first());
            if let Some(name) = target {
                if let Err(error) = connection.call_method(
                    Some(name.as_str()),
                    "/org/mpris/MediaPlayer2",
                    Some("org.mpris.MediaPlayer2.Player"),
                    method,
                    &(),
                ) {
                    log!("media {method} on {name}: {error}");
                }
            }
        });
    }
}

fn adopt_external_watcher(connection: &Connection, host: &str, tray: &Sender<tray::Command>) {
    const WATCHER: &str = "org.kde.StatusNotifierWatcher";
    let _ = connection.call_method(
        Some(WATCHER),
        "/StatusNotifierWatcher",
        Some(WATCHER),
        "RegisterStatusNotifierHost",
        &(host,),
    );
    let items: Vec<String> = connection
        .call_method(
            Some(WATCHER),
            "/StatusNotifierWatcher",
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(WATCHER, "RegisteredStatusNotifierItems"),
        )
        .ok()
        .and_then(|reply| reply.body().deserialize::<OwnedValue>().ok())
        .and_then(|value| Vec::<String>::try_from(value).ok())
        .unwrap_or_default();
    let register = |item: &str| {
        let (service, sender) = match item.find('/') {
            Some(at) => (item[at..].to_owned(), item[..at].to_owned()),
            None => (item.to_owned(), item.to_owned()),
        };
        let _ = tray.send(tray::Command::Register { service, sender });
    };
    for item in &items {
        register(item);
    }
    let Ok(rule) = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface(WATCHER)
        .and_then(|rule| rule.member("StatusNotifierItemRegistered"))
        .map(|rule| rule.build())
    else {
        return;
    };
    let Ok(iterator) = MessageIterator::for_match_rule(rule, connection, None) else {
        return;
    };
    for message in iterator.flatten() {
        if let Ok(item) = message.body().deserialize::<String>() {
            register(&item);
        }
    }
}

fn watch_item_signals(connection: &Connection, tray: &Sender<tray::Command>) {
    let Ok(rule) = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.kde.StatusNotifierItem")
        .map(|rule| rule.build())
    else {
        return;
    };
    let Ok(iterator) = MessageIterator::for_match_rule(rule, connection, None) else {
        return;
    };
    for message in iterator.flatten() {
        let header = message.header();
        if let (Some(sender), Some(path)) = (header.sender(), header.path()) {
            let _ = tray.send(tray::Command::Changed {
                sender: sender.to_string(),
                path: path.to_string(),
            });
        }
    }
}

fn watch_names(
    connection: &Connection,
    tray: &Sender<tray::Command>,
    items: &Arc<Mutex<Vec<String>>>,
    screensaver: &ScreenSaver,
) {
    let Ok(rule) = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender("org.freedesktop.DBus")
        .and_then(|rule| rule.interface("org.freedesktop.DBus"))
        .and_then(|rule| rule.member("NameOwnerChanged"))
        .map(|rule| rule.build())
    else {
        return;
    };
    let Ok(iterator) = MessageIterator::for_match_rule(rule, connection, None) else {
        return;
    };
    for message in iterator.flatten() {
        let Ok((name, _old, new)) = message.body().deserialize::<(String, String, String)>() else {
            continue;
        };
        if !new.is_empty() {
            continue;
        }
        let removed: Vec<String> = {
            let mut items = items.lock().unwrap();
            let removed = items
                .iter()
                .filter(|item| **item == name || item.starts_with(&format!("{name}/")))
                .cloned()
                .collect();
            items.retain(|item| *item != name && !item.starts_with(&format!("{name}/")));
            removed
        };
        for item in removed {
            let _ = connection.emit_signal(
                None::<&str>,
                "/StatusNotifierWatcher",
                "org.kde.StatusNotifierWatcher",
                "StatusNotifierItemUnregistered",
                &(item.as_str(),),
            );
        }
        let _ = tray.send(tray::Command::Vanished(name.clone()));
        let had = {
            let mut cookies = screensaver.cookies.lock().unwrap();
            let before = cookies.len();
            cookies.retain(|_, owner| *owner != name);
            before != cookies.len()
        };
        if had {
            screensaver.publish();
        }
    }
}

pub enum SystemCommand {
    Power(PowerAction),
    Brightness { device: String, value: u32 },
    TakeSleepLock,
    ReleaseSleepLock,
}

/// The system bus side (logind).
#[derive(Clone)]
pub struct System {
    commands: Sender<SystemCommand>,
}

const LOGIN1: &str = "org.freedesktop.login1";
const MANAGER_PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";

impl System {
    pub fn start(events: &Events) -> Result<Self, String> {
        let connection = Connection::system().map_err(|error| format!("system bus: {error}"))?;
        let session_path: Option<OwnedObjectPath> = connection
            .call_method(
                Some(LOGIN1),
                MANAGER_PATH,
                Some(MANAGER),
                "GetSessionByPID",
                &(std::process::id(),),
            )
            .and_then(|reply| reply.body().deserialize())
            .map_err(|error| log!("logind session: {error}"))
            .ok();
        let can_hibernate = connection
            .call_method(
                Some(LOGIN1),
                MANAGER_PATH,
                Some(MANAGER),
                "CanHibernate",
                &(),
            )
            .and_then(|reply| reply.body().deserialize::<String>())
            .is_ok_and(|answer| answer == "yes");
        events.send(Event::CanHibernate(can_hibernate));

        let (commands, receiver) = mpsc::channel();
        {
            let connection = connection.clone();
            let events = events.clone();
            let session_path = session_path.clone();
            thread::spawn(move || {
                let mut sleep_lock: Option<OwnedFd> = None;
                for command in receiver {
                    match command {
                        SystemCommand::Power(action) => {
                            let method = match action {
                                PowerAction::Suspend => "Suspend",
                                PowerAction::Hibernate => "Hibernate",
                                PowerAction::Reboot => "Reboot",
                                PowerAction::PowerOff => "PowerOff",
                                PowerAction::Lock | PowerAction::Logout => continue,
                            };
                            if let Err(error) = connection.call_method(
                                Some(LOGIN1),
                                MANAGER_PATH,
                                Some(MANAGER),
                                method,
                                &(true,),
                            ) {
                                events.send(Event::Error(format!("{method}: {error}")));
                            }
                        }
                        SystemCommand::Brightness { device, value } => {
                            let path = session_path
                                .as_ref()
                                .map(|path| path.as_str().to_owned())
                                .unwrap_or_else(|| "/org/freedesktop/login1/session/auto".into());
                            if let Err(error) = connection.call_method(
                                Some(LOGIN1),
                                path.as_str(),
                                Some("org.freedesktop.login1.Session"),
                                "SetBrightness",
                                &("backlight", device.as_str(), value),
                            ) {
                                log!("SetBrightness: {error}");
                            }
                        }
                        SystemCommand::TakeSleepLock => {
                            if sleep_lock.is_none() {
                                sleep_lock = connection
                                    .call_method(
                                        Some(LOGIN1),
                                        MANAGER_PATH,
                                        Some(MANAGER),
                                        "Inhibit",
                                        &(
                                            "sleep",
                                            "KawaraWM",
                                            "Lock the screen before sleeping",
                                            "delay",
                                        ),
                                    )
                                    .and_then(|reply| reply.body().deserialize::<DbusFd>())
                                    .map(OwnedFd::from)
                                    .map_err(|error| log!("sleep inhibitor: {error}"))
                                    .ok();
                            }
                        }
                        SystemCommand::ReleaseSleepLock => sleep_lock = None,
                    }
                }
            });
        }
        {
            let connection = connection.clone();
            let events = events.clone();
            thread::spawn(move || {
                let Ok(rule) = MatchRule::builder()
                    .msg_type(zbus::message::Type::Signal)
                    .interface(MANAGER)
                    .and_then(|rule| rule.member("PrepareForSleep"))
                    .map(|rule| rule.build())
                else {
                    return;
                };
                let Ok(iterator) = MessageIterator::for_match_rule(rule, &connection, None) else {
                    return;
                };
                for message in iterator.flatten() {
                    if let Ok(start) = message.body().deserialize::<bool>() {
                        events.send(Event::PrepareForSleep(start));
                    }
                }
            });
        }
        if let Some(path) = session_path {
            let connection = connection.clone();
            let events = events.clone();
            thread::spawn(move || {
                let Ok(rule) = MatchRule::builder()
                    .msg_type(zbus::message::Type::Signal)
                    .interface("org.freedesktop.login1.Session")
                    .and_then(|rule| rule.member("Lock"))
                    .and_then(|rule| rule.path(path.as_str().to_owned()))
                    .map(|rule| rule.build())
                else {
                    return;
                };
                let Ok(iterator) = MessageIterator::for_match_rule(rule, &connection, None) else {
                    return;
                };
                for _ in iterator.flatten() {
                    events.send(Event::LockRequested);
                }
            });
        }
        Ok(Self { commands })
    }

    pub fn send(&self, command: SystemCommand) {
        let _ = self.commands.send(command);
    }
}
