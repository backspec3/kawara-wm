use crate::{apps, paint, protocol::window_management, Action, Output, Point, Wm, PROJECT_COUNT};
use fontdue::Font;
use std::{
    collections::{HashMap, HashSet},
    error::Error,
    fs::File,
    io::{self, Read, Write},
    os::fd::{AsFd, OwnedFd},
    ptr::NonNull,
};
use wayland_client::{
    backend::ObjectId,
    globals::GlobalList,
    protocol::{
        wl_buffer, wl_compositor, wl_keyboard, wl_pointer, wl_registry, wl_seat, wl_shm,
        wl_shm_pool, wl_surface,
    },
    Connection, Dispatch, Proxy, QueueHandle, WEnum,
};
use wayland_protocols::wp::{
    cursor_shape::v1::client::{wp_cursor_shape_device_v1, wp_cursor_shape_manager_v1},
    viewporter::client::{wp_viewport, wp_viewporter},
};
use window_management::{
    river_node_v1::RiverNodeV1, river_shell_surface_v1::RiverShellSurfaceV1,
    river_window_manager_v1::RiverWindowManagerV1,
};
use xkb::keysyms;
use xkbcommon_dl as xkb;

pub const PANEL_HEIGHT: i32 = 48;
const INK: u32 = 0xf3f6fa;
const MUTED: u32 = 0xaab9c9;
const ACCENT: u32 = 0x8ce4d5;
const PANEL: u32 = 0x141f2d;
const EDGE: u32 = 0x314254;
const BUTTON: u32 = 0x26374a;
const MENU: u32 = 0x1b2939;
const ROW: i32 = 34;

#[derive(Clone, PartialEq, Eq)]
pub enum Control {
    Apps,
    Terminal,
    Cycle,
    Project(usize),
    Exit,
    Cancel,
    ConfirmExit,
    Launch(usize),
    Previous,
    Next,
}

#[derive(Clone, PartialEq, Eq)]
pub struct PanelState {
    pub active: usize,
    pub occupied: [bool; PROJECT_COUNT],
    pub title: String,
}

type Rect = (i32, i32, i32, i32);

fn contains((x, y, w, h): Rect, (px, py): Point) -> bool {
    px >= x && py >= y && px < x + w && py < y + h
}

fn panel_buttons(width: i32, can_exit: bool) -> Vec<(Rect, Control)> {
    let mut buttons = vec![
        ((10, 7, 63, 34), Control::Apps),
        ((80, 7, 38, 34), Control::Terminal),
    ];
    let right = if can_exit { 42 } else { 8 };
    let step = ((width - right - 134) / PROJECT_COUNT as i32).clamp(12, 34);
    for project in 0..PROJECT_COUNT {
        let x = 130 + project as i32 * step;
        if x + step <= width - right {
            buttons.push(((x, 9, step - 3, 30), Control::Project(project)));
        }
    }
    let cycle_x = buttons.last().map_or(130, |((x, _, w, _), _)| x + w + 13);
    if width - right - cycle_x >= 78 {
        buttons.push(((cycle_x, 7, 76, 34), Control::Cycle));
    }
    if can_exit && width >= 180 {
        buttons.push(((width - 38, 7, 28, 34), Control::Exit));
    }
    buttons
}

struct Layer {
    surface: wl_surface::WlSurface,
    role: RiverShellSurfaceV1,
    node: RiverNodeV1,
}

impl Layer {
    fn new(
        compositor: &wl_compositor::WlCompositor,
        manager: &RiverWindowManagerV1,
        qh: &QueueHandle<Wm>,
        scale: i32,
    ) -> Self {
        let surface = compositor.create_surface(qh, ());
        let role = manager.get_shell_surface(&surface, qh, ());
        let node = role.get_node(qh, ());
        surface.set_buffer_scale(scale);
        Self {
            surface,
            role,
            node,
        }
    }

