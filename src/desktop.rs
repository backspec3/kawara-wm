use crate::{
    apps,
    clock::{relative, LocalTime},
    config::{Theme, WallpaperMode},
    image::Rgba,
    locale::tr,
    notify::{Notification, Notifications, Urgency},
    paint,
    power::Battery,
    protocol::window_management,
    quick::{Kind, Operation, Quick, Status},
    settings,
    tiling::LayoutKind,
    tray, Action, Output, Point, PowerAction, SessionAction, Wm, PROJECT_COUNT,
};
use std::{
    collections::{HashMap, HashSet},
    error::Error,
    fs::File,
    io::{self, Write},
    os::fd::{AsFd, OwnedFd},
    os::unix::fs::FileExt,
    path::PathBuf,
    ptr::NonNull,
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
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

/// Colors of the panel, menus, notifications and toasts.
pub struct Palette {
    /// Body text.
    pub ink: u32,
    /// Secondary text, outlines of panel symbols, disabled rows.
    pub muted: u32,
    /// The active project, sliders, switches and unread markers.
    pub accent: u32,
    /// Text and symbols drawn on `accent`.
    pub on_accent: u32,
    /// The panel and fields inside menus.
    pub panel: u32,
    /// Separators and empty tracks.
    pub edge: u32,
    pub button: u32,
    pub selected: u32,
    pub menu: u32,
    pub danger: u32,
    pub danger_selected: u32,
    /// Urgent projects, critical notifications and a low battery.
    pub warning: u32,
    /// The marker for night light on the clock.
    pub night_light: u32,
    /// Around a wallpaper that does not cover the display.
    pub backdrop: u32,
}

const DARK: Palette = Palette {
    ink: 0xf3f6fa,
    muted: 0xaab9c9,
    accent: 0x8ce4d5,
    on_accent: 0x141f2d,
    panel: 0x141f2d,
    edge: 0x314254,
    button: 0x26374a,
    selected: 0x345664,
    menu: 0x1b2939,
    danger: 0x79414b,
    danger_selected: 0x995562,
    warning: 0xffb5a7,
    night_light: 0xf0c27a,
    backdrop: 0x101927,
};

const LIGHT: Palette = Palette {
    ink: 0x1b2633,
    muted: 0x4c5b6b,
    accent: 0x17806f,
    on_accent: 0xffffff,
    panel: 0xd8dde3,
    edge: 0xb3bcc7,
    button: 0xc7ced7,
    selected: 0xa9cfc8,
    menu: 0xe1e5ea,
    danger: 0xe2bfc5,
    danger_selected: 0xd5a3ac,
    warning: 0xb43c30,
    night_light: 0xa86d0e,
    backdrop: 0x9eaab7,
};

static LIGHT_THEME: AtomicBool = AtomicBool::new(false);

fn palette() -> &'static Palette {
    if LIGHT_THEME.load(Ordering::Relaxed) {
        &LIGHT
    } else {
        &DARK
    }
}
const ROW: i32 = 34;
const QUICK_MIN_WIDTH: i32 = 334;
const TOUCHPAD_PROJECT_STEP: f64 = 24.0;
const TOAST_WIDTH: i32 = 340;
/// Launcher icons: 22 logical pixels at the panel's scale of two.
const APP_ICON_PIXELS: u32 = 44;
const BTN_LEFT: u32 = 0x110;

