use crate::{
    apps,
    locale::text as tr,
    paint,
    protocol::window_management,
    quick::{Kind, Operation, Quick, Status},
    Action, Output, Point, SessionAction, Wm, PROJECT_COUNT,
};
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
    globals::{GlobalList, GlobalListContents},
    protocol::{
        wl_buffer, wl_compositor, wl_keyboard, wl_output, wl_pointer, wl_registry, wl_seat, wl_shm,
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
const QUICK_WIDTH: i32 = 128;
const QUICK_MIN_WIDTH: i32 = 300;
const TOUCHPAD_PROJECT_STEP: f64 = 24.0;

#[derive(Clone, PartialEq, Eq)]
pub enum Control {
    Apps,
    Terminal,
    Cycle,
    Project(usize),
    SessionMenu(usize),
    SessionCommand(usize, SessionAction),
    Exit,
    Cancel,
    ConfirmExit,
    Launch(usize),
    Previous,
    Next,
    Quick(Kind),
    Setting(Operation),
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
    let quick_right = if can_exit { 42 } else { 8 };
    let right = quick_right
        + if width >= QUICK_MIN_WIDTH {
            QUICK_WIDTH
        } else {
            0
        };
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
    if width >= QUICK_MIN_WIDTH {
        let mut x = width - right;
        for kind in Kind::ALL {
            let button_width = if kind == Kind::Audio { 55 } else { 30 };
            buttons.push(((x, 7, button_width, 34), Control::Quick(kind)));
            x += button_width + 4;
        }
    }
    if can_exit && width >= 180 {
        buttons.push(((width - 38, 7, 28, 34), Control::Exit));
    }
    buttons
}

fn over_projects(width: i32, can_exit: bool, x: i32) -> bool {
    let mut projects =
        panel_buttons(width, can_exit)
            .into_iter()
            .filter_map(|((left, _, width, _), control)| {
                matches!(control, Control::Project(_)).then_some((left, left + width))
            });
    projects.next().is_some_and(|(left, right)| {
        x >= left && x < projects.next_back().map_or(right, |(_, right)| right)
    })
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
        let fd = rustix::fs::memfd_create("kawarawm-surface", rustix::fs::MemfdFlags::CLOEXEC)?;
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
    drawn_status: Option<Status>,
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
    project_scroll: ProjectScroll,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    keymap: Option<KeyboardState>,
}

#[derive(Default)]
struct ProjectScroll {
    distance: f64,
    wheel: Option<i32>,
    wheel_remainder: i32,
    distance_remainder: f64,
    stopped: bool,
}

impl ProjectScroll {
    fn has_event(&self) -> bool {
        self.distance != 0.0 || self.wheel.is_some() || self.stopped
    }

    fn add_wheel(&mut self, units: i32) {
        self.wheel = Some(self.wheel.unwrap_or(0).saturating_add(units));
    }

    fn frame(&mut self, over_projects: bool) -> i32 {
        if !over_projects {
            *self = Self::default();
            return 0;
        }
        let distance = std::mem::take(&mut self.distance);
        let steps = if let Some(units) = self.wheel.take() {
            self.distance_remainder = 0.0;
            let total = self.wheel_remainder.saturating_add(units);
            self.wheel_remainder = total % 120;
            total / 120
        } else if distance != 0.0 {
            self.wheel_remainder = 0;
            let total = self.distance_remainder + distance;
            self.distance_remainder = total % TOUCHPAD_PROJECT_STEP;
            (total / TOUCHPAD_PROJECT_STEP) as i32
        } else {
            0
        };
        if std::mem::take(&mut self.stopped) {
            self.distance_remainder = 0.0;
        }
        steps
    }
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
        self.project_scroll = ProjectScroll::default();
    }

    fn release_keyboard(&mut self) {
        if let Some(keyboard) = self.keyboard.take() {
            keyboard.release();
        }
        self.keymap = None;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuKind {
    Apps,
    Exit,
    Quick(Kind),
    Session(usize),
}

const SESSION_ACTIONS: [(SessionAction, (&str, &str)); 3] = [
    (SessionAction::Save, ("Save layout", "配置を保存")),
    (
        SessionAction::Restore,
        ("Restore saved project", "保存したプロジェクトを復元"),
    ),
    (
        SessionAction::Close,
        ("Save and close windows", "保存してウィンドウを閉じる"),
    ),
];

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
    volume_preview: Option<u8>,
}

impl Popup {
    fn rows(&self) -> usize {
        ((self.size.1 - 124) / ROW).clamp(1, 9) as usize
    }

    fn page(&self, len: usize) -> (usize, usize) {
        let rows = self.rows();
        let first = self.selected.min(len.saturating_sub(1)) / rows * rows;
        (first, rows)
    }

    fn controls(&self, quick: &Quick) -> Vec<(Rect, Control)> {
        let (width, height) = self.size;
        if let MenuKind::Session(project) = self.kind {
            let mut controls = vec![((width - 44, 10, 32, 30), Control::Cancel)];
            controls.extend(
                SESSION_ACTIONS
                    .iter()
                    .enumerate()
                    .map(|(row, (action, _))| {
                        (
                            (10, 50 + row as i32 * ROW, width - 20, ROW - 2),
                            Control::SessionCommand(project, *action),
                        )
                    }),
            );
            return controls;
        }
        if self.kind == MenuKind::Exit {
            return vec![
                ((14, height - 48, (width - 42) / 2, 34), Control::Cancel),
                (
                    (width / 2 + 7, height - 48, (width - 42) / 2, 34),
                    Control::ConfirmExit,
                ),
            ];
        }

        let (first, rows) = self.page(self.len(quick));
        let mut controls = vec![((width - 44, 10, 32, 30), Control::Cancel)];
        let range = first..(first + rows).min(self.len(quick));
        for (row, index) in range.enumerate() {
            let control = match self.kind {
                MenuKind::Quick(kind) => Control::Setting(quick.entries(kind)[index].1.clone()),
                _ => Control::Launch(self.results[index]),
            };
            controls.push(((10, 76 + row as i32 * ROW, width - 20, ROW - 2), control));
        }
        if first > 0 {
            controls.push(((10, height - 40, 92, 30), Control::Previous));
        }
        if first + rows < self.len(quick) {
            controls.push(((width - 102, height - 40, 92, 30), Control::Next));
        }
        controls
    }

    fn len(&self, quick: &Quick) -> usize {
        match self.kind {
            MenuKind::Quick(kind) => quick.entries(kind).len(),
            MenuKind::Session(_) => SESSION_ACTIONS.len(),
            _ => self.results.len(),
        }
    }

    fn advance(&mut self, delta: isize, quick: &Quick) {
        self.selected = self
            .selected
            .saturating_add_signed(delta)
            .min(self.len(quick).saturating_sub(1));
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
    font: paint::Fonts,
    screens: HashMap<ObjectId, Screen>,
    input: HashMap<ObjectId, Input>,
    wallpaper: paint::Canvas,
    apps: Vec<apps::App>,
    popup: Option<Popup>,
    quick: Quick,
    error: Option<String>,
    notice: Option<String>,
    exit_requested: bool,
}

impl Desktop {
    pub fn new(
        globals: &GlobalList,
        manager: RiverWindowManagerV1,
        qh: &QueueHandle<Wm>,
        connection: Connection,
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
            quick: Quick::new(connection, qh.clone()),
            error: None,
            notice: None,
            exit_requested: false,
        })
    }

    pub fn bind_seat(&mut self, id: ObjectId, name: u32, qh: &QueueHandle<Wm>) {
        let version = self
            .registry
            .data::<GlobalListContents>()
            .and_then(|contents| {
                contents.with_list(|globals| {
                    globals
                        .iter()
                        .find(|global| global.name == name)
                        .map(|global| global.version)
                })
            })
            .unwrap_or(5)
            .min(8);
        let seat = self.registry.bind(name, version, qh, id.clone());
        self.input.insert(
            id,
            Input {
                seat,
                pointer: None,
                cursor: None,
                surface: None,
                location: (0, 0),
                pressed: None,
                project_scroll: ProjectScroll::default(),
                keyboard: None,
                keymap: None,
            },
        );
    }

    pub fn bind_output(
        &self,
        id: ObjectId,
        name: u32,
        qh: &QueueHandle<Wm>,
    ) -> Option<wl_output::WlOutput> {
        let supports_name = self
            .registry
            .data::<GlobalListContents>()?
            .with_list(|globals| {
                globals.iter().any(|global| {
                    global.name == name && global.interface == "wl_output" && global.version >= 4
                })
            });
        supports_name.then(|| self.registry.bind(name, 4, qh, id))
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
            if matches!(popup.kind, MenuKind::Quick(_)) {
                self.quick.watch(None);
            }
            popup.layer.destroy();
        }
    }

    pub fn update_quick_settings(&mut self) {
        if !self.quick.update() {
            return;
        }
        if let Some(popup) = &mut self.popup {
            if matches!(popup.kind, MenuKind::Quick(_)) {
                popup.selected = popup.selected.min(popup.len(&self.quick).saturating_sub(1));
                popup.dirty = true;
            }
        }
        self.manager.manage_dirty();
    }

    pub fn menu_focus(&self, seat: &ObjectId) -> Option<&RiverShellSurfaceV1> {
        self.popup
            .as_ref()
            .filter(|popup| &popup.seat == seat)
            .map(|popup| &popup.layer.role)
    }

    pub fn error(&mut self, error: io::Error) {
        eprintln!("desktop: {error}");
        self.notice = None;
        self.error = Some(error.to_string());
        self.invalidate_panel();
    }

    pub fn notice(&mut self, text: String) {
        self.error = None;
        self.notice = Some(text);
        self.invalidate_panel();
    }

    pub fn clear_notice(&mut self) {
        if self.notice.take().is_some() {
            self.invalidate_panel();
        }
    }

    fn invalidate_panel(&mut self) {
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
            Control::Apps | Control::Exit | Control::Quick(_) | Control::SessionMenu(_) => {
                let Some(output) = output else { return false };
                let kind = match control {
                    Control::Apps => MenuKind::Apps,
                    Control::Quick(kind) => MenuKind::Quick(kind),
                    Control::SessionMenu(project) => MenuKind::Session(project),
                    _ => MenuKind::Exit,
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
                if let MenuKind::Quick(kind) = kind {
                    self.quick.watch(Some(kind));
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
                    volume_preview: None,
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
                    popup.advance(
                        if control == Control::Previous {
                            -step
                        } else {
                            step
                        },
                        &self.quick,
                    );
                }
            }
            Control::Setting(operation) => {
                if let Some(popup) = &mut self.popup {
                    if let MenuKind::Quick(kind) = popup.kind {
                        if self.quick.apply(kind, operation) {
                            self.close_menu();
                            return true;
                        }
                        popup.dirty = true;
                    }
                }
            }
            Control::Project(_) | Control::Cycle | Control::SessionCommand(_, _) => {
                self.close_menu()
            }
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
                    drawn_status: None,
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
            if screen.drawn_panel.as_ref() != Some(state)
                || screen.drawn_status.as_ref() != Some(&self.quick.status)
            {
                let picture = draw_panel(
                    &self.font,
                    width,
                    self.manager.version() >= 4,
                    state,
                    self.error.as_deref(),
                    self.notice.as_deref(),
                    &self.quick.status,
                );
                screen.panel.commit(&self.shm, &picture, qh)?;
                screen.drawn_panel = Some(state.clone());
                screen.drawn_status = Some(self.quick.status.clone());
            }
        }
        if let Some(popup) = &mut self.popup {
            if let Some((_, output)) = outputs.iter().find(|(id, _)| id == &popup.output) {
                let (width, height) = output.dimensions;
                let requested_height = match popup.kind {
                    MenuKind::Exit => 148,
                    MenuKind::Session(_) => 50 + 3 * ROW + 8,
                    _ => 124 + popup.len(&self.quick).clamp(1, 9) as i32 * ROW,
                };
                let max_width = if matches!(popup.kind, MenuKind::Session(_)) {
                    280
                } else {
                    400
                };
                let size = (
                    (width - 20).clamp(1, max_width),
                    (height - PANEL_HEIGHT - 16).clamp(1, requested_height),
                );
                let (x, y) = output.position;
                let left = match popup.kind {
                    MenuKind::Quick(_) => x + (width - size.0 - 10).max(0),
                    MenuKind::Session(project) => {
                        let anchor = panel_buttons(width, self.manager.version() >= 4)
                            .into_iter()
                            .find_map(|((left, _, _, _), control)| {
                                (control == Control::Project(project)).then_some(left)
                            });
                        x + anchor.unwrap_or(10).min((width - size.0 - 10).max(0))
                    }
                    _ => x + 10,
                };
                popup.layer.node.set_position(left, y + PANEL_HEIGHT + 8);
                popup.layer.node.place_top();
                if popup.dirty || popup.size != size {
                    popup.size = size;
                    let picture = draw_popup(&self.font, &self.apps, popup, &self.quick);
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
                .controls(&self.quick)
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
        if let MenuKind::Session(project) = popup.kind {
            match sym {
                keysyms::Escape => return Some(Control::Cancel),
                keysyms::Return | keysyms::KP_Enter => {
                    return Some(Control::SessionCommand(
                        project,
                        SESSION_ACTIONS[popup.selected].0,
                    ));
                }
                keysyms::Up | keysyms::ISO_Left_Tab => popup.advance(-1, &self.quick),
                keysyms::Down | keysyms::Tab => popup.advance(1, &self.quick),
                _ => return None,
            }
            self.manager.manage_dirty();
            return None;
        }
        match sym {
            keysyms::Escape => return Some(Control::Cancel),
            _ if matches!(popup.kind, MenuKind::Quick(_)) => {
                let MenuKind::Quick(kind) = popup.kind else {
                    unreachable!()
                };
                let selected = self
                    .quick
                    .entries(kind)
                    .get(popup.selected)
                    .map(|(_, action)| action);
                match sym {
                    keysyms::Return | keysyms::KP_Enter => {
                        return selected
                            .filter(|action| **action != Operation::VolumeSlider)
                            .cloned()
                            .map(Control::Setting);
                    }
                    keysyms::Left | keysyms::Right
                        if selected == Some(&Operation::VolumeSlider) =>
                    {
                        let (volume, _) = self.quick.status.audio?;
                        let delta = if sym == keysyms::Left { -5 } else { 5 };
                        return Some(Control::Setting(Operation::SetVolume(
                            (i16::from(volume) + delta).clamp(0, 100) as u8,
                        )));
                    }
                    keysyms::Up | keysyms::ISO_Left_Tab => popup.advance(-1, &self.quick),
                    keysyms::Down | keysyms::Tab => popup.advance(1, &self.quick),
                    keysyms::Page_Up => popup.advance(-(popup.rows() as isize), &self.quick),
                    keysyms::Page_Down => popup.advance(popup.rows() as isize, &self.quick),
                    _ => return None,
                }
            }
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
            keysyms::Up => popup.advance(-1, &self.quick),
            keysyms::Down => popup.advance(1, &self.quick),
            keysyms::Page_Up => popup.advance(-(popup.rows() as isize), &self.quick),
            keysyms::Page_Down => popup.advance(popup.rows() as isize, &self.quick),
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
    font: &paint::Fonts,
    width: i32,
    can_exit: bool,
    state: &PanelState,
    error: Option<&str>,
    notice: Option<&str>,
    status: &Status,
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
                image.text(font, tr("Apps", "アプリ"), (x + 23, 30, x + w), 13.0, INK);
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
                image.text(
                    font,
                    tr("Windows", "ウィンドウ"),
                    (x + 7, 30, x + w),
                    13.0,
                    INK,
                );
                title_start = x + w + 14;
            }
            Control::Exit => image.text(font, "×", (x + 7, 31, x + w), 19.0, MUTED),
            Control::Quick(kind) => draw_indicator(&mut image, font, x, y, kind, status),
            _ => {}
        }
    }
    let title = error.or(notice).unwrap_or(&state.title);
    image.text(
        font,
        title,
        (
            title_start,
            30,
            width
                - if width >= QUICK_MIN_WIDTH {
                    QUICK_WIDTH + 49
                } else {
                    50
                },
        ),
        13.0,
        if error.is_some() {
            0xffb5a7
        } else if notice.is_some() {
            ACCENT
        } else {
            MUTED
        },
    );
    image
}

fn draw_indicator(
    image: &mut paint::Canvas,
    font: &paint::Fonts,
    x: i32,
    y: i32,
    kind: Kind,
    status: &Status,
) {
    let left = x + 7;
    let top = y + 9;
    match kind {
        Kind::Wifi => {
            let color = if status.wifi_connected {
                ACCENT
            } else if status.wifi == Some(true) {
                INK
            } else {
                MUTED
            };
            image.rounded((left, top + 1, 16, 3), 1, color);
            image.rounded((left + 3, top + 6, 10, 3), 1, color);
            image.rounded((left + 6, top + 11, 4, 4), 2, color);
        }
        Kind::Bluetooth => {
            let color = if status.bluetooth_connected {
                ACCENT
            } else if status.bluetooth == Some(true) {
                INK
            } else {
                MUTED
            };
            image.rect((left + 7, top, 2, 16), color);
            for offset in 0..5 {
                image.rect((left + 7 + offset, top + offset, 2, 2), color);
                image.rect((left + 11 - offset, top + 4 + offset, 2, 2), color);
                image.rect((left + 7 + offset, top + 7 + offset, 2, 2), color);
                image.rect((left + 11 - offset, top + 11 + offset, 2, 2), color);
                image.rect((left + 3 + offset, top + 4 + offset, 2, 2), color);
                image.rect((left + 3 + offset, top + 12 - offset, 2, 2), color);
            }
        }
        Kind::Audio => {
            let (volume, muted) = status
                .audio
                .map_or((String::from("–"), true), |(value, muted)| {
                    (format!("{value}%"), muted)
                });
            let color = if muted { MUTED } else { INK };
            image.rect((left, top + 5, 4, 7), color);
            for offset in 0..5 {
                image.rect(
                    (left + 3 + offset, top + 5 - offset, 1, 7 + 2 * offset),
                    color,
                );
            }
            if !muted {
                image.rounded((left + 10, top + 5, 2, 7), 1, color);
                image.rounded((left + 13, top + 2, 2, 13), 1, color);
            }
            image.text(font, &volume, (left + 18, y + 22, x + 55), 11.0, color);
        }
    }
}

fn volume_track(width: i32) -> (i32, i32) {
    (22, (width - 94).max(1))
}

fn volume_at(width: i32, x: i32) -> u8 {
    let (left, track) = volume_track(width);
    ((x - left).clamp(0, track) * 100 / track) as u8
}

fn draw_popup(
    font: &paint::Fonts,
    apps: &[apps::App],
    popup: &Popup,
    quick: &Quick,
) -> paint::Canvas {
    let (width, height) = popup.size;
    let mut image = paint::Canvas::new(width, height, 2, MENU);
    image.rect((0, 0, width, 2), ACCENT);
    if popup.kind == MenuKind::Exit {
        image.text(
            font,
            tr("End this session?", "セッションを終了しますか？"),
            (16, 34, width - 16),
            19.0,
            INK,
        );
        image.text(
            font,
            tr(
                "Open applications will close.",
                "開いているアプリが閉じます。",
            ),
            (16, 66, width - 16),
            14.0,
            MUTED,
        );
    } else if let MenuKind::Quick(kind) = popup.kind {
        image.text(font, kind.title(), (16, 32, width - 52), 19.0, INK);
        image.text(font, quick.message(kind), (16, 58, width - 16), 13.0, MUTED);
    } else if let MenuKind::Session(project) = popup.kind {
        image.text(
            font,
            &format!("{} {}", tr("Project", "プロジェクト"), project + 1),
            (16, 32, width - 52),
            19.0,
            INK,
        );
    } else {
        image.text(
            font,
            tr("Applications", "アプリケーション"),
            (14, 31, width - 52),
            18.0,
            INK,
        );
        image.rounded((10, 42, width - 20, 28), 6, PANEL);
        let (text, color) = if popup.query.is_empty() {
            (tr("Search apps", "アプリを検索"), MUTED)
        } else {
            (popup.query.as_str(), INK)
        };
        image.text(font, text, (19, 61, width - 16), 14.0, color);
        if popup.results.is_empty() {
            image.text(
                font,
                tr("No matching applications", "一致するアプリがありません"),
                (17, 105, width - 14),
                14.0,
                MUTED,
            );
        }
    }
    for ((x, y, w, h), control) in popup.controls(quick) {
        let selected = matches!(control, Control::Launch(index) if popup.results.get(popup.selected) == Some(&index));
        let (text, background) = match control {
            Control::SessionCommand(_, action) => {
                let (index, (_, text)) = SESSION_ACTIONS
                    .iter()
                    .enumerate()
                    .find(|(_, (known, _))| action == *known)
                    .unwrap();
                (
                    tr(text.0, text.1),
                    if popup.selected == index {
                        0x345664
                    } else {
                        BUTTON
                    },
                )
            }
            Control::Setting(ref operation) => {
                let MenuKind::Quick(kind) = popup.kind else {
                    continue;
                };
                let Some((label, _)) = quick
                    .entries(kind)
                    .iter()
                    .find(|(_, item)| item == operation)
                else {
                    continue;
                };
                let selected = quick
                    .entries(kind)
                    .get(popup.selected)
                    .is_some_and(|(_, item)| item == operation);
                let background = if selected { 0x345664 } else { BUTTON };
                if *operation == Operation::VolumeSlider {
                    let volume = popup
                        .volume_preview
                        .or_else(|| quick.status.audio.map(|(value, _)| value))
                        .unwrap_or(0);
                    let (left, track) = volume_track(width);
                    let filled = track * i32::from(volume.min(100)) / 100;
                    image.rounded((x, y, w, h), 6, background);
                    image.rounded((left, y + 14, track, 4), 2, EDGE);
                    image.rounded((left, y + 14, filled, 4), 2, ACCENT);
                    image.rounded((left + filled - 5, y + 11, 10, 10), 5, ACCENT);
                    image.text(
                        font,
                        &format!("{volume}%"),
                        (left + track + 12, y + 21, x + w - 4),
                        13.0,
                        INK,
                    );
                    continue;
                }
                (label.as_str(), background)
            }
            Control::Launch(index) => (
                apps[index].name.as_str(),
                if selected { 0x345664 } else { BUTTON },
            ),
            Control::Cancel if popup.kind == MenuKind::Exit => (
                tr("Cancel", "キャンセル"),
                if popup.selected == 0 {
                    0x345664
                } else {
                    BUTTON
                },
            ),
            Control::Cancel => ("×", BUTTON),
            Control::ConfirmExit => (
                tr("End session", "終了する"),
                if popup.selected == 1 {
                    0x995562
                } else {
                    0x79414b
                },
            ),
            Control::Previous => (tr("Previous", "前へ"), BUTTON),
            Control::Next => (tr("Next", "次へ"), BUTTON),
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
                input.project_scroll = ProjectScroll::default();
                if let Some(popup) = wm.desktop.popup.as_mut().filter(|popup| &popup.seat == id) {
                    if popup.volume_preview.take().is_some() {
                        popup.dirty = true;
                        wm.desktop.manager.manage_dirty();
                    }
                }
            }
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                input.location = (surface_x as i32, surface_y as i32);
                if input.pressed == Some(Control::Setting(Operation::VolumeSlider)) {
                    if let Some(popup) = wm.desktop.popup.as_mut().filter(|popup| &popup.seat == id)
                    {
                        let preview = Some(volume_at(popup.size.0, input.location.0));
                        if popup.volume_preview != preview {
                            popup.volume_preview = preview;
                            popup.dirty = true;
                            wm.desktop.manager.manage_dirty();
                        }
                    }
                }
            }
            wl_pointer::Event::Button {
                button,
                state: WEnum::Value(state),
                ..
            } if matches!(button, 0x110 | 0x111) => {
                let pressed = input.pressed.take();
                let location = input.location;
                let surface = input.surface.clone();
                if button == 0x110
                    && state == wl_pointer::ButtonState::Released
                    && pressed == Some(Control::Setting(Operation::VolumeSlider))
                {
                    if let Some(popup) = wm.desktop.popup.as_mut().filter(|popup| {
                        &popup.seat == id
                            && popup.kind == MenuKind::Quick(Kind::Audio)
                            && surface.as_ref() == Some(&popup.layer.surface.id())
                    }) {
                        let volume = volume_at(popup.size.0, location.0);
                        let output = popup.output.clone();
                        popup.volume_preview = None;
                        Desktop::queue_control(
                            wm,
                            id,
                            Control::Setting(Operation::SetVolume(volume)),
                            Some(output),
                        );
                    }
                    return;
                }
                let target = surface
                    .and_then(|surface| wm.desktop.hit(&surface, location))
                    .and_then(|(control, output)| match (button, control) {
                        (0x111, Control::Project(project)) => {
                            Some((Control::SessionMenu(project), output))
                        }
                        (0x110, control) => Some((control, output)),
                        _ => None,
                    });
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
                    popup.kind != MenuKind::Exit
                        && input.surface.as_ref() == Some(&popup.layer.surface.id())
                }) {
                    popup.advance(if value > 0.0 { 1 } else { -1 }, &wm.desktop.quick);
                    wm.desktop.manager.manage_dirty();
                } else {
                    input.project_scroll.distance += value;
                }
            }
            wl_pointer::Event::AxisDiscrete {
                axis: WEnum::Value(wl_pointer::Axis::VerticalScroll),
                discrete,
            } => input.project_scroll.add_wheel(discrete.saturating_mul(120)),
            wl_pointer::Event::AxisValue120 {
                axis: WEnum::Value(wl_pointer::Axis::VerticalScroll),
                value120,
            } => input.project_scroll.add_wheel(value120),
            wl_pointer::Event::AxisStop {
                axis: WEnum::Value(wl_pointer::Axis::VerticalScroll),
                ..
            } => input.project_scroll.stopped = true,
            wl_pointer::Event::Frame => {
                if !input.project_scroll.has_event() {
                    return;
                }
                let can_exit = wm.desktop.manager.version() >= 4;
                let over_projects = wm.desktop.screens.values().any(|screen| {
                    input.surface.as_ref() == Some(&screen.panel.surface.id())
                        && over_projects(screen.size.0, can_exit, input.location.0)
                });
                let steps = input.project_scroll.frame(over_projects);
                if steps != 0 {
                    wm.pending_actions
                        .push((id.clone(), Action::StepProject(steps)));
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

#[cfg(test)]
mod tests {
    use super::ProjectScroll;

    #[test]
    fn wheel_distance_and_detents_in_the_same_frame_count_once() {
        let mut scroll = ProjectScroll::default();
        for _ in 0..2 {
            scroll.distance = 18.0;
            scroll.add_wheel(40);
            assert_eq!(scroll.frame(true), 0);
        }
        scroll.distance = 18.0;
        scroll.add_wheel(40);
        assert_eq!(scroll.frame(true), 1);
        scroll.distance = -12.0;
        scroll.add_wheel(-240);
        assert_eq!(scroll.frame(true), -2);
    }

    #[test]
    fn smooth_scroll_accumulates_and_resets_when_leaving_or_stopping() {
        let mut scroll = ProjectScroll {
            distance: 20.0,
            ..ProjectScroll::default()
        };
        assert_eq!(scroll.frame(true), 0);
        scroll.distance = 8.0;
        assert_eq!(scroll.frame(true), 1);
        scroll.distance = 20.0;
        assert_eq!(scroll.frame(false), 0);
        scroll.distance = 20.0;
        assert_eq!(scroll.frame(true), 0);
        scroll.stopped = true;
        assert_eq!(scroll.frame(true), 0);
        scroll.distance = 6.0;
        assert_eq!(scroll.frame(true), 0);
    }
}