    fn commit(
        &self,
        shm: &wl_shm::WlShm,
        image: &paint::Canvas,
        qh: &QueueHandle<Wm>,
    ) -> io::Result<()> {
        let fd = rustix::fs::memfd_create("nextwm-surface", rustix::fs::MemfdFlags::CLOEXEC)?;
        let mut file = File::from(fd);
        file.write_all(&image.pixels)?;
        let pool = shm.create_pool(file.as_fd(), image.pixels.len() as i32, qh, ());
        let buffer = pool.create_buffer(
            0,
            image.width,
            image.height,
            image.width * 4,
            wl_shm::Format::Xrgb8888,
            qh,
            (),
        );
        pool.destroy();
        self.role.sync_next_commit();
        self.surface.attach(Some(&buffer), 0, 0);
        self.surface.damage_buffer(0, 0, image.width, image.height);
        self.surface.commit();
        Ok(())
    }

    fn destroy(self) {
        self.node.destroy();
        self.role.destroy();
        self.surface.destroy();
    }
}

struct Screen {
    background: Layer,
    viewport: wp_viewport::WpViewport,
    panel: Layer,
    size: Point,
    drawn_panel: Option<PanelState>,
}

struct KeyboardState {
    library: &'static xkb::XkbCommon,
    state: NonNull<xkb::xkb_state>,
}

impl KeyboardState {
    fn read(fd: OwnedFd, size: u32) -> Option<Self> {
        if size > 4 * 1024 * 1024 {
            return None;
        }
        let mut keymap = Vec::with_capacity(size as usize);
        File::from(fd)
            .take(u64::from(size))
            .read_to_end(&mut keymap)
            .ok()?;
        let text = std::ffi::CStr::from_bytes_with_nul(&keymap).ok()?;
        let library = xkb::xkbcommon_option()?;
        // libxkbcommon owns the context, keymap and state through independent references.
        unsafe {
            let context = NonNull::new((library.xkb_context_new)(
                xkb::xkb_context_flags::XKB_CONTEXT_NO_FLAGS,
            ))?;
            let keymap = (library.xkb_keymap_new_from_string)(
                context.as_ptr(),
                text.as_ptr(),
                xkb::xkb_keymap_format::XKB_KEYMAP_FORMAT_TEXT_V1,
                xkb::xkb_keymap_compile_flags::XKB_KEYMAP_COMPILE_NO_FLAGS,
            );
            (library.xkb_context_unref)(context.as_ptr());
            let keymap = NonNull::new(keymap)?;
            let state = (library.xkb_state_new)(keymap.as_ptr());
            (library.xkb_keymap_unref)(keymap.as_ptr());
            Some(Self {
                library,
                state: NonNull::new(state)?,
            })
        }
    }

    fn modifiers(&self, depressed: u32, latched: u32, locked: u32, group: u32) {
        // Wayland sends evdev modifiers and the effective group for the current keymap.
        unsafe {
            (self.library.xkb_state_update_mask)(
                self.state.as_ptr(),
                depressed,
                latched,
                locked,
                0,
                0,
                group,
            );
        }
    }

    fn key(&self, code: u32) -> (u32, Option<char>) {
        let code = code.saturating_add(8);
        // XKB keycodes are offset from Wayland's evdev keycodes by eight.
        unsafe {
            let sym = (self.library.xkb_state_key_get_one_sym)(self.state.as_ptr(), code);
            let text = (self.library.xkb_state_key_get_utf32)(self.state.as_ptr(), code);
            (sym, char::from_u32(text).filter(|c| !c.is_control()))
        }
    }
}

impl Drop for KeyboardState {
    fn drop(&mut self) {
        // The state was allocated by the same library and is uniquely owned here.
        unsafe {
            (self.library.xkb_state_unref)(self.state.as_ptr());
        }
    }
}

struct Input {
    seat: wl_seat::WlSeat,
    pointer: Option<wl_pointer::WlPointer>,
    cursor: Option<wp_cursor_shape_device_v1::WpCursorShapeDeviceV1>,
    surface: Option<ObjectId>,
    location: Point,
    pressed: Option<Control>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    keymap: Option<KeyboardState>,
}

impl Input {
    fn release_pointer(&mut self) {
        if let Some(cursor) = self.cursor.take() {
            cursor.destroy();
        }
        if let Some(pointer) = self.pointer.take() {
            pointer.release();
        }
        self.surface = None;
        self.pressed = None;
    }

    fn release_keyboard(&mut self) {
        if let Some(keyboard) = self.keyboard.take() {
            keyboard.release();
        }
        self.keymap = None;
    }
}

#[derive(PartialEq, Eq)]
enum MenuKind {
    Apps,
    Exit,
}