/// The launcher's search field, in menu coordinates.
const fn search_field(width: i32) -> (i32, i32, i32, i32) {
    (10, 42, width - 20, 28)
}
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Control {
    Apps,
    Terminal,
    Project(usize),
    SessionMenu(usize),
    SessionCommand(usize, SessionAction),
    Power,
    AskPower(PowerAction),
    /// Panel button or menu row: start game mode (after a confirmation) or end it.
    GameMode,
    AndroidMode,
    AndroidMenu,
    OpenAndroidWindow,
    AskGameMode,
    StartGameMode,
    RunPower(PowerAction),
    Cancel,
    /// The launcher's search field: asks for keyboard focus on the menu.
    FocusSearch,
    Launch(usize),
    LaunchElsewhere(usize),
    Previous,
    Next,
    Quick(Kind),
    Setting(Operation),
    Task(ObjectId),
    TaskMenu(ObjectId),
    TaskCommand(ObjectId, TaskAction),
    TaskClose(ObjectId),
    Layout,
    KeyboardLayout,
    Clock,
    Notifications,
    NotificationAction(u32, String),
    NotificationClose(u32),
    HistoryRemove(u32),
    ClearNotifications,
    ToggleDnd,
    ToggleNightLight,
    Settings(settings::Page),
    BackgroundMenu(Point),
    EditConfig,
    Clipboard,
    ClipboardPick(usize),
    ClipboardClear,
    Tray(usize),
    TrayActivate {
        key: String,
        x: i32,
        y: i32,
    },
    TraySecondary {
        key: String,
        x: i32,
        y: i32,
    },
    TrayMenu {
        key: String,
    },
    TrayMenuItem {
        key: String,
        id: i32,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TaskAction {
    Maximize,
    Float,
    ChooseProject,
    Move(usize),
    Back,
    Close,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Task {
    pub id: ObjectId,
    pub label: String,
    pub focused: bool,
    pub maximized: bool,
    pub floating: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct PanelState {
    pub active: usize,
    pub occupied: [bool; PROJECT_COUNT],
    pub urgent: [bool; PROJECT_COUNT],
    pub layout: LayoutKind,
    pub tasks: Vec<Task>,
    pub clock: String,
    pub battery: Option<Battery>,
    pub keyboard_layout: Option<String>,
    pub unread: usize,
    pub dnd: bool,
    pub night_light: bool,
    pub game_mode: bool,
    pub android_mode: Option<crate::android::MenuMode>,
}

type Rect = (i32, i32, i32, i32);

fn contains((x, y, w, h): Rect, (px, py): Point) -> bool {
    px >= x && py >= y && px < x + w && py < y + h
}

fn panel_buttons(
    width: i32,
    can_exit: bool,
    state: &PanelState,
    tray: usize,
) -> Vec<(Rect, Control)> {
    let mut buttons = vec![
        ((10, 7, 63, 34), Control::Apps),
        ((80, 7, 38, 34), Control::Terminal),
    ];
    let mut right = width - 8;
    let mut take = |w: i32, control: Control, buttons: &mut Vec<(Rect, Control)>| {
        right -= w;
        buttons.push(((right, 7, w, 34), control));
        right -= 4;
    };
    if can_exit && width >= 180 {
        take(30, Control::Power, &mut buttons);
    }
    if width >= 220 {
        take(30, Control::Settings(settings::Page::Current), &mut buttons);
    }
    if width >= 520 {
        take(126, Control::Clock, &mut buttons);
    }
    if state.battery.is_some() && width >= 600 {
        take(66, Control::Power, &mut buttons);
    }
    if width >= QUICK_MIN_WIDTH {
        for kind in Kind::ALL.into_iter().rev() {
            take(
                if kind == Kind::Audio { 55 } else { 30 },
                Control::Quick(kind),
                &mut buttons,
            );
        }
    }
    if state.keyboard_layout.is_some() && width >= 640 {
        take(36, Control::KeyboardLayout, &mut buttons);
    }
    if width >= 800 {
        for index in (0..tray).rev() {
            take(26, Control::Tray(index), &mut buttons);
        }
    }
    let right = right - 6;
    let android_width = if state.android_mode.is_some() { 34 } else { 0 };
    let mode_width = 34 + android_width;
    let step = ((right - 130 - 60 - android_width) / PROJECT_COUNT as i32).clamp(12, 30);
    let mut x = 130;
    for project in 0..PROJECT_COUNT {
        if x + step > right {
            break;
        }
        buttons.push(((x, 9, step - 3, 30), Control::Project(project)));
        x += step;
    }
    // Keep the mode buttons together when the layout button would take their space.
    let layout_fits = x + 40 <= right;
    let only_modes_fit =
        android_width > 0 && x + mode_width <= right && x + 46 + mode_width > right;
    if layout_fits && !only_modes_fit {
        buttons.push(((x + 6, 7, 30, 34), Control::Layout));
        x += 46;
    }
    if x + 34 <= right {
        buttons.push(((x, 7, 30, 34), Control::GameMode));
        x += 34;
        if android_width > 0 && x + android_width <= right {
            buttons.push(((x, 7, 30, 34), Control::AndroidMode));
            x += android_width;
        }
        x += 6;
    }
    let available = right - x - 6;
    let count = state.tasks.len() as i32;
    if count > 0 && available > 48 {
        let w = ((available - 4 * (count - 1)) / count).min(220);
        if w >= 48 {
            for (index, task) in state.tasks.iter().enumerate() {
                buttons.push((
                    (x + 6 + index as i32 * (w + 4), 7, w, 34),
                    Control::Task(task.id.clone()),
                ));
            }
        }
    }
    buttons
}

fn over_projects(buttons: &[(Rect, Control)], x: i32) -> bool {
    let mut projects = buttons.iter().filter_map(|((left, _, width, _), control)| {
        matches!(control, Control::Project(_)).then_some((*left, left + width))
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

#[derive(Clone, PartialEq)]
struct DrawnPanel {
    state: PanelState,
    status: Status,
    tray: u64,
}

struct Screen {
    background: Layer,
    viewport: wp_viewport::WpViewport,
    panel: Layer,
    size: Point,
    wallpaper: u64,
    drawn: Option<DrawnPanel>,
}

struct Toast {
    id: u32,
    layer: Layer,
    size: Point,
    drawn: Option<(u64, String)>,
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
        // The compositor can pass a keymap fd whose shared offset is already at EOF.
        let mut keymap = vec![0; size as usize];
        File::from(fd).read_exact_at(&mut keymap, 0).ok()?;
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

    fn shift_active(&self) -> bool {
        // The state contains the effective modifiers received from Wayland.
        unsafe {
            (self.library.xkb_state_mod_name_is_active)(
                self.state.as_ptr(),
                c"Shift".as_ptr(),
                xkb::xkb_state_component::XKB_STATE_MODS_EFFECTIVE,
            ) > 0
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
    cursor_serial: Option<u32>,
    cursor_shape: Option<wp_cursor_shape_device_v1::Shape>,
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
        self.cursor_serial = None;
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

/// Actions that need a confirmation popup first.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Confirm {
    Power(PowerAction),
    GameMode,
}

impl Confirm {
    fn control(self) -> Control {
        match self {
            Self::Power(action) => Control::RunPower(action),
            Self::GameMode => Control::StartGameMode,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum MenuKind {
    Apps,
    Android,
    Power,
    Confirm(Confirm),
    Quick(Kind),
    Session(usize),
    Task {
        task: Task,
        project: usize,
        choose_project: bool,
    },
    Clipboard,
    Notifications,
    TrayMenu(String),
    Background(Point),
}

fn session_action_label(action: SessionAction) -> &'static str {
    match action {
        SessionAction::Save => tr("Save layout"),
        SessionAction::Restore => tr("Restore saved project"),
        SessionAction::Close => tr("Save and close windows"),
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum RowStyle {
    Normal,
    Toggle(bool),
    Danger,
    Separator,
    Disabled,
    Slider,
}

#[derive(Clone, Debug)]
struct Row {
    label: String,
    /// Icon name drawn before the label (application rows).
    icon: Option<String>,
    detail: Option<String>,
    control: Option<Control>,
    style: RowStyle,
}

impl Row {
    fn new(label: impl Into<String>, control: Control) -> Self {
        Self {
            label: label.into(),
            icon: None,
            detail: None,
            control: Some(control),
            style: RowStyle::Normal,
        }
    }

    fn icon(mut self, icon: Option<String>) -> Self {
        self.icon = icon;
        self
    }

    fn style(mut self, style: RowStyle) -> Self {
        self.style = style;
        self
    }

    fn detail(mut self, detail: String) -> Self {
        self.detail = Some(detail);
        self
    }

    fn selectable(&self) -> bool {
        self.control.is_some() && !matches!(self.style, RowStyle::Separator | RowStyle::Disabled)
    }
}

#[derive(Default, PartialEq, Eq)]
pub(crate) struct AppLocations {
    pub here: bool,
    pub elsewhere: Vec<usize>,
}

/// Data a popup draws from, borrowed from the desktop.
struct Sources<'a> {
    apps: &'a [apps::App],
    app_locations: &'a HashMap<String, AppLocations>,
    quick: Option<&'a Quick>,
    notifications: &'a Notifications,
    clipboard: &'a [String],
    tray_menu: Option<&'a (String, Vec<tray::MenuItem>)>,
    can_hibernate: bool,
    night_light: Option<bool>,
    icons: &'a HashMap<String, Option<Rgba>>,
    game_mode: bool,
    android_mode: Option<crate::android::MenuMode>,
}

/// What a popup shows, independent of its surface.
struct Menu {
    kind: MenuKind,
    anchor: i32,
    query: String,
    results: Vec<usize>,
    selected: usize,
    dirty: bool,
    size: Point,
    volume_preview: Option<u8>,
    /// The menu surface has keyboard focus, so typing goes into the search field.
    focused: bool,
}

struct Popup {
    layer: Layer,
    output: ObjectId,
    seat: ObjectId,
    menu: Menu,
}

impl std::ops::Deref for Popup {
    type Target = Menu;

    fn deref(&self) -> &Menu {
        &self.menu
    }
}

impl std::ops::DerefMut for Popup {
    fn deref_mut(&mut self) -> &mut Menu {
        &mut self.menu
    }
}

impl Menu {
    fn header(&self) -> i32 {
        match self.kind {
            MenuKind::Apps | MenuKind::Quick(_) | MenuKind::Notifications | MenuKind::Clipboard => {
                76
            }
            _ => 50,
        }
    }

    /// Rows shown at once; space for the page buttons is only reserved when needed.
    fn visible_rows(&self, len: usize) -> usize {
        let fits = ((self.size.1 - self.header() - 14) / ROW).clamp(0, 9) as usize;
        if len <= fits {
            len.max(1)
        } else {
            ((self.size.1 - self.header() - 48) / ROW).clamp(1, 9) as usize
        }
    }

    fn page(&self, len: usize) -> (usize, usize) {
        let rows = self.visible_rows(len);
        let first = self.selected.min(len.saturating_sub(1)) / rows * rows;
        (first, rows)
    }

    fn rows(&self, sources: &Sources) -> Vec<Row> {
        match &self.kind {
            MenuKind::Apps => self
                .results
                .iter()
                .map(|&index| {
                    let app = &sources.apps[index];
                    let row = Row::new(app.name.clone(), Control::Launch(index)).icon(Some(
                        app.icon
                            .clone()
                            .unwrap_or_else(|| "application-x-executable".into()),
                    ));
                    let Some(profile) = app.pwa_profile() else {
                        return row;
                    };
                    let mut detail = format!("PWA · {}", profile.replace('_', " "));
                    if let Some(locations) =
                        app.id.as_ref().and_then(|id| sources.app_locations.get(id))
                    {
                        if locations.here {
                            detail.push_str(tr(" · Here"));
                        }
                        if !locations.elsewhere.is_empty() {
                            let numbers = locations
                                .elsewhere
                                .iter()
                                .map(|project| (project + 1).to_string())
                                .collect::<Vec<_>>()
                                .join(", ");
                            detail
                                .push_str(&format!(" · {} {numbers} · Shift+Enter", tr("Project")));
                        }
                    }
                    row.detail(detail)
                })
                .collect(),
            MenuKind::Quick(kind) => sources
                .quick
                .map_or(&[][..], |quick| quick.entries(*kind))
                .iter()
                .map(|(label, operation)| {
                    let row = Row::new(label.clone(), Control::Setting(operation.clone()));
                    if *operation == Operation::VolumeSlider {
                        row.style(RowStyle::Slider)
                    } else {
                        row
                    }
                })
                .collect(),
            MenuKind::Session(project) => [
                SessionAction::Save,
                SessionAction::Restore,
                SessionAction::Close,
            ]
            .into_iter()
            .map(|action| {
                Row::new(
                    session_action_label(action),
                    Control::SessionCommand(*project, action),
                )
            })
            .collect(),
            MenuKind::Task {
                task,
                project,
                choose_project,
            } => {
                let row =
                    |label, action| Row::new(label, Control::TaskCommand(task.id.clone(), action));
                if *choose_project {
                    let back = row(tr("Back"), TaskAction::Back);
                    return std::iter::once(back)
                        .chain((0..PROJECT_COUNT).filter(|target| target != project).map(
                            |target| {
                                let number = target + 1;
                                Row::new(
                                    format!("{} {number}", tr("Project")),
                                    Control::TaskCommand(task.id.clone(), TaskAction::Move(target)),
                                )
                            },
                        ))
                        .collect();
                }
                vec![
                    row(
                        if task.maximized {
                            tr("Restore size")
                        } else {
                            tr("Maximize")
                        },
                        TaskAction::Maximize,
                    ),
                    row(
                        if task.floating {
                            tr("Return to tiles")
                        } else {
                            tr("Float")
                        },
                        TaskAction::Float,
                    ),
                    row(tr("Move to project…"), TaskAction::ChooseProject),
                    row(tr("Close"), TaskAction::Close).style(RowStyle::Danger),
                ]
            }
            MenuKind::Android => vec![Row::new(tr("Open in a window"), Control::OpenAndroidWindow)
                .style(
                    if sources.android_mode == Some(crate::android::MenuMode::Opening) {
                        RowStyle::Disabled
                    } else {
                        RowStyle::Normal
                    },
                )],
            MenuKind::Power => {
                let mut rows = vec![
                    Row::new(tr("Lock screen"), Control::RunPower(PowerAction::Lock)),
                    Row::new(tr("Log out…"), Control::AskPower(PowerAction::Logout)),
                    Row::new(tr("Suspend"), Control::RunPower(PowerAction::Suspend)),
                ];
                if sources.can_hibernate {
                    rows.push(Row::new(
                        tr("Hibernate"),
                        Control::RunPower(PowerAction::Hibernate),
                    ));
                }
                rows.push(Row::new(
                    tr("Restart…"),
                    Control::AskPower(PowerAction::Reboot),
                ));
                rows.push(
                    Row::new(tr("Shut down…"), Control::AskPower(PowerAction::PowerOff))
                        .style(RowStyle::Danger),
                );
                rows
            }
            MenuKind::Confirm(_) => Vec::new(),
            MenuKind::Background(_) => vec![
                Row::new(
                    tr("Change wallpaper…"),
                    Control::Settings(settings::Page::Wallpaper),
                ),
                Row::new(tr("Settings…"), Control::Settings(settings::Page::Current)),
            ],
            MenuKind::Clipboard => {
                let mut rows: Vec<Row> = sources
                    .clipboard
                    .iter()
                    .enumerate()
                    .map(|(index, text)| {
                        let preview: String = text
                            .split('\n')
                            .map(str::trim)
                            .find(|line| !line.is_empty())
                            .unwrap_or_default()
                            .chars()
                            .take(120)
                            .collect();
                        Row::new(preview, Control::ClipboardPick(index))
                    })
                    .collect();
                if !rows.is_empty() {
                    rows.push(
                        Row::new(tr("Clear history"), Control::ClipboardClear)
                            .style(RowStyle::Danger),
                    );
                }
                rows
            }
            MenuKind::Notifications => {
                let dnd = sources.notifications.do_not_disturb;
                let mut rows =
                    vec![Row::new(tr("Do not disturb"), Control::ToggleDnd)
                        .style(RowStyle::Toggle(dnd))];
                if let Some(on) = sources.night_light {
                    rows.push(
                        Row::new(tr("Night light"), Control::ToggleNightLight)
                            .style(RowStyle::Toggle(on)),
                    );
                }
                rows.push(
                    Row::new(tr("Game mode"), Control::GameMode)
                        .style(RowStyle::Toggle(sources.game_mode)),
                );
                if let Some(mode) = sources.android_mode {
                    use crate::android::MenuMode;
                    let (label, style) = match mode {
                        MenuMode::Available => (tr("Android mode"), RowStyle::Toggle(false)),
                        MenuMode::Opening => (tr("Opening Android…"), RowStyle::Disabled),
                        MenuMode::Active => (tr("Return to Linux"), RowStyle::Toggle(true)),
                    };
                    rows.push(Row::new(label, Control::AndroidMode).style(style));
                }
                rows.push(Row::new(
                    tr("Display settings…"),
                    Control::Settings(settings::Page::Display),
                ));
                rows.push(Row::new(tr("Edit configuration…"), Control::EditConfig));
                let now = Instant::now();
                let mut history = sources.notifications.history().peekable();
                if history.peek().is_some() {
                    rows.push(Row {
                        label: String::new(),
                        icon: None,
                        detail: None,
                        control: None,
                        style: RowStyle::Separator,
                    });
                }
                for (notification, at) in history {
                    let text = if notification.summary.is_empty() {
                        notification.body.replace('\n', " ")
                    } else {
                        notification.summary.clone()
                    };
                    let app = if notification.app_name.is_empty() {
                        String::new()
                    } else {
                        format!("{} · ", notification.app_name)
                    };
                    rows.push(
                        Row::new(
                            format!("{app}{text}"),
                            Control::HistoryRemove(notification.id),
                        )
                        .detail(relative(now.saturating_duration_since(at))),
                    );
                }
                if sources.notifications.history_len() > 0 {
                    rows.push(
                        Row::new(tr("Clear all notifications"), Control::ClearNotifications)
                            .style(RowStyle::Danger),
                    );
                }
                rows
            }
            MenuKind::TrayMenu(key) => sources
                .tray_menu
                .filter(|(menu_key, _)| menu_key == key)
                .map(|(_, items)| {
                    items
                        .iter()
                        .map(|item| {
                            if item.separator {
                                return Row {
                                    label: String::new(),
                                    icon: None,
                                    detail: None,
                                    control: None,
                                    style: RowStyle::Separator,
                                };
                            }
                            let label =
                                format!("{}{}", "    ".repeat(item.depth as usize), item.label);
                            let row = Row::new(
                                label,
                                Control::TrayMenuItem {
                                    key: key.clone(),
                                    id: item.id,
                                },
                            );
                            match (item.enabled, item.toggle) {
                                (false, _) => row.style(RowStyle::Disabled),
                                (true, Some(on)) => row.style(RowStyle::Toggle(on)),
                                _ => row,
                            }
                        })
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    fn controls(&self, sources: &Sources) -> Vec<(Rect, Control)> {
        let (width, height) = self.size;
        if let MenuKind::Confirm(confirm) = self.kind {
            return vec![
                ((14, height - 48, (width - 42) / 2, 34), Control::Cancel),
                (
                    (width / 2 + 7, height - 48, (width - 42) / 2, 34),
                    confirm.control(),
                ),
            ];
        }
        let rows = self.rows(sources);
        let (first, visible) = self.page(rows.len());
        let mut controls = vec![((width - 44, 10, 32, 30), Control::Cancel)];
        if self.kind == MenuKind::Apps {
            controls.push((search_field(width), Control::FocusSearch));
        }
        let header = self.header();
        for (row, index) in (first..(first + visible).min(rows.len())).enumerate() {
            if let Some(control) = rows[index]
                .control
                .clone()
                .filter(|_| rows[index].selectable())
            {
                controls.push((
                    (10, header + row as i32 * ROW, width - 20, ROW - 2),
                    control,
                ));
            }
        }
        if first > 0 {
            controls.push(((10, height - 40, 92, 30), Control::Previous));
        }
        if first + visible < rows.len() {
            controls.push(((width - 102, height - 40, 92, 30), Control::Next));
        }
        controls
    }

    fn advance(&mut self, delta: isize, sources: &Sources) {
        let rows = self.rows(sources);
        if rows.is_empty() {
            return;
        }
        let mut index = self.selected.min(rows.len() - 1);
        let step = delta.signum();
        let mut remaining = delta.unsigned_abs();
        while remaining > 0 {
            let next = index.saturating_add_signed(step).min(rows.len() - 1);
            if next == index {
                break;
            }
            index = next;
            if rows[index].selectable() {
                remaining -= 1;
            }
        }
        if !rows[index].selectable() {
            index = (0..rows.len())
                .find(|&i| rows[i].selectable())
                .unwrap_or(index);
        }
        self.selected = index;
        self.dirty = true;
    }

    fn filter(&mut self, apps: &[apps::App], history: &crate::launches::History) {
        self.results = apps::search(apps, &self.query, history);
        self.selected = 0;
        self.dirty = true;
    }
}

pub struct Wallpaper {
    pub path: Option<PathBuf>,
    pub mode: WallpaperMode,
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
    wallpaper_image: Option<Rgba>,
    wallpaper_mode: WallpaperMode,
    wallpaper_revision: u64,
    /// The locker background and the wallpaper revision it was rendered from.
    lock_background: Option<(u64, std::path::PathBuf)>,
    apps: Vec<apps::App>,
    app_locations: HashMap<String, AppLocations>,
    history: crate::launches::History,
    icons: HashMap<String, Option<Rgba>>,
    popup: Option<Popup>,
    quick: Quick,
    pub notifications: Notifications,
    toasts: Vec<Toast>,
    tray: Vec<tray::Item>,
    tray_revision: u64,
    tray_menu: Option<(String, Vec<tray::MenuItem>)>,
    clipboard_view: Vec<String>,
    pub can_hibernate: bool,
    pub night_light: Option<bool>,
    pub game_mode: bool,
    pub android_mode: Option<crate::android::MenuMode>,
    exit_requested: bool,
}

fn visible_tray(items: &[tray::Item]) -> impl Iterator<Item = &tray::Item> {
    items.iter().filter(|item| !item.passive)
}

impl Desktop {
    pub fn new(
        globals: &GlobalList,
        manager: RiverWindowManagerV1,
        qh: &QueueHandle<Wm>,
        connection: Connection,
        wallpaper: &Wallpaper,
        configured_font: Option<(&std::path::Path, u32)>,
    ) -> Result<Self, Box<dyn Error>> {
        let font = paint::load_configured_font(configured_font)
            .or_else(|_| paint::load_configured_font(None))
            .map_err(io::Error::other)?;
        let mut desktop = Self {
            manager,
            registry: globals.registry().clone(),
            compositor: globals.bind(qh, 4..=4, ())?,
            shm: globals.bind(qh, 1..=1, ())?,
            viewporter: globals.bind(qh, 1..=1, ())?,
            cursor_manager: globals.bind(qh, 1..=1, ()).ok(),
            font,
            screens: HashMap::new(),
            input: HashMap::new(),
            wallpaper: paint::background(false),
            wallpaper_image: None,
            wallpaper_mode: WallpaperMode::Fill,
            wallpaper_revision: 0,
            lock_background: None,
            apps: Vec::new(),
            app_locations: HashMap::new(),
            history: crate::launches::History::load(),
            icons: HashMap::new(),
            popup: None,
            quick: Quick::new(connection, qh.clone()),
            notifications: Notifications::default(),
            toasts: Vec::new(),
            tray: Vec::new(),
            tray_revision: 0,
            tray_menu: None,
            clipboard_view: Vec::new(),
            can_hibernate: false,
            night_light: None,
            game_mode: false,
            android_mode: None,
            exit_requested: false,
        };
        if let Err(error) = desktop.set_wallpaper(wallpaper) {
            desktop.error(io::Error::other(error));
        }
        Ok(desktop)
    }

    pub fn set_wallpaper(&mut self, wallpaper: &Wallpaper) -> Result<(), String> {
        let image = wallpaper
            .path
            .as_ref()
            .map(|path| crate::image::load(path))
            .transpose()?;
        self.wallpaper_mode = wallpaper.mode;
        self.wallpaper_revision += 1;
        self.wallpaper_image = image;
        Ok(())
    }

    /// The blurred wallpaper for the locker, rendered again only after the wallpaper changes.
    pub fn lock_background(&mut self) -> Option<std::path::PathBuf> {
        if let Some((revision, path)) = &self.lock_background {
            if *revision == self.wallpaper_revision && path.is_file() {
                return Some(path.clone());
            }
        }
        let path = crate::lockscreen::path()?;
        let image = crate::lockscreen::render(self.wallpaper_image.as_ref());
        match crate::lockscreen::save(&image, &path) {
            Ok(()) => {
                self.lock_background = Some((self.wallpaper_revision, path.clone()));
                Some(path)
            }
            Err(error) => {
                crate::log!("lock screen background {}: {error}", path.display());
                None
            }
        }
    }

    /// Switches the palette and draws the panel, menus and the built-in wallpaper again.
    pub fn set_theme(&mut self, theme: Theme) {
        let light = theme == Theme::Light;
        LIGHT_THEME.store(light, Ordering::Relaxed);
        self.wallpaper = paint::background(light);
        self.wallpaper_revision += 1;
        self.redraw_all();
    }

    fn redraw_all(&mut self) {
        for screen in self.screens.values_mut() {
            screen.drawn = None;
        }
        self.refresh_popup();
        for toast in &mut self.toasts {
            toast.drawn = None;
        }
    }

    pub fn set_font(&mut self, face: Option<(&std::path::Path, u32)>) -> Result<(), String> {
        self.font = paint::load_configured_font(face)?;
        self.redraw_all();
        Ok(())
    }

    fn wallpaper_for(
        &self,
        (width, height): Point,
    ) -> (paint::Canvas, Option<(f64, f64, f64, f64)>) {
        let Some(image) = &self.wallpaper_image else {
            return (paint::background(LIGHT_THEME.load(Ordering::Relaxed)), None);
        };
        let (iw, ih) = (f64::from(image.width), f64::from(image.height));
        let (ow, oh) = (f64::from(width.max(1)), f64::from(height.max(1)));
        match self.wallpaper_mode {
            WallpaperMode::Stretch => (paint::Canvas::from_rgba(image, palette().backdrop), None),
            WallpaperMode::Fill => {
                // Crop the image to the output's aspect ratio through the viewport source.
                let scale = (iw / ow).min(ih / oh);
                let (sw, sh) = (ow * scale, oh * scale);
                (
                    paint::Canvas::from_rgba(image, palette().backdrop),
                    Some(((iw - sw) / 2.0, (ih - sh) / 2.0, sw, sh)),
                )
            }
            WallpaperMode::Fit | WallpaperMode::Center => {
                let scale = if self.wallpaper_mode == WallpaperMode::Fit {
                    (ow / iw).min(oh / ih)
                } else {
                    1.0
                };
                let target = (
                    ((iw * scale) as u32).clamp(1, width.max(1) as u32 * 2),
                    ((ih * scale) as u32).clamp(1, height.max(1) as u32 * 2),
                );
                let resized = image.resize(target.0, target.1);
                let mut canvas = paint::Canvas::new(width, height, 1, palette().backdrop);
                canvas.blit(
                    &resized,
                    (
                        (width - target.0 as i32) / 2,
                        (height - target.1 as i32) / 2,
                    ),
                );
                (canvas, None)
            }
        }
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
                cursor_serial: None,
                cursor_shape: None,
                surface: None,
                location: (0, 0),
                pressed: None,
                project_scroll: ProjectScroll::default(),
                keyboard: None,
                keymap: None,
            },
        );
    }

    pub fn wl_seats(&self) -> Vec<(ObjectId, wl_seat::WlSeat)> {
        let mut seats: Vec<_> = self
            .input
            .iter()
            .map(|(id, input)| (id.clone(), input.seat.clone()))
            .collect();
        seats.sort_by_key(|(id, _)| id.protocol_id());
        seats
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

    pub fn begin_exit(&mut self) {
        self.exit_requested = true;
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

    /// Picks up finished quick-settings work; returns whether anything changed.
    pub fn update_quick_settings(&mut self) -> bool {
        if !self.quick.update() {
            return false;
        }
        if let Some(popup) = &mut self.popup {
            if matches!(popup.kind, MenuKind::Quick(_)) {
                popup.dirty = true;
            }
        }
        true
    }

    /// Records whether the menu surface has this seat's keyboard focus.
    fn set_menu_focused(&mut self, seat: &ObjectId, surface: &ObjectId, focused: bool) {
        if let Some(popup) = self.popup.as_mut().filter(|popup| {
            &popup.seat == seat && &popup.layer.surface.id() == surface && popup.focused != focused
        }) {
            popup.focused = focused;
            popup.dirty = true;
            self.manager.manage_dirty();
        }
    }

    pub fn menu_focus(&self, seat: &ObjectId) -> Option<&RiverShellSurfaceV1> {
        self.popup
            .as_ref()
            .filter(|popup| &popup.seat == seat)
            .map(|popup| &popup.layer.role)
    }

    fn internal(&mut self, summary: String, body: String, urgency: Urgency) -> u32 {
        let id = self.notifications.internal_id();
        self.notifications.add(
            Notification {
                id,
                app_name: "KawaraWM".into(),
                summary,
                body,
                actions: Vec::new(),
                urgency,
                value: None,
                desktop_entry: None,
                transient: true,
                timeout: Some(std::time::Duration::from_secs(
                    if urgency == Urgency::Critical { 10 } else { 4 },
                )),
                internal: true,
            },
            Instant::now(),
        );
        id
    }

    pub fn error(&mut self, error: io::Error) {
        crate::log!("desktop: {error}");
        self.internal(error.to_string(), String::new(), Urgency::Critical);
    }

    pub fn notice(&mut self, text: String) {
        self.internal(text, String::new(), Urgency::Normal);
    }

    pub fn notice_with_body(&mut self, text: String, body: String) -> u32 {
        self.internal(text, body, Urgency::Normal)
    }

    pub fn set_tray(&mut self, items: Vec<tray::Item>) {
        if self.tray != items {
            self.tray = items;
            self.tray_revision += 1;
        }
    }

    pub fn tray_menu(&mut self, key: String, items: Vec<tray::MenuItem>) {
        if let Some(popup) = &mut self.popup {
            if popup.kind == MenuKind::TrayMenu(key.clone()) {
                popup.dirty = true;
            }
        }
        self.tray_menu = Some((key, items));
    }

    /// The popup and the data it reads, borrowed separately.
    fn split(&mut self) -> (&mut Option<Popup>, Sources<'_>) {
        (
            &mut self.popup,
            Sources {
                apps: &self.apps,
                app_locations: &self.app_locations,
                quick: Some(&self.quick),
                notifications: &self.notifications,
                clipboard: &self.clipboard_view,
                tray_menu: self.tray_menu.as_ref(),
                can_hibernate: self.can_hibernate,
                night_light: self.night_light,
                icons: &self.icons,
                game_mode: self.game_mode,
                android_mode: self.android_mode,
            },
        )
    }

    /// Lets a click on an internal notification run its action.
    pub fn add_default_action(&mut self, id: u32) {
        self.notifications
            .set_actions(id, vec![("default".into(), String::new())]);
    }

    fn sources(&self) -> Sources<'_> {
        Sources {
            apps: &self.apps,
            app_locations: &self.app_locations,
            quick: Some(&self.quick),
            notifications: &self.notifications,
            clipboard: &self.clipboard_view,
            tray_menu: self.tray_menu.as_ref(),
            can_hibernate: self.can_hibernate,
            night_light: self.night_light,
            icons: &self.icons,
            game_mode: self.game_mode,
            android_mode: self.android_mode,
        }
    }

    pub fn launcher_catalog(&self) -> Option<&[apps::App]> {
        self.popup
            .as_ref()
            .filter(|popup| popup.kind == MenuKind::Apps)?;
        Some(&self.apps)
    }

    pub fn launcher_app(&self, index: usize) -> Option<&apps::App> {
        self.launcher_catalog()?;
        self.popup
            .as_ref()?
            .results
            .contains(&index)
            .then(|| &self.apps[index])
    }

    pub fn set_app_locations(&mut self, locations: HashMap<String, AppLocations>) {
        if self.app_locations != locations {
            self.app_locations = locations;
            self.refresh_popup();
        }
    }

    pub fn task_menu_page(&mut self, id: &ObjectId, choose: bool) {
        if let Some(popup) = &mut self.popup {
            if let MenuKind::Task {
                task,
                choose_project,
                ..
            } = &mut popup.kind
            {
                if &task.id == id {
                    *choose_project = choose;
                    popup.selected = 0;
                    popup.dirty = true;
                }
            }
        }
    }

    pub fn refresh_popup(&mut self) {
        if let Some(popup) = &mut self.popup {
            popup.dirty = true;
        }
    }

    pub fn set_clipboard_view(&mut self, history: &[String]) {
        self.clipboard_view = history.to_vec();
        if let Some(popup) = &mut self.popup {
            if popup.kind == MenuKind::Clipboard {
                popup.selected = popup.selected.min(history.len());
                popup.dirty = true;
            }
        }
    }

    fn open(
        &mut self,
        kind: MenuKind,
        output: ObjectId,
        seat: ObjectId,
        anchor: i32,
        qh: &QueueHandle<Wm>,
    ) {
        if self
            .popup
            .as_ref()
            .is_some_and(|popup| popup.output == output && popup.kind == kind)
        {
            self.close_menu();
            return;
        }
        self.close_menu();
        if kind == MenuKind::Apps {
            let catalog = apps::catalog();
            let old_web_icons: HashSet<_> = self
                .apps
                .iter()
                .filter(|app| app.pwa_profile().is_some())
                .filter_map(|app| app.icon.as_deref())
                .collect();
            let mut new_web_icons = catalog
                .iter()
                .filter(|app| app.pwa_profile().is_some())
                .filter_map(|app| app.icon.as_deref())
                .filter(|icon| !old_web_icons.contains(icon))
                .peekable();
            if new_web_icons.peek().is_some() {
                // Browser installs can add named icons while KawaraWM is running.
                crate::icons::refresh();
                for icon in new_web_icons {
                    self.icons.remove(icon);
                }
            }
            self.apps = catalog;
            self.app_locations.clear();
        }
        if let MenuKind::Quick(kind) = kind {
            self.quick.watch(Some(kind));
        }
        if kind == MenuKind::Notifications {
            self.notifications.mark_read();
        }
        let results = if kind == MenuKind::Apps {
            apps::search(&self.apps, "", &self.history)
        } else {
            Vec::new()
        };
        let layer = Layer::new(&self.compositor, &self.manager, qh, 2);
        let mut popup = Popup {
            layer,
            output,
            seat,
            menu: Menu {
                kind,
                anchor,
                query: String::new(),
                results,
                selected: 0,
                dirty: true,
                size: (0, 0),
                volume_preview: None,
                focused: false,
            },
        };
        let sources = self.sources();
        if !popup.rows(&sources).first().is_some_and(Row::selectable) {
            popup.advance(1, &sources);
            popup.advance(-1, &sources);
        }
        self.popup = Some(popup);
    }

    /// Handles menu-related controls. Returns true when an application was launched.
    pub fn control(
        &mut self,
        control: Control,
        seat: ObjectId,
        output: Option<ObjectId>,
        qh: &QueueHandle<Wm>,
    ) -> bool {
        let menu = match &control {
            Control::Apps => Some(MenuKind::Apps),
            Control::AndroidMenu if self.android_mode.is_some() => Some(MenuKind::Android),
            Control::Power => Some(MenuKind::Power),
            Control::AskPower(action) => Some(MenuKind::Confirm(Confirm::Power(*action))),
            Control::AskGameMode => Some(MenuKind::Confirm(Confirm::GameMode)),
            Control::Quick(kind) => Some(MenuKind::Quick(*kind)),
            Control::SessionMenu(project) => Some(MenuKind::Session(*project)),
            Control::TaskMenu(id) => output
                .as_ref()
                .and_then(|output| self.screens.get(output))
                .and_then(|screen| screen.drawn.as_ref())
                .and_then(|drawn| {
                    let task = drawn.state.tasks.iter().find(|task| &task.id == id)?;
                    Some(MenuKind::Task {
                        task: task.clone(),
                        project: drawn.state.active,
                        choose_project: false,
                    })
                }),
            Control::Clock | Control::Notifications => Some(MenuKind::Notifications),
            Control::Clipboard => Some(MenuKind::Clipboard),
            Control::TrayMenu { key } => Some(MenuKind::TrayMenu(key.clone())),
            Control::BackgroundMenu(point) => Some(MenuKind::Background(*point)),
            _ => None,
        };
        if let Some(kind) = menu {
            let Some(output) = output else { return false };
            let anchor = self.anchor_for(&kind, &output);
            if matches!(kind, MenuKind::Confirm(_)) {
                self.close_menu();
            }
            self.open(kind, output, seat, anchor, qh);
            return false;
        }
        match control {
            Control::Cancel => self.close_menu(),
            Control::Terminal | Control::Launch(_) => {
                let result = match control {
                    Control::Launch(index) => {
                        let Some(app) = self.launcher_app(index) else {
                            return false;
                        };
                        let result = app.launch();
                        if result.is_ok() {
                            self.history.record(&app.key());
                        }
                        result
                    }
                    _ => {
                        let result = apps::terminal();
                        if result.is_ok() {
                            self.history.record(&apps::terminal_key());
                        }
                        result
                    }
                };
                self.close_menu();
                match result {
                    Ok(()) => return true,
                    Err(error) => self.error(error),
                }
            }
            Control::Previous | Control::Next => {
                let (popup, sources) = self.split();
                if let Some(popup) = popup.as_mut() {
                    let step = popup.visible_rows(popup.rows(&sources).len()) as isize;
                    popup.advance(
                        if control == Control::Previous {
                            -step
                        } else {
                            step
                        },
                        &sources,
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
            _ => self.close_menu(),
        }
        false
    }

    fn anchor_for(&self, kind: &MenuKind, output: &ObjectId) -> i32 {
        let Some(screen) = self.screens.get(output) else {
            return 10;
        };
        let Some(drawn) = &screen.drawn else {
            return 10;
        };
        let buttons = panel_buttons(
            screen.size.0,
            self.manager.version() >= 4,
            &drawn.state,
            visible_tray(&self.tray).count(),
        );
        let find = |wanted: &dyn Fn(&Control) -> bool| {
            buttons
                .iter()
                .find(|(_, control)| wanted(control))
                .map(|((x, _, _, _), _)| *x)
        };
        match kind {
            MenuKind::Android => find(&|control| *control == Control::AndroidMode).unwrap_or(10),
            MenuKind::Session(project) => find(&|c| *c == Control::Project(*project)).unwrap_or(10),
            MenuKind::Task { task, .. } => {
                find(&|control| matches!(control, Control::Task(id) if *id == task.id))
                    .unwrap_or(10)
            }
            MenuKind::TrayMenu(key) => {
                let index = visible_tray(&self.tray).position(|item| &item.key == key);
                index
                    .and_then(|index| find(&|c| *c == Control::Tray(index)))
                    .unwrap_or(10)
            }
            MenuKind::Apps | MenuKind::Clipboard => 10,
            _ => i32::MAX,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        outputs: &[(ObjectId, Output)],
        state: &PanelState,
        fullscreen_outputs: &HashSet<&ObjectId>,
        toast_output: Option<&ObjectId>,
        qh: &QueueHandle<Wm>,
    ) -> io::Result<()> {
        let can_exit = self.manager.version() >= 4;
        let tray: Vec<tray::Item> = visible_tray(&self.tray).cloned().collect();
        for (id, output) in outputs {
            let (width, height) = output.dimensions;
            if width <= 0 || height <= 0 {
                continue;
            }
            if !self.screens.contains_key(id) {
                let background = Layer::new(&self.compositor, &self.manager, qh, 1);
                let viewport = self.viewporter.get_viewport(&background.surface, qh, ());
                let panel = Layer::new(&self.compositor, &self.manager, qh, 2);
                self.screens.insert(
                    id.clone(),
                    Screen {
                        background,
                        viewport,
                        panel,
                        size: (0, 0),
                        wallpaper: 0,
                        drawn: None,
                    },
                );
            }
            let needs_wallpaper = {
                let screen = &self.screens[id];
                screen.size != output.dimensions || screen.wallpaper != self.wallpaper_revision
            };
            if needs_wallpaper {
                let (canvas, source) = if self.wallpaper_image.is_some() {
                    self.wallpaper_for(output.dimensions)
                } else {
                    (paint::Canvas::new(1, 1, 1, 0), None)
                };
                let screen = self.screens.get_mut(id).unwrap();
                screen.viewport.set_destination(width, height);
                match source {
                    Some((x, y, w, h)) => screen.viewport.set_source(x, y, w, h),
                    None => screen.viewport.set_source(-1.0, -1.0, -1.0, -1.0),
                }
                let picture = if self.wallpaper_image.is_some() {
                    &canvas
                } else {
                    &self.wallpaper
                };
                screen.background.commit(&self.shm, picture, qh)?;
                screen.size = output.dimensions;
                screen.wallpaper = self.wallpaper_revision;
                screen.drawn = None;
            }
            let screen = self.screens.get_mut(id).unwrap();
            let (x, y) = output.position;
            screen.background.node.set_position(x, y);
            screen.panel.node.set_position(x, y);
            if fullscreen_outputs.contains(id) {
                screen.panel.node.place_bottom();
            } else {
                screen.panel.node.place_top();
            }
            screen.background.node.place_bottom();
            let drawn = DrawnPanel {
                state: state.clone(),
                status: self.quick.status.clone(),
                tray: self.tray_revision,
            };
            if screen.drawn.as_ref() != Some(&drawn) {
                let picture = draw_panel(
                    &self.font,
                    width,
                    can_exit,
                    state,
                    &self.quick.status,
                    &tray,
                );
                screen.panel.commit(&self.shm, &picture, qh)?;
                screen.drawn = Some(drawn);
            }
        }
        if let Some(popup) = &mut self.popup {
            if let MenuKind::Task { task, project, .. } = &mut popup.kind {
                match state
                    .tasks
                    .iter()
                    .find(|current| current.id == task.id && state.active == *project)
                {
                    Some(current) if current != task => {
                        *task = current.clone();
                        popup.dirty = true;
                    }
                    None => self.close_menu(),
                    _ => {}
                }
            }
        }
        self.render_popup(outputs, qh)?;
        self.render_toasts(outputs, toast_output, qh)?;
        Ok(())
    }

    /// Renders the icons of the application rows on the current page.
    fn load_visible_icons(&mut self) {
        let Some(popup) = self
            .popup
            .as_ref()
            .filter(|popup| popup.kind == MenuKind::Apps)
        else {
            return;
        };
        let (first, rows) = popup.page(popup.results.len());
        let names: Vec<String> = popup.results[first.min(popup.results.len())..]
            .iter()
            .take(rows)
            .filter_map(|&index| self.apps.get(index))
            .map(|app| {
                app.icon
                    .clone()
                    .unwrap_or_else(|| "application-x-executable".into())
            })
            .collect();
        for name in names {
            self.icons.entry(name).or_insert_with_key(|name| {
                crate::icons::find(name, None, APP_ICON_PIXELS).or_else(|| {
                    crate::icons::find("application-x-executable", None, APP_ICON_PIXELS)
                })
            });
        }
    }

    fn render_popup(
        &mut self,
        outputs: &[(ObjectId, Output)],
        qh: &QueueHandle<Wm>,
    ) -> io::Result<()> {
        let sources = Sources {
            apps: &self.apps,
            app_locations: &self.app_locations,
            quick: Some(&self.quick),
            notifications: &self.notifications,
            clipboard: &self.clipboard_view,
            tray_menu: self.tray_menu.as_ref(),
            can_hibernate: self.can_hibernate,
            night_light: self.night_light,
            icons: &self.icons,
            game_mode: self.game_mode,
            android_mode: self.android_mode,
        };
        let Some(popup) = &mut self.popup else {
            return Ok(());
        };
        let Some((_, output)) = outputs.iter().find(|(id, _)| id == &popup.output) else {
            return Ok(());
        };
        let (width, height) = output.dimensions;
        let rows = popup.rows(&sources).len();
        let requested_height = match popup.kind {
            MenuKind::Confirm(_) => 148,
            _ => popup.header() + rows.clamp(1, 9) as i32 * ROW + if rows > 9 { 48 } else { 14 },
        };
        let max_width = match popup.kind {
            MenuKind::Background(_) => 240,
            MenuKind::Android | MenuKind::Session(_) | MenuKind::Task { .. } | MenuKind::Power => {
                280
            }
            MenuKind::Confirm(_) => 360,
            _ => 420,
        };
        let size = (
            (width - 20).clamp(1, max_width),
            (height - PANEL_HEIGHT - 16).clamp(1, requested_height),
        );
        let (x, y) = output.position;
        let left = if matches!(popup.kind, MenuKind::Confirm(_)) {
            x + (width - size.0) / 2
        } else if let MenuKind::Background((left, _)) = popup.kind {
            x + left.clamp(0, (width - size.0).max(0))
        } else if popup.anchor == i32::MAX {
            x + (width - size.0 - 10).max(0)
        } else {
            x + popup.anchor.min((width - size.0 - 10).max(0))
        };
        let top = if matches!(popup.kind, MenuKind::Confirm(_)) {
            y + (height - size.1) / 3
        } else if let MenuKind::Background((_, top)) = popup.kind {
            y + top.clamp(0, (height - size.1).max(0))
        } else {
            y + PANEL_HEIGHT + 8
        };
        popup.layer.node.set_position(left, top);
        popup.layer.node.place_top();
        if !popup.dirty && popup.size == size {
            return Ok(());
        }
        // The page, and so which icons are needed, depends on the final size.
        popup.size = size;
        self.load_visible_icons();
        let sources = Sources {
            apps: &self.apps,
            app_locations: &self.app_locations,
            quick: Some(&self.quick),
            notifications: &self.notifications,
            clipboard: &self.clipboard_view,
            tray_menu: self.tray_menu.as_ref(),
            can_hibernate: self.can_hibernate,
            night_light: self.night_light,
            icons: &self.icons,
            game_mode: self.game_mode,
            android_mode: self.android_mode,
        };
        let Some(popup) = self.popup.as_mut() else {
            return Ok(());
        };
        let picture = draw_popup(&self.font, popup, &sources);
        popup.layer.commit(&self.shm, &picture, qh)?;
        popup.dirty = false;
        Ok(())
    }

    fn render_toasts(
        &mut self,
        outputs: &[(ObjectId, Output)],
        target: Option<&ObjectId>,
        qh: &QueueHandle<Wm>,
    ) -> io::Result<()> {
        let shown: Vec<Notification> = self.notifications.shown().into_iter().cloned().collect();
        let revision = self.notifications.revision();
        let (keep, remove): (Vec<Toast>, Vec<Toast>) = std::mem::take(&mut self.toasts)
            .into_iter()
            .partition(|toast| shown.iter().any(|notification| notification.id == toast.id));
        for toast in remove {
            toast.layer.destroy();
        }
        self.toasts = keep;
        let Some((_, output)) = target
            .and_then(|target| outputs.iter().find(|(id, _)| id == target))
            .or_else(|| outputs.first())
        else {
            return Ok(());
        };
        let (ox, oy) = output.position;
        let mut y = oy + PANEL_HEIGHT + 8;
        let now = Instant::now();
        for notification in &shown {
            if !self.toasts.iter().any(|toast| toast.id == notification.id) {
                self.toasts.push(Toast {
                    id: notification.id,
                    layer: Layer::new(&self.compositor, &self.manager, qh, 2),
                    size: (0, 0),
                    drawn: None,
                });
            }
            let age = self
                .notifications
                .age(notification.id, now)
                .map(relative)
                .unwrap_or_default();
            let toast = self
                .toasts
                .iter_mut()
                .find(|toast| toast.id == notification.id)
                .unwrap();
            let key = (revision, age.clone());
            if toast.drawn.as_ref() != Some(&key) {
                let picture = draw_toast(&self.font, notification);
                toast.size = (
                    picture.width / picture.device_scale(),
                    picture.height / picture.device_scale(),
                );
                toast.layer.commit(&self.shm, &picture, qh)?;
                toast.drawn = Some(key);
            }
            let x = ox + (output.dimensions.0 - toast.size.0 - 10).max(0);
            toast.layer.node.set_position(x, y);
            toast.layer.node.place_top();
            y += toast.size.1 + 8;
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
                .controls(&self.sources())
                .into_iter()
                .find(|(rect, _)| contains(*rect, point))
                .map(|(_, control)| (control, Some(popup.output.clone())));
        }
        if let Some(toast) = self
            .toasts
            .iter()
            .find(|toast| &toast.layer.surface.id() == surface)
        {
            let notification = self
                .notifications
                .shown()
                .into_iter()
                .find(|notification| notification.id == toast.id)?;
            return toast_controls(notification, toast.size)
                .into_iter()
                .find(|(rect, _)| contains(*rect, point))
                .map(|(_, control)| (control, None));
        }
        for (id, screen) in &self.screens {
            if &screen.panel.surface.id() == surface {
                let drawn = screen.drawn.as_ref()?;
                return panel_buttons(
                    screen.size.0,
                    self.manager.version() >= 4,
                    &drawn.state,
                    visible_tray(&self.tray).count(),
                )
                .into_iter()
                .find(|(rect, _)| contains(*rect, point))
                .map(|(_, control)| (control, Some(id.clone())))
                .or_else(|| self.popup.as_ref().map(|_| (Control::Cancel, None)));
            }
        }
        self.popup.as_ref().map(|_| (Control::Cancel, None))
    }

    fn background_output(&self, surface: &ObjectId) -> Option<&ObjectId> {
        self.screens
            .iter()
            .find_map(|(id, screen)| (&screen.background.surface.id() == surface).then_some(id))
    }

    fn update_cursor(wm: &mut Wm, id: &ObjectId) {
        use wp_cursor_shape_device_v1::Shape;
        let input = &wm.desktop.input[id];
        let shape = input
            .surface
            .as_ref()
            .and_then(|surface| wm.desktop.background_output(surface))
            .and_then(|output| wm.divider_at(output, input.location))
            .map_or(Shape::Default, |divider| match divider.axis {
                crate::tiling::SplitAxis::Columns => Shape::ColResize,
                crate::tiling::SplitAxis::Rows(_) => Shape::RowResize,
            });
        let input = wm.desktop.input.get_mut(id).unwrap();
        if let (Some(cursor), Some(serial)) = (&input.cursor, input.cursor_serial) {
            if input.cursor_shape != Some(shape) {
                cursor.set_shape(serial, shape);
                input.cursor_shape = Some(shape);
            }
        }
    }

    fn panel_origin(&self, surface: &ObjectId, outputs: &[(ObjectId, Point)]) -> Point {
        self.screens
            .iter()
            .find(|(_, screen)| &screen.panel.surface.id() == surface)
            .and_then(|(id, _)| outputs.iter().find(|(known, _)| known == id))
            .map_or((0, 0), |(_, position)| *position)
    }

    fn key(&mut self, id: &ObjectId, key: u32) -> Option<Control> {
        let keymap = self.input.get(id)?.keymap.as_ref()?;
        let (sym, character) = keymap.key(key);
        let sources = Sources {
            apps: &self.apps,
            app_locations: &self.app_locations,
            quick: Some(&self.quick),
            notifications: &self.notifications,
            clipboard: &self.clipboard_view,
            tray_menu: self.tray_menu.as_ref(),
            can_hibernate: self.can_hibernate,
            night_light: self.night_light,
            icons: &self.icons,
            game_mode: self.game_mode,
            android_mode: self.android_mode,
        };
        let popup = self.popup.as_mut().filter(|popup| &popup.seat == id)?;
        if let MenuKind::Confirm(confirm) = popup.kind {
            match sym {
                keysyms::Escape => return Some(Control::Cancel),
                keysyms::Return | keysyms::KP_Enter => {
                    return Some(if popup.selected == 1 {
                        confirm.control()
                    } else {
                        Control::Cancel
                    });
                }
                keysyms::Tab | keysyms::Left | keysyms::Right | keysyms::ISO_Left_Tab => {
                    popup.selected ^= 1;
                    popup.dirty = true;
                }
                _ => return None,
            }
            self.manager.manage_dirty();
            return None;
        }
        let rows = popup.rows(&sources);
        let selected = rows.get(popup.selected);
        match sym {
            keysyms::Escape => {
                return Some(match &popup.kind {
                    MenuKind::Task {
                        task,
                        choose_project: true,
                        ..
                    } => Control::TaskCommand(task.id.clone(), TaskAction::Back),
                    _ => Control::Cancel,
                });
            }
            keysyms::Return | keysyms::KP_Enter => {
                let control = selected
                    .filter(|row| row.selectable() && row.style != RowStyle::Slider)?
                    .control
                    .clone()?;
                return Some(match control {
                    Control::Launch(index)
                        if keymap.shift_active() && self.apps[index].pwa_profile().is_some() =>
                    {
                        Control::LaunchElsewhere(index)
                    }
                    control => control,
                });
            }
            keysyms::Left | keysyms::Right
                if selected.is_some_and(|row| row.style == RowStyle::Slider) =>
            {
                let (volume, _) = self.quick.status.audio?;
                let delta = if sym == keysyms::Left { -5 } else { 5 };
                return Some(Control::Setting(Operation::SetVolume(
                    (i16::from(volume) + delta).clamp(0, 100) as u8,
                )));
            }
            keysyms::Up | keysyms::ISO_Left_Tab => popup.advance(-1, &sources),
            keysyms::Down | keysyms::Tab => popup.advance(1, &sources),
            keysyms::Page_Up => {
                let step = popup.visible_rows(rows.len()) as isize;
                popup.advance(-step, &sources);
            }
            keysyms::Page_Down => {
                let step = popup.visible_rows(rows.len()) as isize;
                popup.advance(step, &sources);
            }
            keysyms::BackSpace if popup.kind == MenuKind::Apps => {
                popup.query.pop();
                popup.filter(&self.apps, &self.history);
            }
            _ if popup.kind == MenuKind::Apps => {
                if let Some(character) = character.filter(|_| popup.query.chars().count() < 90) {
                    popup.query.push(character);
                    popup.filter(&self.apps, &self.history);
                }
            }
            _ => return None,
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

fn toast_controls(notification: &Notification, (width, height): Point) -> Vec<(Rect, Control)> {
    let mut controls = vec![(
        (width - 32, 6, 26, 26),
        Control::NotificationClose(notification.id),
    )];
    let buttons: Vec<_> = notification
        .actions
        .iter()
        .filter(|(key, _)| key != "default")
        .take(3)
        .collect();
    if !buttons.is_empty() {
        let w = (width - 24 - 6 * (buttons.len() as i32 - 1)) / buttons.len() as i32;
        for (index, (key, _)) in buttons.iter().enumerate() {
            controls.push((
                (12 + index as i32 * (w + 6), height - 40, w, 30),
                Control::NotificationAction(notification.id, key.clone()),
            ));
        }
    }
    let default = if notification.actions.iter().any(|(key, _)| key == "default") {
        Control::NotificationAction(notification.id, "default".into())
    } else {
        Control::NotificationClose(notification.id)
    };
    controls.push(((0, 0, width, height), default));
    controls
}

fn draw_toast(font: &paint::Fonts, notification: &Notification) -> paint::Canvas {
    let width = TOAST_WIDTH;
    let text_width = (width - 36) as f32;
    let body = if notification.body.is_empty() {
        Vec::new()
    } else {
        paint::wrap(font, &notification.body, 13.0, text_width, 4)
    };
    let summary = paint::wrap(font, &notification.summary, 14.0, text_width - 20.0, 2);
    let actions = notification
        .actions
        .iter()
        .filter(|(key, _)| key != "default")
        .take(3)
        .count();
    let height = 30
        + summary.len() as i32 * 20
        + body.len() as i32 * 18
        + if notification.value.is_some() { 24 } else { 0 }
        + if actions > 0 { 44 } else { 0 }
        + 10;
    let mut image = paint::Canvas::new(width, height, 2, palette().menu);
    let stripe = match notification.urgency {
        Urgency::Critical => palette().warning,
        _ => palette().accent,
    };
    image.rect((0, 0, 3, height), stripe);
    image.rect((0, height - 1, width, 1), palette().edge);
    image.text(
        font,
        &notification.app_name,
        (14, 20, width - 40),
        11.0,
        palette().muted,
    );
    image.text(
        font,
        "×",
        (width - 24, 24, width - 4),
        17.0,
        palette().muted,
    );
    let mut y = 40;
    for line in &summary {
        image.text(font, line, (14, y, width - 30), 14.0, palette().ink);
        y += 20;
    }
    for line in &body {
        image.text(font, line, (14, y, width - 14), 13.0, palette().muted);
        y += 18;
    }
    if let Some(value) = notification.value {
        let track = width - 80;
        image.rounded((14, y - 6, track, 6), 3, palette().edge);
        image.rounded(
            (14, y - 6, track * i32::from(value) / 100, 6),
            3,
            palette().accent,
        );
        image.text(
            font,
            &format!("{value}%"),
            (track + 24, y + 1, width - 8),
            12.0,
            palette().ink,
        );
        y += 24;
    }
    let _ = y;
    for (rect, control) in toast_controls(notification, (width, height)) {
        if let Control::NotificationAction(_, key) = &control {
            if key == "default" {
                continue;
            }
            let label = notification
                .actions
                .iter()
                .find(|(known, _)| known == key)
                .map(|(_, label)| label.as_str())
                .unwrap_or_default();
            image.rounded(rect, 6, palette().button);
            image.text(
                font,
                label,
                (rect.0 + 9, rect.1 + 20, rect.0 + rect.2 - 4),
                13.0,
                palette().ink,
            );
        }
    }
    image
}

fn draw_panel(
    font: &paint::Fonts,
    width: i32,
    can_exit: bool,
    state: &PanelState,
    status: &Status,
    tray: &[tray::Item],
) -> paint::Canvas {
    let mut image = paint::Canvas::new(width, PANEL_HEIGHT, 2, palette().panel);
    image.rect((0, 47, width, 1), palette().edge);
    let mut drew_power = false;
    let mut tasks = state.tasks.iter();
    for ((x, y, w, h), control) in panel_buttons(width, can_exit, state, tray.len()) {
        match control {
            Control::Apps => {
                image.rounded((x, y, w, h), 7, palette().button);
                for (dx, dy) in [(0, 0), (5, 0), (0, 5), (5, 5)] {
                    image.rect((x + 10 + dx, y + 12 + dy, 3, 3), palette().accent);
                }
                image.text(font, tr("Apps"), (x + 23, 30, x + w), 13.0, palette().ink);
            }
            Control::Terminal => {
                image.rounded((x, y, w, h), 7, palette().button);
                image.text(font, ">_", (x + 10, 30, x + w), 15.0, palette().ink);
            }
            Control::Project(project) => {
                let selected = state.active == project;
                if selected || state.occupied[project] {
                    image.rounded(
                        (x, y, w, h),
                        7,
                        if selected {
                            palette().accent
                        } else {
                            palette().button
                        },
                    );
                }
                let color = if selected {
                    palette().on_accent
                } else if state.occupied[project] {
                    palette().ink
                } else {
                    palette().muted
                };
                image.text(
                    font,
                    &(project + 1).to_string(),
                    (x + (w - 8) / 2, 29, x + w),
                    13.0,
                    color,
                );
                if state.urgent[project] && !selected {
                    image.rounded((x + w / 2 - 3, y + h - 6, 6, 4), 2, palette().warning);
                }
            }
            Control::Layout => {
                let (lx, ly) = (x + 7, y + 9);
                match state.layout {
                    LayoutKind::Grid => {
                        for (dx, dy) in [(0, 0), (9, 0), (0, 9), (9, 9)] {
                            image.rounded((lx + dx, ly + dy, 7, 7), 1, palette().muted);
                        }
                    }
                    LayoutKind::Master => {
                        image.rounded((lx, ly, 9, 16), 1, palette().muted);
                        image.rounded((lx + 11, ly, 5, 7), 1, palette().muted);
                        image.rounded((lx + 11, ly + 9, 5, 7), 1, palette().muted);
                    }
                    LayoutKind::Monocle => {
                        image.rounded((lx, ly, 16, 16), 2, palette().muted);
                        image.rounded((lx + 3, ly + 3, 10, 10), 1, palette().panel);
                    }
                }
            }
            Control::GameMode => {
                if state.game_mode {
                    image.rounded((x, y, w, h), 7, palette().accent);
                }
                let color = if state.game_mode {
                    palette().on_accent
                } else {
                    palette().muted
                };
                let background = if state.game_mode {
                    palette().accent
                } else {
                    palette().panel
                };
                // A small gamepad: body, two grips, a cross and two buttons.
                image.rounded((x + 6, y + 12, 18, 11), 5, color);
                image.rounded((x + 5, y + 16, 6, 9), 3, color);
                image.rounded((x + 19, y + 16, 6, 9), 3, color);
                image.rect((x + 9, y + 16, 5, 1), background);
                image.rect((x + 11, y + 14, 1, 5), background);
                image.rect((x + 18, y + 15, 2, 2), background);
                image.rect((x + 20, y + 18, 2, 2), background);
            }
            Control::AndroidMode => {
                use crate::android::MenuMode;
                let (color, background) = match state.android_mode {
                    Some(MenuMode::Active) => (palette().on_accent, palette().accent),
                    Some(MenuMode::Opening) => (palette().accent, palette().button),
                    _ => (palette().muted, palette().panel),
                };
                if background != palette().panel {
                    image.rounded((x, y, w, h), 7, background);
                }
                // The Android robot head with antennae and two eyes.
                for dy in 0..4 {
                    image.rect((x + 8 + dy, y + 9 + dy, 2, 2), color);
                    image.rect((x + 20 - dy, y + 9 + dy, 2, 2), color);
                }
                image.rounded((x + 5, y + 13, 20, 13), 7, color);
                image.rect((x + 5, y + 20, 20, 5), color);
                image.rounded((x + 10, y + 19, 3, 3), 1, background);
                image.rounded((x + 17, y + 19, 3, 3), 1, background);
            }
            Control::Task(_) => {
                // Task buttons are laid out in the same order as `state.tasks`.
                let Some(task) = tasks.next() else {
                    continue;
                };
                image.rounded(
                    (x, y, w, h),
                    7,
                    if task.focused {
                        palette().selected
                    } else {
                        palette().button
                    },
                );
                if task.focused {
                    image.rect((x + 8, y + h - 3, w - 16, 2), palette().accent);
                }
                image.text(
                    font,
                    &task.label,
                    (x + 9, 29, x + w - 6),
                    13.0,
                    if task.focused {
                        palette().ink
                    } else {
                        palette().muted
                    },
                );
            }
            Control::Power if !drew_power && w == 30 => {
                drew_power = true;
                let (cx, cy) = (x + 8, y + 10);
                image.rounded((cx, cy, 14, 14), 7, palette().muted);
                image.rounded((cx + 2, cy + 2, 10, 10), 5, palette().panel);
                image.rect((cx + 5, cy - 2, 4, 7), palette().panel);
                image.rect((cx + 6, cy - 2, 2, 8), palette().muted);
            }
            Control::Settings(_) => {
                let (cx, cy) = (x + 15, y + 17);
                image.rounded((cx - 7, cy - 7, 14, 14), 6, palette().muted);
                image.rect((cx - 2, cy - 9, 4, 18), palette().muted);
                image.rect((cx - 9, cy - 2, 18, 4), palette().muted);
                image.rounded((cx - 4, cy - 4, 8, 8), 4, palette().panel);
            }
            Control::Power => {
                if let Some(battery) = state.battery {
                    draw_battery(&mut image, font, x, y, battery);
                }
            }
            Control::Clock => {
                let color = if state.dnd {
                    palette().muted
                } else {
                    palette().ink
                };
                image.text(font, &state.clock, (x + 6, 30, x + w - 10), 13.0, color);
                if state.unread > 0 {
                    image.rounded((x + w - 8, y + 7, 6, 6), 3, palette().accent);
                }
                if state.night_light {
                    image.rounded((x + w - 8, y + 21, 6, 6), 3, palette().night_light);
                }
            }
            Control::KeyboardLayout => {
                if let Some(layout) = &state.keyboard_layout {
                    image.rounded((x, y + 6, w, h - 12), 6, palette().button);
                    image.text(font, layout, (x + 7, 29, x + w - 3), 12.0, palette().ink);
                }
            }
            Control::Tray(index) => {
                let Some(item) = tray.get(index) else {
                    continue;
                };
                if let Some(icon) = &item.icon {
                    image.blit(icon, (x + 4, y + 8));
                } else {
                    image.rounded((x + 4, y + 8, 18, 18), 5, palette().button);
                    let initial: String = item.title.chars().take(1).collect();
                    image.text(
                        font,
                        &initial.to_uppercase(),
                        (x + 8, 30, x + 22),
                        12.0,
                        palette().ink,
                    );
                }
            }
            Control::Quick(kind) => draw_indicator(&mut image, font, x, y, kind, status),
            _ => {}
        }
    }
    image
}

fn draw_battery(image: &mut paint::Canvas, font: &paint::Fonts, x: i32, y: i32, battery: Battery) {
    let (bx, by) = (x + 4, y + 12);
    let low = battery.percent <= 15 && !battery.charging;
    let color = if low {
        palette().warning
    } else if battery.charging {
        palette().accent
    } else {
        palette().ink
    };
    image.rounded((bx, by, 22, 12), 3, palette().muted);
    image.rounded((bx + 1, by + 1, 20, 10), 2, palette().panel);
    image.rect((bx + 22, by + 4, 2, 4), palette().muted);
    let fill = 18 * i32::from(battery.percent.min(100)) / 100;
    image.rect((bx + 2, by + 2, fill.max(1), 8), color);
    image.text(
        font,
        &format!("{}%", battery.percent),
        (bx + 27, 29, x + 66),
        11.0,
        color,
    );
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
                palette().accent
            } else if status.wifi == Some(true) {
                palette().ink
            } else {
                palette().muted
            };
            image.rounded((left, top + 1, 16, 3), 1, color);
            image.rounded((left + 3, top + 6, 10, 3), 1, color);
            image.rounded((left + 6, top + 11, 4, 4), 2, color);
        }
        Kind::Bluetooth => {
            let color = if status.bluetooth_connected {
                palette().accent
            } else if status.bluetooth == Some(true) {
                palette().ink
            } else {
                palette().muted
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
            let color = if muted {
                palette().muted
            } else {
                palette().ink
            };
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

fn confirm_text(confirm: Confirm) -> (&'static str, &'static str, &'static str) {
    let action = match confirm {
        Confirm::GameMode => {
            return (
                tr("Start game mode?"),
                tr("Projects are saved and their apps closed, except games."),
                tr("Start"),
            )
        }
        Confirm::Power(action) => action,
    };
    match action {
        PowerAction::Logout => (
            tr("Log out?"),
            tr("Open applications will close."),
            tr("Log out"),
        ),
        PowerAction::Reboot => (
            tr("Restart the computer?"),
            tr("Save your work first."),
            tr("Restart"),
        ),
        PowerAction::PowerOff => (
            tr("Shut down the computer?"),
            tr("Save your work first."),
            tr("Shut down"),
        ),
        _ => (tr("Continue?"), "", tr("OK")),
    }
}

fn draw_popup(font: &paint::Fonts, popup: &Menu, sources: &Sources) -> paint::Canvas {
    let (width, height) = popup.size;
    let mut image = paint::Canvas::new(width, height, 2, palette().menu);
    image.rect((0, 0, width, 2), palette().accent);
    if let MenuKind::Confirm(kind) = popup.kind {
        let (title, detail, confirm) = confirm_text(kind);
        image.text(font, title, (16, 34, width - 16), 19.0, palette().ink);
        image.text(font, detail, (16, 66, width - 16), 14.0, palette().muted);
        for (rect, control) in popup.controls(sources) {
            let (text, background) = match control {
                Control::Cancel => (
                    tr("Cancel"),
                    if popup.selected == 0 {
                        palette().selected
                    } else {
                        palette().button
                    },
                ),
                _ => (
                    confirm,
                    if popup.selected == 1 {
                        palette().danger_selected
                    } else {
                        palette().danger
                    },
                ),
            };
            image.rounded(rect, 6, background);
            image.text(
                font,
                text,
                (rect.0 + 9, rect.1 + 22, rect.0 + rect.2 - 4),
                14.0,
                palette().ink,
            );
        }
        return image;
    }
    let title_end = width - 52;
    match &popup.kind {
        MenuKind::Apps => {
            image.text(
                font,
                tr("Applications"),
                (14, 31, title_end),
                18.0,
                palette().ink,
            );
            let field = search_field(width);
            if popup.focused {
                image.rounded(field, 6, palette().accent);
                image.rounded(
                    (field.0 + 1, field.1 + 1, field.2 - 2, field.3 - 2),
                    5,
                    palette().panel,
                );
            } else {
                image.rounded(field, 6, palette().panel);
            }
            let (text, color) = if popup.query.is_empty() {
                (tr("Search apps"), palette().muted)
            } else {
                (popup.query.as_str(), palette().ink)
            };
            image.text(font, text, (19, 61, width - 16), 14.0, color);
            if popup.focused {
                let typed = paint::measure(font, &popup.query, 14.0).round() as i32;
                let caret = (19 + typed).min(width - 18);
                image.rect((caret, 48, 1, 16), palette().ink);
            }
            if popup.results.is_empty() {
                image.text(
                    font,
                    tr("No matching applications"),
                    (17, 105, width - 14),
                    14.0,
                    palette().muted,
                );
            }
        }
        MenuKind::Quick(kind) => {
            image.text(font, kind.title(), (16, 32, title_end), 19.0, palette().ink);
            if let Some(quick) = sources.quick {
                image.text(
                    font,
                    quick.message(*kind),
                    (16, 58, width - 16),
                    13.0,
                    palette().muted,
                );
            }
        }
        MenuKind::Session(project) => {
            image.text(
                font,
                &format!("{} {}", tr("Project"), project + 1),
                (16, 32, title_end),
                19.0,
                palette().ink,
            );
        }
        MenuKind::Task {
            task,
            choose_project,
            ..
        } => {
            let title = if *choose_project {
                tr("Move to project")
            } else {
                &task.label
            };
            image.text(font, title, (16, 32, title_end), 19.0, palette().ink);
        }
        MenuKind::Android => {
            image.text(
                font,
                tr("Android"),
                (16, 32, title_end),
                19.0,
                palette().ink,
            );
        }
        MenuKind::Power => {
            image.text(font, tr("Power"), (16, 32, title_end), 19.0, palette().ink);
        }
        MenuKind::Background(_) => {
            image.text(
                font,
                tr("Desktop"),
                (16, 32, title_end),
                19.0,
                palette().ink,
            );
        }
        MenuKind::Clipboard => {
            image.text(
                font,
                tr("Clipboard history"),
                (16, 32, title_end),
                19.0,
                palette().ink,
            );
            let hint = if sources.clipboard.is_empty() {
                tr("Copied text appears here")
            } else {
                tr("Choose an entry to copy it again")
            };
            image.text(font, hint, (16, 58, width - 16), 13.0, palette().muted);
        }
        MenuKind::Notifications => {
            image.text(
                font,
                &LocalTime::now().date(),
                (16, 32, title_end),
                19.0,
                palette().ink,
            );
            let count = sources.notifications.history_len();
            let text = if count == 0 {
                tr("No notifications").to_owned()
            } else {
                crate::tr!("{count} notifications", count = count)
            };
            image.text(font, &text, (16, 58, width - 16), 13.0, palette().muted);
        }
        MenuKind::TrayMenu(_) => {
            let title = if sources.tray_menu.is_some() {
                tr("Menu")
            } else {
                tr("Loading…")
            };
            image.text(font, title, (16, 32, title_end), 19.0, palette().ink);
        }
        MenuKind::Confirm(_) => {}
    }
    let rows = popup.rows(sources);
    let (first, visible) = popup.page(rows.len());
    let header = popup.header();
    for (slot, index) in (first..(first + visible).min(rows.len())).enumerate() {
        let row = &rows[index];
        let (x, y, w, h) = (10, header + slot as i32 * ROW, width - 20, ROW - 2);
        let selected = popup.selected == index;
        match row.style {
            RowStyle::Separator => {
                image.rect((x + 6, y + h / 2, w - 12, 1), palette().edge);
                continue;
            }
            RowStyle::Slider => {
                let volume = popup
                    .volume_preview
                    .or_else(|| {
                        sources
                            .quick
                            .and_then(|quick| quick.status.audio)
                            .map(|(value, _)| value)
                    })
                    .unwrap_or(0);
                let (left, track) = volume_track(width);
                let filled = track * i32::from(volume.min(100)) / 100;
                image.rounded(
                    (x, y, w, h),
                    6,
                    if selected {
                        palette().selected
                    } else {
                        palette().button
                    },
                );
                image.rounded((left, y + 14, track, 4), 2, palette().edge);
                image.rounded((left, y + 14, filled, 4), 2, palette().accent);
                image.rounded((left + filled - 5, y + 11, 10, 10), 5, palette().accent);
                image.text(
                    font,
                    &format!("{volume}%"),
                    (left + track + 12, y + 21, x + w - 4),
                    13.0,
                    palette().ink,
                );
                continue;
            }
            _ => {}
        }
        let background = match (&row.style, selected) {
            (RowStyle::Danger, true) => palette().danger_selected,
            (RowStyle::Danger, false) => palette().danger,
            (_, true) => palette().selected,
            _ => palette().button,
        };
        image.rounded((x, y, w, h), 6, background);
        let color = match row.style {
            RowStyle::Disabled => palette().muted,
            _ => palette().ink,
        };
        let mut text_end = x + w - 6;
        if let RowStyle::Toggle(on) = row.style {
            let (tx, ty) = (x + w - 44, y + 8);
            image.rounded(
                (tx, ty, 34, 16),
                8,
                if on { palette().accent } else { palette().edge },
            );
            image.rounded(
                (if on { tx + 19 } else { tx + 3 }, ty + 3, 10, 10),
                5,
                if on {
                    palette().on_accent
                } else {
                    palette().muted
                },
            );
            text_end = tx - 8;
        }
        let web_app = matches!(row.control, Some(Control::Launch(_))) && row.detail.is_some();
        if let Some(detail) = row.detail.as_ref().filter(|_| !web_app) {
            let detail_width = paint::measure(font, detail, 11.0) as i32;
            image.text(
                font,
                detail,
                (x + w - detail_width - 10, y + 20, x + w),
                11.0,
                palette().muted,
            );
            text_end = x + w - detail_width - 16;
        }
        let mut text_x = x + 9;
        if let Some(name) = &row.icon {
            match sources.icons.get(name).and_then(Option::as_ref) {
                Some(icon) => image.blit(icon, (x + 7, y + 5)),
                None => image.rounded((x + 7, y + 5, 22, 22), 5, palette().edge),
            }
            text_x = x + 37;
        }
        let baseline = if web_app { 15 } else { 21 };
        image.text(
            font,
            &row.label,
            (text_x, y + baseline, text_end),
            14.0,
            color,
        );
        if let Some(detail) = row.detail.as_ref().filter(|_| web_app) {
            image.text(
                font,
                detail,
                (text_x, y + 28, text_end),
                11.0,
                palette().muted,
            );
        }
    }
    for ((x, y, w, h), control) in popup.controls(sources) {
        let text = match control {
            Control::Cancel => "×",
            Control::Previous => tr("Previous"),
            Control::Next => tr("Next"),
            _ => continue,
        };
        image.rounded((x, y, w, h), 6, palette().button);
        image.text(font, text, (x + 9, y + 20, x + w - 4), 14.0, palette().ink);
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
        wm.seats_changed();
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
        let update_cursor = matches!(
            &event,
            wl_pointer::Event::Enter { .. } | wl_pointer::Event::Motion { .. }
        );
        match event {
            wl_pointer::Event::Enter {
                serial,
                surface,
                surface_x,
                surface_y,
            } => {
                input.surface = Some(surface.id());
                input.location = (surface_x as i32, surface_y as i32);
                input.cursor_serial = Some(serial);
                input.cursor_shape = None;
            }
            wl_pointer::Event::Leave { .. } => {
                input.surface = None;
                input.cursor_serial = None;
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
            } if matches!(button, BTN_LEFT | BTN_RIGHT | BTN_MIDDLE) => {
                let pressed = input.pressed.take();
                let location = input.location;
                let surface = input.surface.clone();
                if button == BTN_RIGHT {
                    if let Some(output) = surface
                        .as_ref()
                        .and_then(|surface| wm.desktop.background_output(surface))
                        .cloned()
                    {
                        if state == wl_pointer::ButtonState::Released {
                            Desktop::queue_control(
                                wm,
                                id,
                                Control::BackgroundMenu(location),
                                Some(output),
                            );
                        }
                        return;
                    }
                }
                if button == BTN_LEFT {
                    if state == wl_pointer::ButtonState::Released {
                        if let Some((_, seat)) = wm.seats.get_mut(id) {
                            seat.boundary_pressed = false;
                        }
                    } else if let Some(output) = surface
                        .as_ref()
                        .and_then(|surface| wm.desktop.background_output(surface))
                        .filter(|output| wm.divider_at(output, location).is_some())
                        .cloned()
                    {
                        if let Some((_, seat)) = wm.seats.get_mut(id) {
                            seat.boundary_pressed = true;
                            wm.pending_actions
                                .push((id.clone(), Action::ResizeBoundary(output, location)));
                            wm.desktop.manager.manage_dirty();
                        }
                        return;
                    }
                }
                if button == BTN_LEFT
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
                let outputs: Vec<(ObjectId, Point)> = wm
                    .outputs
                    .iter()
                    .map(|(id, output)| (id.clone(), output.position))
                    .collect();
                let origin = surface
                    .as_ref()
                    .map_or((0, 0), |surface| wm.desktop.panel_origin(surface, &outputs));
                let global = (origin.0 + location.0, origin.1 + location.1);
                let tray_key = |index: usize| {
                    visible_tray(&wm.desktop.tray)
                        .nth(index)
                        .map(|item| item.key.clone())
                };
                let target = surface
                    .and_then(|surface| wm.desktop.hit(&surface, location))
                    .and_then(|(control, output)| {
                        let mapped = match (button, control) {
                            (BTN_RIGHT, Control::Launch(index))
                                if wm
                                    .desktop
                                    .launcher_app(index)
                                    .is_some_and(|app| app.pwa_profile().is_some()) =>
                            {
                                Control::LaunchElsewhere(index)
                            }
                            (BTN_RIGHT, Control::Project(project)) => Control::SessionMenu(project),
                            (BTN_RIGHT, Control::AndroidMode) => Control::AndroidMenu,
                            (BTN_RIGHT, Control::Tray(index)) => Control::TrayMenu {
                                key: tray_key(index)?,
                            },
                            (BTN_MIDDLE, Control::Tray(index)) => Control::TraySecondary {
                                key: tray_key(index)?,
                                x: global.0,
                                y: global.1,
                            },
                            (BTN_RIGHT, Control::Task(task)) => Control::TaskMenu(task),
                            (BTN_MIDDLE, Control::Task(task)) => Control::TaskClose(task),
                            (BTN_MIDDLE, Control::NotificationAction(id, _)) => {
                                Control::NotificationClose(id)
                            }
                            (BTN_LEFT, Control::Tray(index)) => Control::TrayActivate {
                                key: tray_key(index)?,
                                x: global.0,
                                y: global.1,
                            },
                            (BTN_LEFT, control) => control,
                            (BTN_RIGHT, Control::NotificationAction(id, _)) => {
                                Control::NotificationClose(id)
                            }
                            _ => return None,
                        };
                        Some((mapped, output))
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
                let on_popup = wm.desktop.popup.as_ref().is_some_and(|popup| {
                    !matches!(popup.kind, MenuKind::Confirm(_))
                        && input.surface.as_ref() == Some(&popup.layer.surface.id())
                });
                if on_popup {
                    let sources = Sources {
                        apps: &wm.desktop.apps,
                        app_locations: &wm.desktop.app_locations,
                        quick: Some(&wm.desktop.quick),
                        notifications: &wm.desktop.notifications,
                        clipboard: &wm.desktop.clipboard_view,
                        tray_menu: wm.desktop.tray_menu.as_ref(),
                        can_hibernate: wm.desktop.can_hibernate,
                        night_light: wm.desktop.night_light,
                        icons: &wm.desktop.icons,
                        game_mode: wm.desktop.game_mode,
                        android_mode: wm.desktop.android_mode,
                    };
                    if let Some(popup) = wm.desktop.popup.as_mut() {
                        popup.advance(if value > 0.0 { 1 } else { -1 }, &sources);
                    }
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
                let tray = visible_tray(&wm.desktop.tray).count();
                let over = wm.desktop.screens.values().any(|screen| {
                    input.surface.as_ref() == Some(&screen.panel.surface.id())
                        && screen.drawn.as_ref().is_some_and(|drawn| {
                            over_projects(
                                &panel_buttons(screen.size.0, can_exit, &drawn.state, tray),
                                input.location.0,
                            )
                        })
                });
                let steps = input.project_scroll.frame(over);
                if steps != 0 {
                    wm.pending_actions
                        .push((id.clone(), Action::StepProject(steps)));
                    wm.desktop.manager.manage_dirty();
                }
            }
            _ => {}
        }
        if update_cursor {
            Desktop::update_cursor(wm, id);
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
            wl_keyboard::Event::Enter { surface, .. } => {
                wm.desktop.set_menu_focused(id, &surface.id(), true);
            }
            wl_keyboard::Event::Leave { surface, .. } => {
                wm.desktop.set_menu_focused(id, &surface.id(), false);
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
    use super::*;

    #[test]
    fn keyboard_reads_keymap_from_start_even_when_fd_is_at_end() {
        if xkb::xkbcommon_option().is_none() {
            return;
        }
        let keymap = c"xkb_keymap {
            xkb_keycodes { minimum = 8; maximum = 255; <AC01> = 38; };
            xkb_types { type \"ONE_LEVEL\" { modifiers = None; }; };
            xkb_compatibility {};
            xkb_symbols { key <AC01> { [ a ] }; };
        };"
        .to_bytes_with_nul();
        let fd = rustix::fs::memfd_create("kawarawm-test-keymap", rustix::fs::MemfdFlags::CLOEXEC)
            .unwrap();
        let mut file = File::from(fd);
        file.write_all(keymap).unwrap();

        let keyboard = KeyboardState::read(file.into(), keymap.len() as u32).unwrap();
        assert_eq!(keyboard.key(30), (keysyms::a, Some('a')));
    }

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

    fn state(tasks: usize, battery: bool) -> PanelState {
        PanelState {
            active: 0,
            occupied: [false; PROJECT_COUNT],
            urgent: [false; PROJECT_COUNT],
            layout: LayoutKind::Grid,
            tasks: (0..tasks)
                .map(|index| Task {
                    id: ObjectId::null(),
                    label: format!("task {index}"),
                    focused: index == 0,
                    maximized: false,
                    floating: false,
                })
                .collect(),
            clock: "12:00".into(),
            battery: battery.then_some(Battery {
                percent: 50,
                charging: false,
                full: false,
            }),
            keyboard_layout: None,
            unread: 0,
            dnd: false,
            night_light: false,
            game_mode: false,
            android_mode: None,
        }
    }

    #[test]
    fn panel_buttons_never_overlap() {
        for width in [120, 300, 520, 800, 1280, 3840] {
            for tasks in [0, 1, 5, 30] {
                let mut state = state(tasks, true);
                for android_mode in [None, Some(crate::android::MenuMode::Available)] {
                    state.android_mode = android_mode;
                    let buttons = panel_buttons(width, true, &state, 3);
                    for (index, ((x, y, w, h), control)) in buttons.iter().enumerate() {
                        assert!(*x >= 0 && x + w <= width, "{width} {control:?}");
                        for ((ox, oy, ow, oh), other) in &buttons[..index] {
                            let apart =
                                x + w <= *ox || ox + ow <= *x || y + h <= *oy || oy + oh <= *y;
                            assert!(apart, "{width}/{tasks}: {control:?} overlaps {other:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn android_mode_adds_a_button_next_to_game_mode() {
        let mut state = state(2, false);
        let disabled = panel_buttons(1280, true, &state, 0);
        assert!(!disabled
            .iter()
            .any(|(_, control)| *control == Control::AndroidMode));
        state.android_mode = Some(crate::android::MenuMode::Available);
        for width in [800, 1280] {
            let buttons = panel_buttons(width, true, &state, 0);
            assert!(
                buttons.windows(2).any(|pair| {
                    let [((game_x, _, game_w, _), game), ((android_x, _, _, _), android)] = pair
                    else {
                        return false;
                    };
                    *game == Control::GameMode
                        && *android == Control::AndroidMode
                        && android_x - game_x - game_w == 4
                }),
                "{width}"
            );
        }
    }
}

/// Renders the panel, popups and notifications to PNG files for visual review:
/// `KAWARAWM_PREVIEW_DIR=/tmp/previews cargo test render_previews -- --ignored`
#[cfg(test)]
mod previews {
    use super::*;

    fn save(canvas: &paint::Canvas, path: &std::path::Path) {
        let file = File::create(path).unwrap();
        let mut encoder = png::Encoder::new(file, canvas.width as u32, canvas.height as u32);
        encoder.set_color(png::ColorType::Rgba);
        let mut writer = encoder.write_header().unwrap();
        let rgba: Vec<u8> = canvas
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| {
                let value = u32::from_ne_bytes(*p);
                [(value >> 16) as u8, (value >> 8) as u8, value as u8, 255]
            })
            .collect();
        writer.write_image_data(&rgba).unwrap();
    }

    #[test]
    #[ignore]
    fn render_previews() {
        let Some(dir) = std::env::var_os("KAWARAWM_PREVIEW_DIR").map(PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        if std::env::var_os("KAWARAWM_PREVIEW_THEME").is_some_and(|theme| theme == "light") {
            LIGHT_THEME.store(true, Ordering::Relaxed);
        }
        save(
            &paint::background(LIGHT_THEME.load(Ordering::Relaxed)),
            &dir.join("wallpaper.png"),
        );
        let font = paint::load_font().unwrap();
        let mut state = PanelState {
            active: 1,
            occupied: [true, true, false, true, false, false, false, false, false],
            urgent: [false, false, false, true, false, false, false, false, false],
            layout: LayoutKind::Master,
            tasks: vec![
                Task {
                    id: ObjectId::null(),
                    label: "README.md — Visual Studio Code".into(),
                    focused: true,
                    maximized: false,
                    floating: false,
                },
                Task {
                    id: ObjectId::null(),
                    label: "~ : foot".into(),
                    focused: false,
                    maximized: false,
                    floating: false,
                },
            ],
            clock: LocalTime::now().panel(false),
            battery: Some(Battery {
                percent: 64,
                charging: true,
                full: false,
            }),
            keyboard_layout: Some("jp".into()),
            unread: 2,
            dnd: false,
            night_light: true,
            game_mode: false,
            android_mode: Some(crate::android::MenuMode::Available),
        };
        let status = Status {
            wifi: Some(true),
            wifi_connected: true,
            bluetooth: Some(true),
            bluetooth_connected: false,
            audio: Some((45, false)),
        };
        let tray = vec![
            tray::Item {
                key: "a".into(),
                title: "Network".into(),
                icon: Some(Rgba {
                    width: 36,
                    height: 36,
                    pixels: [140, 228, 213, 255].repeat(36 * 36),
                }),
                has_menu: true,
                item_is_menu: false,
                passive: false,
            },
            tray::Item {
                key: "b".into(),
                title: "Steam".into(),
                icon: None,
                has_menu: true,
                item_is_menu: false,
                passive: false,
            },
        ];
        save(
            &draw_panel(&font, 1600, true, &state, &status, &tray),
            &dir.join("panel.png"),
        );
        state.tasks.clear();
        save(
            &draw_panel(&font, 900, true, &state, &status, &tray),
            &dir.join("panel-narrow.png"),
        );

        let toast = Notification {
            id: 1,
            app_name: "Firefox".into(),
            summary: "ダウンロードが完了しました".into(),
            body: "kawara-wm-0.1.0.tar.gz (2.4 MB) を保存しました。クリックするとフォルダーを開きます。".into(),
            actions: vec![("default".into(), "".into()), ("open".into(), "開く".into()), ("dismiss".into(), "閉じる".into())],
            urgency: Urgency::Normal,
            value: None,
            desktop_entry: None,
            transient: false,
            timeout: None,
            internal: false,
        };
        save(&draw_toast(&font, &toast), &dir.join("toast.png"));
        let osd = Notification {
            id: 2,
            app_name: String::new(),
            summary: "音量".into(),
            body: String::new(),
            actions: Vec::new(),
            urgency: Urgency::Low,
            value: Some(65),
            desktop_entry: None,
            transient: true,
            timeout: None,
            internal: true,
        };
        save(&draw_toast(&font, &osd), &dir.join("osd.png"));

        let mut notifications = Notifications::default();
        notifications.add(toast, Instant::now());
        let clipboard = vec![
            "cargo test -- --ignored".to_owned(),
            "https://codeberg.org/river/river".to_owned(),
            "日本語のテキストもコピーできます".to_owned(),
        ];
        let menu = (
            "a".to_owned(),
            vec![
                tray::MenuItem {
                    id: 1,
                    label: "Wi-Fi を有効にする".into(),
                    enabled: true,
                    separator: false,
                    depth: 0,
                    toggle: Some(true),
                },
                tray::MenuItem {
                    id: 2,
                    label: String::new(),
                    enabled: true,
                    separator: true,
                    depth: 0,
                    toggle: None,
                },
                tray::MenuItem {
                    id: 3,
                    label: "接続を編集…".into(),
                    enabled: true,
                    separator: false,
                    depth: 0,
                    toggle: None,
                },
                tray::MenuItem {
                    id: 4,
                    label: "VPN".into(),
                    enabled: false,
                    separator: false,
                    depth: 1,
                    toggle: None,
                },
            ],
        );
        let kinds = [
            (MenuKind::Power, "power.png", 280),
            (MenuKind::Notifications, "notifications.png", 420),
            (MenuKind::Clipboard, "clipboard.png", 420),
            (MenuKind::TrayMenu("a".into()), "tray-menu.png", 420),
            (
                MenuKind::Confirm(Confirm::Power(PowerAction::PowerOff)),
                "confirm.png",
                360,
            ),
            (
                MenuKind::Confirm(Confirm::GameMode),
                "confirm-game.png",
                360,
            ),
        ];
        for (kind, name, width) in kinds {
            let sources = Sources {
                apps: &[],
                app_locations: &HashMap::new(),
                quick: None,
                notifications: &notifications,
                clipboard: &clipboard,
                tray_menu: Some(&menu),
                can_hibernate: false,
                night_light: Some(true),
                icons: &HashMap::new(),
                game_mode: false,
                android_mode: None,
            };
            let mut popup = Menu {
                kind: kind.clone(),
                anchor: 0,
                query: String::new(),
                results: Vec::new(),
                selected: 1,
                dirty: true,
                size: (width, 0),
                volume_preview: None,
                focused: false,
            };
            let rows = popup.rows(&sources).len();
            popup.size.1 = match kind {
                MenuKind::Confirm(_) => 148,
                _ => {
                    popup.header() + rows.clamp(1, 9) as i32 * ROW + if rows > 9 { 48 } else { 14 }
                }
            };
            save(&draw_popup(&font, &popup, &sources), &dir.join(name));
        }
    }
}
