//! StatusNotifierItem host: tray icons and their dbusmenu menus.

use crate::{
    events::{Event, Events},
    image::Rgba,
    log,
};
use std::{
    collections::HashMap,
    env,
    path::{Path, PathBuf},
    sync::mpsc::Receiver,
};
use zbus::{
    blocking::Connection,
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

/// Icon size in device pixels (the panel draws at twice the logical size).
pub const ICON_PIXELS: u32 = 36;

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// `bus_name/object/path`
    pub key: String,
    pub title: String,
    pub icon: Option<Rgba>,
    pub has_menu: bool,
    pub item_is_menu: bool,
    pub passive: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuItem {
    pub id: i32,
    pub label: String,
    pub enabled: bool,
    pub separator: bool,
    pub depth: u8,
    pub toggle: Option<bool>,
}

pub enum Command {
    Register { service: String, sender: String },
    Vanished(String),
    Changed { sender: String, path: String },
    Activate { key: String, x: i32, y: i32 },
    Secondary { key: String, x: i32, y: i32 },
    Menu { key: String },
    MenuEvent { key: String, id: i32 },
}

const ITEM: &str = "org.kde.StatusNotifierItem";

struct Entry {
    item: Item,
    destination: String,
    path: String,
    owner: String,
    menu: Option<String>,
}

pub fn host(connection: Connection, commands: Receiver<Command>, events: Events) {
    let mut entries: Vec<Entry> = Vec::new();
    let publish = |entries: &[Entry], events: &Events| {
        events.send(Event::Tray(
            entries.iter().map(|entry| entry.item.clone()).collect(),
        ));
    };
    for command in commands {
        match command {
            Command::Register { service, sender } => {
                let (destination, path) = if service.starts_with('/') {
                    (sender.clone(), service)
                } else {
                    (service, "/StatusNotifierItem".to_owned())
                };
                let owner = owner_of(&connection, &destination).unwrap_or(sender);
                let key = format!("{destination}{path}");
                entries.retain(|entry| entry.item.key != key);
                match fetch(&connection, &destination, &path, &key) {
                    Ok((item, menu)) => {
                        entries.push(Entry {
                            item,
                            destination,
                            path,
                            owner,
                            menu,
                        });
                        publish(&entries, &events);
                    }
                    Err(error) => log!("tray item {key}: {error}"),
                }
            }
            Command::Vanished(name) => {
                let before = entries.len();
                entries.retain(|entry| entry.owner != name && entry.destination != name);
                if entries.len() != before {
                    publish(&entries, &events);
                }
            }
            Command::Changed { sender, path } => {
                let mut changed = false;
                for entry in entries
                    .iter_mut()
                    .filter(|entry| entry.owner == sender && entry.path == path)
                {
                    if let Ok((item, menu)) = fetch(
                        &connection,
                        &entry.destination,
                        &entry.path,
                        &entry.item.key,
                    ) {
                        changed |= entry.item != item;
                        entry.item = item;
                        entry.menu = menu;
                    }
                }
                if changed {
                    publish(&entries, &events);
                }
            }
            Command::Activate { key, x, y } => {
                activate(&connection, &entries, &key, "Activate", (x, y), &events);
            }
            Command::Secondary { key, x, y } => {
                activate(
                    &connection,
                    &entries,
                    &key,
                    "SecondaryActivate",
                    (x, y),
                    &events,
                );
            }
            Command::Menu { key } => {
                let Some(entry) = entries.iter().find(|entry| entry.item.key == key) else {
                    continue;
                };
                show_menu(&connection, entry, &events);
            }
            Command::MenuEvent { key, id } => {
                let Some(entry) = entries.iter().find(|entry| entry.item.key == key) else {
                    continue;
                };
                if let Some(menu) = &entry.menu {
                    let result = connection.call_method(
                        Some(entry.destination.as_str()),
                        menu.as_str(),
                        Some("com.canonical.dbusmenu"),
                        "Event",
                        &(id, "clicked", Value::from(""), 0u32),
                    );
                    if let Err(error) = result {
                        log!("tray menu event: {error}");
                    }
                }
            }
        }
    }
}

fn activate(
    connection: &Connection,
    entries: &[Entry],
    key: &str,
    method: &str,
    (x, y): (i32, i32),
    events: &Events,
) {
    let Some(entry) = entries.iter().find(|entry| entry.item.key == key) else {
        return;
    };
    if entry.item.item_is_menu && entry.menu.is_some() && method == "Activate" {
        show_menu(connection, entry, events);
        return;
    }
    let result = connection.call_method(
        Some(entry.destination.as_str()),
        entry.path.as_str(),
        Some(ITEM),
        method,
        &(x, y),
    );
    if let Err(error) = result {
        if entry.menu.is_some() && method == "Activate" {
            show_menu(connection, entry, events);
        } else {
            log!("tray {method} {key}: {error}");
        }
    }
}

fn show_menu(connection: &Connection, entry: &Entry, events: &Events) {
    let Some(menu) = &entry.menu else {
        return;
    };
    let destination = entry.destination.as_str();
    let _ = connection.call_method(
        Some(destination),
        menu.as_str(),
        Some("com.canonical.dbusmenu"),
        "AboutToShow",
        &(0i32,),
    );
    let reply = connection.call_method(
        Some(destination),
        menu.as_str(),
        Some("com.canonical.dbusmenu"),
        "GetLayout",
        &(0i32, -1i32, Vec::<&str>::new()),
    );
    let layout = reply.and_then(|reply| {
        reply
            .body()
            .deserialize::<(u32, (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>))>()
    });
    match layout {
        Ok((_, (_, _, children))) => {
            let mut items = Vec::new();
            flatten(children, 0, &mut items);
            events.send(Event::TrayMenu {
                key: entry.item.key.clone(),
                items,
            });
        }
        Err(error) => log!("tray menu {}: {error}", entry.item.key),
    }
}

type Node = (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);

fn flatten(children: Vec<OwnedValue>, depth: u8, items: &mut Vec<MenuItem>) {
    for child in children {
        let Ok((id, properties, grandchildren)) = Node::try_from(child) else {
            continue;
        };
        let string = |name: &str| {
            properties
                .get(name)
                .and_then(|value| String::try_from(value.clone()).ok())
        };
        let flag = |name: &str| {
            properties
                .get(name)
                .and_then(|value| bool::try_from(value.clone()).ok())
        };
        if flag("visible") == Some(false) {
            continue;
        }
        let separator = string("type").as_deref() == Some("separator");
        let toggle = string("toggle-type")
            .filter(|kind| !kind.is_empty())
            .map(|_| {
                properties
                    .get("toggle-state")
                    .and_then(|value| i32::try_from(value.clone()).ok())
                    == Some(1)
            });
        items.push(MenuItem {
            id,
            label: mnemonic(&string("label").unwrap_or_default()),
            enabled: flag("enabled") != Some(false),
            separator,
            depth,
            toggle,
        });
        if !grandchildren.is_empty() && depth < 2 {
            flatten(grandchildren, depth + 1, items);
        }
    }
}

/// Removes GTK-style mnemonics: `_File` becomes `File`, `__` becomes `_`.
pub fn mnemonic(label: &str) -> String {
    let mut out = String::new();
    let mut chars = label.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '_' {
            if chars.peek() == Some(&'_') {
                out.push('_');
                chars.next();
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn owner_of(connection: &Connection, name: &str) -> Option<String> {
    if name.starts_with(':') {
        return Some(name.to_owned());
    }
    connection
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "GetNameOwner",
            &(name,),
        )
        .ok()?
        .body()
        .deserialize::<String>()
        .ok()
}

fn fetch(
    connection: &Connection,
    destination: &str,
    path: &str,
    key: &str,
) -> zbus::Result<(Item, Option<String>)> {
    let reply = connection.call_method(
        Some(destination),
        path,
        Some("org.freedesktop.DBus.Properties"),
        "GetAll",
        &(ITEM,),
    )?;
    let properties: HashMap<String, OwnedValue> = reply.body().deserialize()?;
    let string = |name: &str| {
        properties
            .get(name)
            .and_then(|value| String::try_from(value.clone()).ok())
            .unwrap_or_default()
    };
    let status = string("Status");
    let attention = status == "NeedsAttention";
    let pixmap_name = if attention {
        "AttentionIconPixmap"
    } else {
        "IconPixmap"
    };
    let icon_name = if attention && !string("AttentionIconName").is_empty() {
        string("AttentionIconName")
    } else {
        string("IconName")
    };
    let icon = properties
        .get(pixmap_name)
        .and_then(|value| Vec::<(i32, i32, Vec<u8>)>::try_from(value.clone()).ok())
        .and_then(|pixmaps| best_pixmap(&pixmaps))
        .or_else(|| {
            (!icon_name.is_empty())
                .then(|| find_icon(&icon_name, Some(&string("IconThemePath"))))
                .flatten()
        })
        .map(|icon| icon.resize(ICON_PIXELS, ICON_PIXELS));
    let menu = properties
        .get("Menu")
        .and_then(|value| OwnedObjectPath::try_from(value.clone()).ok())
        .map(|path| path.to_string())
        .filter(|path| path != "/");
    let title = [string("Title"), string("Id")]
        .into_iter()
        .find(|title| !title.is_empty())
        .unwrap_or_else(|| destination.to_owned());
    let item = Item {
        key: key.to_owned(),
        title,
        icon,
        has_menu: menu.is_some(),
        item_is_menu: properties
            .get("ItemIsMenu")
            .and_then(|value| bool::try_from(value.clone()).ok())
            .unwrap_or(false),
        passive: status == "Passive",
    };
    Ok((item, menu))
}

fn best_pixmap(pixmaps: &[(i32, i32, Vec<u8>)]) -> Option<Rgba> {
    let (width, height, data) = pixmaps
        .iter()
        .filter(|(width, height, _)| *width > 0 && *height > 0)
        .min_by_key(|(width, _, _)| {
            let width = *width as u32;
            // Prefer the smallest pixmap that is at least the target size.
            if width >= ICON_PIXELS {
                width - ICON_PIXELS
            } else {
                10_000 + ICON_PIXELS - width
            }
        })?;
    Rgba::from_argb_be(*width as u32, *height as u32, data)
}

fn data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
    {
        dirs.push(home);
    }
    let system = env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    dirs.extend(
        system
            .split(':')
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from),
    );
    dirs
}

/// Looks up a PNG icon by name in the icon themes. SVG-only icons are not supported.
pub fn find_icon(name: &str, theme_path: Option<&str>) -> Option<Rgba> {
    let path = Path::new(name);
    if path.is_absolute() {
        return crate::image::load(path).ok();
    }
    let file = format!("{name}.png");
    let mut roots = Vec::new();
    if let Some(theme_path) = theme_path.filter(|path| !path.is_empty()) {
        roots.push(PathBuf::from(theme_path));
    }
    for dir in data_dirs() {
        roots.push(dir.join("icons"));
    }
    const SIZES: [&str; 9] = [
        "32x32", "48x48", "36x36", "64x64", "24x24", "22x22", "128x128", "16x16", "256x256",
    ];
    const THEMES: [&str; 5] = ["hicolor", "Adwaita", "breeze", "Papirus", "elementary"];
    for root in &roots {
        if let Some(image) = root
            .join(&file)
            .is_file()
            .then(|| crate::image::load(&root.join(&file)).ok())
            .flatten()
        {
            return Some(image);
        }
        for theme in THEMES {
            for size in SIZES {
                let base = root.join(theme).join(size);
                let Ok(categories) = std::fs::read_dir(&base) else {
                    continue;
                };
                for category in categories.flatten() {
                    let candidate = category.path().join(&file);
                    if candidate.is_file() {
                        if let Ok(image) = crate::image::load(&candidate) {
                            return Some(image);
                        }
                    }
                }
            }
        }
    }
    for dir in data_dirs() {
        let candidate = dir.join("pixmaps").join(&file);
        if candidate.is_file() {
            if let Ok(image) = crate::image::load(&candidate) {
                return Some(image);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_mnemonics() {
        assert_eq!(mnemonic("_Quit"), "Quit");
        assert_eq!(mnemonic("Save__As"), "Save_As");
        assert_eq!(mnemonic("Plain"), "Plain");
    }

    #[test]
    fn picks_the_closest_pixmap_at_least_as_large() {
        let pixmaps = vec![
            (16, 16, vec![255; 16 * 16 * 4]),
            (48, 48, vec![255; 48 * 48 * 4]),
            (64, 64, vec![255; 64 * 64 * 4]),
        ];
        assert_eq!(best_pixmap(&pixmaps).unwrap().width, 48);
    }
}