struct Popup {
    layer: Layer,
    output: ObjectId,
    seat: ObjectId,
    kind: MenuKind,
    query: String,
    results: Vec<usize>,
    selected: usize,
    dirty: bool,
    size: Point,
}

impl Popup {
    fn rows(&self) -> usize {
        ((self.size.1 - 124) / ROW).clamp(1, 9) as usize
    }

    fn controls(&self) -> Vec<(Rect, Control)> {
        let (width, height) = self.size;
        if self.kind == MenuKind::Exit {
            return vec![
                ((14, height - 48, (width - 42) / 2, 34), Control::Cancel),
                (
                    (width / 2 + 7, height - 48, (width - 42) / 2, 34),
                    Control::ConfirmExit,
                ),
            ];
        }

        let rows = self.rows();
        let first = (self.selected / rows) * rows;
        let mut controls = vec![((width - 44, 10, 32, 30), Control::Cancel)];
        controls.extend(self.results.iter().skip(first).take(rows).enumerate().map(
            |(row, index)| {
                (
                    (10, 76 + row as i32 * ROW, width - 20, ROW - 2),
                    Control::Launch(*index),
                )
            },
        ));
        if first > 0 {
            controls.push(((10, height - 40, 92, 30), Control::Previous));
        }
        if first + rows < self.results.len() {
            controls.push(((width - 102, height - 40, 92, 30), Control::Next));
        }
        controls
    }

    fn advance(&mut self, delta: isize) {
        self.selected = self
            .selected
            .saturating_add_signed(delta)
            .min(self.results.len().saturating_sub(1));
        self.dirty = true;
    }

    fn filter(&mut self, apps: &[apps::App]) {
        self.results = apps::search(apps, &self.query);
        self.selected = 0;
        self.dirty = true;
    }
}

pub struct Desktop {
    manager: RiverWindowManagerV1,
    registry: wl_registry::WlRegistry,
    compositor: wl_compositor::WlCompositor,
    shm: wl_shm::WlShm,
    viewporter: wp_viewporter::WpViewporter,
    cursor_manager: Option<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1>,
    font: Font,
    screens: HashMap<ObjectId, Screen>,
    input: HashMap<ObjectId, Input>,
    wallpaper: paint::Canvas,
    apps: Vec<apps::App>,
    popup: Option<Popup>,
    error: Option<String>,
    exit_requested: bool,
}

impl Desktop {
    pub fn new(
        globals: &GlobalList,
        manager: RiverWindowManagerV1,
        qh: &QueueHandle<Wm>,
    ) -> Result<Self, Box<dyn Error>> {
        let font = paint::load_font().map_err(io::Error::other)?;
        Ok(Self {
            manager,
            registry: globals.registry().clone(),
            compositor: globals.bind(qh, 4..=4, ())?,
            shm: globals.bind(qh, 1..=1, ())?,
            viewporter: globals.bind(qh, 1..=1, ())?,
            cursor_manager: globals.bind(qh, 1..=1, ()).ok(),
            font,
            screens: HashMap::new(),
            input: HashMap::new(),
            wallpaper: paint::background(),
            apps: Vec::new(),
            popup: None,
            error: None,
            exit_requested: false,
        })
    }

    pub fn bind_seat(&mut self, id: ObjectId, name: u32, qh: &QueueHandle<Wm>) {
        let seat = self.registry.bind(name, 5, qh, id.clone());
        self.input.insert(
            id,
            Input {
                seat,
                pointer: None,
                cursor: None,
                surface: None,
                location: (0, 0),
                pressed: None,
                keyboard: None,
                keymap: None,
            },
        );
    }

    pub fn remove_seat(&mut self, id: &ObjectId) {
        if self.popup.as_ref().is_some_and(|popup| &popup.seat == id) {
            self.close_menu();
        }
        if let Some(mut input) = self.input.remove(id) {
            input.release_pointer();
            input.release_keyboard();
            input.seat.release();
        }
    }

    pub fn remove_output(&mut self, id: &ObjectId) {
        if self.popup.as_ref().is_some_and(|popup| &popup.output == id) {
            self.close_menu();
        }
        if let Some(screen) = self.screens.remove(id) {
            screen.viewport.destroy();
            screen.background.destroy();
            screen.panel.destroy();
        }
    }

    pub fn is_exiting(&self) -> bool {
        self.exit_requested
    }

