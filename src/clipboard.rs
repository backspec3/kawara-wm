//! Clipboard history through ext-data-control-v1.

use crate::{
    events::{Event, Events},
    log, Wm,
};
use rustix::{
    event::{poll, PollFd, PollFlags, Timespec},
    pipe::{pipe_with, PipeFlags},
};
use std::{
    collections::HashMap,
    fs::File,
    io::{Read, Write},
    os::fd::{AsFd, OwnedFd},
    sync::Arc,
    thread,
};
use wayland_client::{
    backend::ObjectId, globals::GlobalList, protocol::wl_seat::WlSeat, Connection, Dispatch, Proxy,
    QueueHandle,
};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1::{self, ExtDataControlDeviceV1},
    ext_data_control_manager_v1::ExtDataControlManagerV1,
    ext_data_control_offer_v1::{self, ExtDataControlOfferV1},
    ext_data_control_source_v1::{self, ExtDataControlSourceV1},
};

const MAX_ENTRIES: usize = 50;
const MAX_BYTES: usize = 1024 * 1024;
const TEXT_TYPES: [&str; 5] = [
    "text/plain;charset=utf-8",
    "text/plain",
    "UTF8_STRING",
    "STRING",
    "TEXT",
];
/// Password managers mark secrets with this type; such selections are not recorded.
const SECRET_TYPE: &str = "x-kde-passwordManagerHint";

struct Owned {
    source: ExtDataControlSourceV1,
    types: Vec<String>,
    data: Arc<Vec<u8>>,
}

pub struct Clipboard {
    manager: Option<ExtDataControlManagerV1>,
    devices: HashMap<ObjectId, ExtDataControlDeviceV1>,
    offers: HashMap<ObjectId, (ExtDataControlOfferV1, Vec<String>)>,
    current: HashMap<ObjectId, ObjectId>,
    owned: Option<Owned>,
    pub history: Vec<String>,
    events: Events,
}

impl Clipboard {
    pub fn new(globals: &GlobalList, qh: &QueueHandle<Wm>, events: Events) -> Self {
        Self {
            manager: globals.bind(qh, 1..=1, ()).ok(),
            devices: HashMap::new(),
            offers: HashMap::new(),
            current: HashMap::new(),
            owned: None,
            history: Vec::new(),
            events,
        }
    }

    pub fn available(&self) -> bool {
        self.manager.is_some()
    }

    pub fn add_seat(&mut self, id: &ObjectId, seat: &WlSeat, qh: &QueueHandle<Wm>) {
        if let Some(manager) = &self.manager {
            if !self.devices.contains_key(id) {
                self.devices
                    .insert(id.clone(), manager.get_data_device(seat, qh, id.clone()));
            }
        }
    }

    pub fn remove_seat(&mut self, id: &ObjectId) {
        if let Some(device) = self.devices.remove(id) {
            device.destroy();
        }
        if let Some(offer) = self.current.remove(id) {
            if let Some((offer, _)) = self.offers.remove(&offer) {
                offer.destroy();
            }
        }
    }

    pub fn record(&mut self, text: String) {
        if text.trim().is_empty() {
            return;
        }
        self.history.retain(|known| *known != text);
        self.history.insert(0, text);
        self.history.truncate(MAX_ENTRIES);
    }

    /// Makes `data` the selection on every seat, offered under `types`.
    pub fn set(&mut self, types: Vec<String>, data: Vec<u8>, qh: &QueueHandle<Wm>) {
        let Some(manager) = &self.manager else {
            return;
        };
        if let Some(previous) = self.owned.take() {
            previous.source.destroy();
        }
        let source = manager.create_data_source(qh, ());
        for kind in &types {
            source.offer(kind.clone());
        }
        for device in self.devices.values() {
            device.set_selection(Some(&source));
        }
        self.owned = Some(Owned {
            source,
            types,
            data: Arc::new(data),
        });
    }

    pub fn set_text(&mut self, text: String, qh: &QueueHandle<Wm>) {
        let types = TEXT_TYPES.iter().map(|kind| (*kind).to_owned()).collect();
        self.record(text.clone());
        self.set(types, text.into_bytes(), qh);
    }

    fn receive(&self, offer: &ExtDataControlOfferV1, kind: &str) {
        let Ok((read, write)) = pipe_with(PipeFlags::CLOEXEC) else {
            return;
        };
        offer.receive(kind.to_owned(), write.as_fd());
        drop(write);
        let events = self.events.clone();
        thread::spawn(move || {
            if let Some(text) = read_all(read) {
                events.send(Event::ClipboardText(text));
            }
        });
    }
}

