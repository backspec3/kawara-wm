//! Delivers work finished on background threads to the Wayland thread.
//!
//! Senders push an [`Event`] and then issue `wl_display.sync`; the resulting callback wakes
//! the blocking dispatch loop, which drains the channel.

use crate::{notify::Notification, tray, Wm};
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender},
};
use wayland_client::{Connection, QueueHandle};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OsdKind {
    Volume,
    Microphone,
    Brightness,
}

pub enum Event {
    Notify(Notification),
    CloseNotification(u32),
    Tray(Vec<tray::Item>),
    TrayMenu {
        key: String,
        items: Vec<tray::MenuItem>,
    },
    Inhibited(bool),
    PrepareForSleep(bool),
    LockRequested,
    CanHibernate(bool),
    ClipboardText(String),
    Screenshot(Result<PathBuf, String>),
    Osd {
        kind: OsdKind,
        value: u8,
        muted: bool,
    },
    Error(String),
    Settings(crate::settings::Message),
    Android(crate::android::Message),
    /// The configuration file was saved.
    ConfigChanged,
}

#[derive(Clone)]
pub struct Events {
    sender: Sender<Event>,
    connection: Connection,
    queue: QueueHandle<Wm>,
}

impl Events {
    pub fn new(connection: Connection, queue: QueueHandle<Wm>) -> (Self, Receiver<Event>) {
        let (sender, receiver) = mpsc::channel();
        (
            Self {
                sender,
                connection,
                queue,
            },
            receiver,
        )
    }

    pub fn send(&self, event: Event) {
        if self.sender.send(event).is_ok() {
            self.wake();
        }
    }

    pub fn wake(&self) {
        self.connection.display().sync(&self.queue, ());
        let _ = self.connection.flush();
    }
}