    pub fn is_menu_open(&self) -> bool {
        self.popup.is_some()
    }

    pub fn close_menu(&mut self) {
        if let Some(popup) = self.popup.take() {
            popup.layer.destroy();
        }
    }

    pub fn menu_focus(&self, seat: &ObjectId) -> Option<&RiverShellSurfaceV1> {
        self.popup
            .as_ref()
            .filter(|popup| &popup.seat == seat)
            .map(|popup| &popup.layer.role)
    }

    pub fn error(&mut self, error: io::Error) {
        eprintln!("desktop: {error}");
        self.error = Some(error.to_string());
        for screen in self.screens.values_mut() {
            screen.drawn_panel = None;
        }
    }

    pub fn control(
        &mut self,
        control: Control,
        seat: ObjectId,
        output: Option<ObjectId>,
        qh: &QueueHandle<Wm>,
    ) -> bool {
        match control {
            Control::Apps | Control::Exit => {
                let Some(output) = output else { return false };
                let kind = if control == Control::Apps {
                    MenuKind::Apps
                } else {
                    MenuKind::Exit
                };
                if self
                    .popup
                    .as_ref()
                    .is_some_and(|popup| popup.output == output && popup.kind == kind)
                {
                    self.close_menu();
                    return false;
                }
                self.close_menu();
                if kind == MenuKind::Apps {
                    self.apps = apps::catalog();
                }
                let layer = Layer::new(&self.compositor, &self.manager, qh, 2);
                self.popup = Some(Popup {
                    layer,
                    output,
                    seat,
                    kind,
                    query: String::new(),
                    results: (0..self.apps.len()).collect(),
                    selected: 0,
                    dirty: true,
                    size: (0, 0),
                });
            }
            Control::Cancel => self.close_menu(),
            Control::ConfirmExit => {
                if self.manager.version() >= 4
                    && self
                        .popup
                        .as_ref()
                        .is_some_and(|popup| popup.kind == MenuKind::Exit)
                {
                    self.exit_requested = true;
                    self.manager.exit_session();
                }
            }
            Control::Terminal | Control::Launch(_) => {
                let result = match control {
                    Control::Launch(index) => {
                        if !self.popup.as_ref().is_some_and(|popup| {
                            popup.kind == MenuKind::Apps && popup.results.contains(&index)
                        }) {
                            return false;
                        }
                        let Some(app) = self.apps.get(index) else {
                            return false;
                        };
                        app.launch()
                    }
                    _ => apps::terminal(),
                };
                self.close_menu();
                match result {
                    Ok(()) => {
                        if self.error.take().is_some() {
                            for screen in self.screens.values_mut() {
                                screen.drawn_panel = None;
                            }
                        }
                        return true;
                    }
                    Err(error) => self.error(error),
                }
            }
            Control::Previous | Control::Next => {
                if let Some(popup) = self.popup.as_mut() {
                    let step = popup.rows() as isize;
                    popup.advance(if control == Control::Previous {
                        -step
                    } else {
                        step
                    });
                }
            }
            Control::Project(_) | Control::Cycle => self.close_menu(),
        }
        false
    }