fn read_all(fd: OwnedFd) -> Option<String> {
    let mut file = File::from(fd);
    let mut data = Vec::new();
    let mut buffer = [0; 16384];
    loop {
        let mut fds = [PollFd::new(&file, PollFlags::IN)];
        let timeout = Timespec {
            tv_sec: 3,
            tv_nsec: 0,
        };
        match poll(&mut fds, Some(&timeout)) {
            Ok(0) => return None,
            Ok(_) => {}
            Err(rustix::io::Errno::INTR) => continue,
            Err(_) => return None,
        }
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                data.extend_from_slice(&buffer[..count]);
                if data.len() > MAX_BYTES {
                    return None;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    String::from_utf8(data).ok()
}

impl Dispatch<ExtDataControlDeviceV1, ObjectId> for Wm {
    wayland_client::event_created_child!(Wm, ExtDataControlDeviceV1, [
        ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ExtDataControlOfferV1, ())
    ]);

    fn event(
        wm: &mut Self,
        device: &ExtDataControlDeviceV1,
        event: ext_data_control_device_v1::Event,
        seat: &ObjectId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let clipboard = &mut wm.clipboard;
        match event {
            ext_data_control_device_v1::Event::DataOffer { id } => {
                clipboard.offers.insert(id.id(), (id, Vec::new()));
            }
            ext_data_control_device_v1::Event::Selection { id } => {
                if let Some(previous) = clipboard.current.remove(seat) {
                    if id.as_ref().map(Proxy::id) != Some(previous.clone()) {
                        if let Some((offer, _)) = clipboard.offers.remove(&previous) {
                            offer.destroy();
                        }
                    }
                }
                let Some(offer) = id else { return };
                clipboard.current.insert(seat.clone(), offer.id());
                let Some((_, types)) = clipboard.offers.get(&offer.id()) else {
                    return;
                };
                let ours = clipboard.owned.as_ref().is_some_and(|owned| {
                    owned.types.len() == types.len()
                        && owned.types.iter().all(|kind| types.contains(kind))
                });
                if ours || types.iter().any(|kind| kind == SECRET_TYPE) {
                    return;
                }
                if let Some(kind) = TEXT_TYPES
                    .iter()
                    .find(|kind| types.iter().any(|known| known == *kind))
                {
                    clipboard.receive(&offer, kind);
                }
            }
            ext_data_control_device_v1::Event::PrimarySelection { id: Some(offer) } => {
                if let Some((offer, _)) = clipboard.offers.remove(&offer.id()) {
                    offer.destroy();
                }
            }
            ext_data_control_device_v1::Event::Finished => {
                clipboard
                    .devices
                    .retain(|_, known| known.id() != device.id());
                device.destroy();
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtDataControlOfferV1, ()> for Wm {
    fn event(
        wm: &mut Self,
        offer: &ExtDataControlOfferV1,
        event: ext_data_control_offer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_data_control_offer_v1::Event::Offer { mime_type } = event {
            if let Some((_, types)) = wm.clipboard.offers.get_mut(&offer.id()) {
                types.push(mime_type);
            }
        }
    }
}

impl Dispatch<ExtDataControlSourceV1, ()> for Wm {
    fn event(
        wm: &mut Self,
        source: &ExtDataControlSourceV1,
        event: ext_data_control_source_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_data_control_source_v1::Event::Send { mime_type, fd } => {
                let Some(owned) = wm
                    .clipboard
                    .owned
                    .as_ref()
                    .filter(|owned| owned.source.id() == source.id())
                else {
                    return;
                };
                if !owned.types.contains(&mime_type) {
                    return;
                }
                let data = owned.data.clone();
                thread::spawn(move || {
                    let mut file = File::from(fd);
                    if let Err(error) = file.write_all(&data) {
                        log!("clipboard: {error}");
                    }
                });
            }
            ext_data_control_source_v1::Event::Cancelled => {
                if wm
                    .clipboard
                    .owned
                    .as_ref()
                    .is_some_and(|owned| owned.source.id() == source.id())
                {
                    wm.clipboard.owned = None;
                }
                source.destroy();
            }
            _ => {}
        }
    }
}

wayland_client::delegate_noop!(Wm: ignore ExtDataControlManagerV1);