    pub fn render(
        &mut self,
        outputs: &[(ObjectId, Output)],
        state: &PanelState,
        fullscreen_outputs: &HashSet<&ObjectId>,
        qh: &QueueHandle<Wm>,
    ) -> io::Result<()> {
        for (id, output) in outputs {
            let (width, height) = output.dimensions;
            if width <= 0 || height <= 0 {
                continue;
            }
            let screen = self.screens.entry(id.clone()).or_insert_with(|| {
                let background = Layer::new(&self.compositor, &self.manager, qh, 1);
                let viewport = self.viewporter.get_viewport(&background.surface, qh, ());
                let panel = Layer::new(&self.compositor, &self.manager, qh, 2);
                Screen {
                    background,
                    viewport,
                    panel,
                    size: (0, 0),
                    drawn_panel: None,
                }
            });
            let (x, y) = output.position;
            screen.background.node.set_position(x, y);
            screen.panel.node.set_position(x, y);
            if fullscreen_outputs.contains(id) {
                screen.panel.node.place_bottom();
            } else {
                screen.panel.node.place_top();
            }
            screen.background.node.place_bottom();

            if screen.size != output.dimensions {
                screen.viewport.set_destination(width, height);
                screen.background.commit(&self.shm, &self.wallpaper, qh)?;
                screen.size = output.dimensions;
                screen.drawn_panel = None;
            }
            if screen.drawn_panel.as_ref() != Some(state) {
                let picture = draw_panel(
                    &self.font,
                    width,
                    self.manager.version() >= 4,
                    state,
                    self.error.as_deref(),
                );
                screen.panel.commit(&self.shm, &picture, qh)?;
                screen.drawn_panel = Some(state.clone());
            }
        }
        if let Some(popup) = &mut self.popup {
            if let Some((_, output)) = outputs.iter().find(|(id, _)| id == &popup.output) {
                let (width, height) = output.dimensions;
                let requested_height = if popup.kind == MenuKind::Exit {
                    148
                } else {
                    124 + popup.results.len().clamp(1, 9) as i32 * ROW
                };
                let size = (
                    (width - 20).clamp(1, 400),
                    (height - PANEL_HEIGHT - 16).clamp(1, requested_height),
                );
                let (x, y) = output.position;
                popup.layer.node.set_position(x + 10, y + PANEL_HEIGHT + 8);
                popup.layer.node.place_top();
                if popup.dirty || popup.size != size {
                    popup.size = size;
                    let picture = draw_popup(&self.font, &self.apps, popup);
                    popup.layer.commit(&self.shm, &picture, qh)?;
                    popup.dirty = false;
                }
            }
        }
        Ok(())
    }

    fn hit(&self, surface: &ObjectId, point: Point) -> Option<(Control, Option<ObjectId>)> {
        if let Some(popup) = self
            .popup
            .as_ref()
            .filter(|popup| &popup.layer.surface.id() == surface)
        {
            return popup
                .controls()
                .into_iter()
                .find(|(rect, _)| contains(*rect, point))
                .map(|(_, control)| (control, Some(popup.output.clone())));
        }
        for (id, screen) in &self.screens {
            if &screen.panel.surface.id() == surface {
                return panel_buttons(screen.size.0, self.manager.version() >= 4)
                    .into_iter()
                    .find(|(rect, _)| contains(*rect, point))
                    .map(|(_, control)| (control, Some(id.clone())))
                    .or_else(|| self.popup.as_ref().map(|_| (Control::Cancel, None)));
            }
        }
        self.popup.as_ref().map(|_| (Control::Cancel, None))
    }

    fn key(&mut self, id: &ObjectId, key: u32) -> Option<Control> {
        let (sym, character) = self.input.get(id)?.keymap.as_ref()?.key(key);
        let popup = self.popup.as_mut().filter(|popup| &popup.seat == id)?;
        match sym {
            keysyms::Escape => return Some(Control::Cancel),
            keysyms::Return | keysyms::KP_Enter => {
                return if popup.kind == MenuKind::Exit {
                    Some(if popup.selected == 1 {
                        Control::ConfirmExit
                    } else {
                        Control::Cancel
                    })
                } else {
                    popup
                        .results
                        .get(popup.selected)
                        .copied()
                        .map(Control::Launch)
                };
            }
            keysyms::Tab | keysyms::Left | keysyms::Right if popup.kind == MenuKind::Exit => {
                popup.selected ^= 1;
                popup.dirty = true;
            }
            _ if popup.kind == MenuKind::Exit => return None,
            keysyms::Up => popup.advance(-1),
            keysyms::Down => popup.advance(1),
            keysyms::Page_Up => popup.advance(-(popup.rows() as isize)),
            keysyms::Page_Down => popup.advance(popup.rows() as isize),
            keysyms::BackSpace => {
                popup.query.pop();
                popup.filter(&self.apps);
            }
            _ => {
                if let Some(character) = character.filter(|_| popup.query.chars().count() < 90) {
                    popup.query.push(character);
                    popup.filter(&self.apps);
                }
            }
        }
        self.manager.manage_dirty();
        None
    }

    fn queue_control(wm: &mut Wm, seat: &ObjectId, control: Control, output: Option<ObjectId>) {
        wm.pending_actions
            .push((seat.clone(), Action::Desktop(control, output)));
        wm.desktop.manager.manage_dirty();
    }
}

fn draw_panel(
    font: &Font,
    width: i32,
    can_exit: bool,
    state: &PanelState,
    error: Option<&str>,
) -> paint::Canvas {
    let mut image = paint::Canvas::new(width, PANEL_HEIGHT, 2, PANEL);
    image.rect((0, 47, width, 1), EDGE);
    let mut title_start = 130;
    for ((x, y, w, h), control) in panel_buttons(width, can_exit) {
        match control {
            Control::Apps => {
                image.rounded((x, y, w, h), 7, BUTTON);
                for (dx, dy) in [(0, 0), (5, 0), (0, 5), (5, 5)] {
                    image.rect((x + 10 + dx, y + 12 + dy, 3, 3), ACCENT);
                }
                image.text(font, "Apps", (x + 25, 30, x + w), 13.0, INK);
            }
            Control::Terminal => {
                image.rounded((x, y, w, h), 7, BUTTON);
                image.text(font, ">_", (x + 10, 30, x + w), 15.0, INK);
            }
            Control::Project(project) => {
                let selected = state.active == project;
                if selected || state.occupied[project] {
                    image.rounded((x, y, w, h), 7, if selected { ACCENT } else { BUTTON });
                }
                let color = if selected {
                    PANEL
                } else if state.occupied[project] {
                    INK
                } else {
                    MUTED
                };
                image.text(
                    font,
                    &(project + 1).to_string(),
                    (x + (w - 8) / 2, 29, x + w),
                    13.0,
                    color,
                );
                title_start = x + w + 20;
            }
            Control::Cycle => {
                image.rounded((x, y, w, h), 7, BUTTON);
                image.text(font, "Windows", (x + 10, 30, x + w), 13.0, INK);
                title_start = x + w + 14;
            }
            Control::Exit => image.text(font, "×", (x + 7, 31, x + w), 19.0, MUTED),
            _ => {}
        }
    }
    let title = error.unwrap_or(&state.title);
    image.text(
        font,
        title,
        (title_start, 30, width - 50),
        13.0,
        if error.is_some() { 0xffb5a7 } else { MUTED },
    );
    image
}

fn draw_popup(font: &Font, apps: &[apps::App], popup: &Popup) -> paint::Canvas {
    let (width, height) = popup.size;
    let mut image = paint::Canvas::new(width, height, 2, MENU);
    image.rect((0, 0, width, 2), ACCENT);
    if popup.kind == MenuKind::Exit {
        image.text(font, "End this session?", (16, 34, width - 16), 19.0, INK);
        image.text(
            font,
            "Open applications will close.",
            (16, 66, width - 16),
            14.0,
            MUTED,
        );
    } else {
        image.text(font, "Applications", (14, 31, width - 52), 18.0, INK);
        image.rounded((10, 42, width - 20, 28), 6, PANEL);
        let (text, color) = if popup.query.is_empty() {
            ("Search apps", MUTED)
        } else {
            (popup.query.as_str(), INK)
        };
        image.text(font, text, (19, 61, width - 16), 14.0, color);
        if popup.results.is_empty() {
            image.text(
                font,
                "No matching applications",
                (17, 105, width - 14),
                14.0,
                MUTED,
            );
        }
    }
    for ((x, y, w, h), control) in popup.controls() {
        let selected = matches!(control, Control::Launch(index) if popup.results.get(popup.selected) == Some(&index));
        let (text, background) = match control {
            Control::Launch(index) => (
                apps[index].name.as_str(),
                if selected { 0x345664 } else { BUTTON },
            ),
            Control::Cancel if popup.kind == MenuKind::Exit => (
                "Cancel",
                if popup.selected == 0 {
                    0x345664
                } else {
                    BUTTON
                },
            ),
            Control::Cancel => ("×", BUTTON),
            Control::ConfirmExit => (
                "End session",
                if popup.selected == 1 {
                    0x995562
                } else {
                    0x79414b
                },
            ),
            Control::Previous => ("Previous", BUTTON),
            Control::Next => ("Next", BUTTON),
            _ => continue,
        };
        image.rounded((x, y, w, h), 6, background);
        image.text(font, text, (x + 9, y + 20, x + w - 4), 14.0, INK);
    }
    image
}

impl Dispatch<wl_seat::WlSeat, ObjectId> for Wm {
    fn event(
        wm: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        id: &ObjectId,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        else {
            return;
        };
        let Some(input) = wm.desktop.input.get_mut(id) else {
            return;
        };
        if caps.contains(wl_seat::Capability::Pointer) {
            if input.pointer.is_none() {
                let pointer = seat.get_pointer(qh, id.clone());
                input.cursor = wm
                    .desktop
                    .cursor_manager
                    .as_ref()
                    .map(|manager| manager.get_pointer(&pointer, qh, ()));
                input.pointer = Some(pointer);
            }
        } else {
            input.release_pointer();
        }
        if caps.contains(wl_seat::Capability::Keyboard) {
            if input.keyboard.is_none() {
                input.keyboard = Some(seat.get_keyboard(qh, id.clone()));
            }
        } else {
            input.release_keyboard();
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ObjectId> for Wm {
    fn event(
        wm: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        id: &ObjectId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(input) = wm.desktop.input.get_mut(id) else {
            return;
        };
        match event {
            wl_pointer::Event::Enter {
                serial,
                surface,
                surface_x,
                surface_y,
            } => {
                input.surface = Some(surface.id());
                input.location = (surface_x as i32, surface_y as i32);
                if let Some(cursor) = &input.cursor {
                    cursor.set_shape(serial, wp_cursor_shape_device_v1::Shape::Default);
                }
            }
            wl_pointer::Event::Leave { .. } => {
                input.surface = None;
                input.pressed = None;
            }
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => input.location = (surface_x as i32, surface_y as i32),
            wl_pointer::Event::Button {
                button: 0x110,
                state: WEnum::Value(state),
                ..
            } => {
                let pressed = input.pressed.take();
                let location = input.location;
                let surface = input.surface.clone();
                let target = surface.and_then(|surface| wm.desktop.hit(&surface, location));
                if let Some((control, output)) = target {
                    if state == wl_pointer::ButtonState::Pressed {
                        wm.desktop.input.get_mut(id).unwrap().pressed = Some(control);
                    } else if pressed == Some(control.clone()) {
                        Desktop::queue_control(wm, id, control, output);
                    }
                }
            }
            wl_pointer::Event::Axis {
                axis: WEnum::Value(wl_pointer::Axis::VerticalScroll),
                value,
                ..
            } => {
                if let Some(popup) = wm.desktop.popup.as_mut().filter(|popup| {
                    popup.kind == MenuKind::Apps
                        && input.surface.as_ref() == Some(&popup.layer.surface.id())
                }) {
                    popup.advance(if value > 0.0 { 1 } else { -1 });
                    wm.desktop.manager.manage_dirty();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ObjectId> for Wm {
    fn event(
        wm: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        id: &ObjectId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(input) = wm.desktop.input.get_mut(id) else {
            return;
        };
        match event {
            wl_keyboard::Event::Keymap {
                format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1),
                fd,
                size,
            } => {
                input.keymap = KeyboardState::read(fd, size);
            }
            wl_keyboard::Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            } => {
                if let Some(keymap) = &input.keymap {
                    keymap.modifiers(mods_depressed, mods_latched, mods_locked, group);
                }
            }
            wl_keyboard::Event::Key {
                key,
                state: WEnum::Value(wl_keyboard::KeyState::Pressed),
                ..
            } => {
                if let Some(control) = wm.desktop.key(id, key) {
                    Desktop::queue_control(wm, id, control, None);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, ()> for Wm {
    fn event(
        _: &mut Self,
        buffer: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, wl_buffer::Event::Release) {
            buffer.destroy();
        }
    }
}

wayland_client::delegate_noop!(Wm: ignore wl_compositor::WlCompositor);
wayland_client::delegate_noop!(Wm: ignore wl_surface::WlSurface);
wayland_client::delegate_noop!(Wm: ignore wl_shm::WlShm);
wayland_client::delegate_noop!(Wm: ignore wl_shm_pool::WlShmPool);
wayland_client::delegate_noop!(Wm: ignore RiverShellSurfaceV1);
wayland_client::delegate_noop!(Wm: ignore wp_viewporter::WpViewporter);
wayland_client::delegate_noop!(Wm: ignore wp_viewport::WpViewport);
wayland_client::delegate_noop!(Wm: ignore wp_cursor_shape_manager_v1::WpCursorShapeManagerV1);
wayland_client::delegate_noop!(Wm: ignore wp_cursor_shape_device_v1::WpCursorShapeDeviceV1);
