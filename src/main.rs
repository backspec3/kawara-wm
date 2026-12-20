mod android;
mod apps;
mod autostart;
mod bus;
mod clipboard;
mod clock;
mod config;
mod desktop;
mod events;
mod gamma;
mod icons;
mod idle;
mod image;
mod input;
mod launches;
mod locale;
mod lockscreen;
mod log;
mod media;
mod notify;
mod paint;
mod power;
mod protocol;
mod quick;
mod screenshot;
mod session;
mod settings;
mod sound;
mod state;
mod tiling;
mod transition;
mod tray;
mod watch;

use config::{Chord, Config};
use desktop::{Control, Desktop, PanelState, Task, Wallpaper, PANEL_HEIGHT};
use events::{Event, Events, OsdKind};
use session::{Autosave, Placement, Restore, RestoreProgress, Session};
use tiling::{tiles, LayoutKind, Tile};
use transition::{step_project, Direction, Frame, Transition};

use protocol::{
    layer_shell::{
        river_layer_shell_output_v1::{self, RiverLayerShellOutputV1},
        river_layer_shell_seat_v1::{self, RiverLayerShellSeatV1},
        river_layer_shell_v1::RiverLayerShellV1,
    },
    window_management::{
        river_node_v1::RiverNodeV1,
        river_output_v1::{self, RiverOutputV1},
        river_pointer_binding_v1::{self, RiverPointerBindingV1},
        river_seat_v1::{self, Modifiers, RiverSeatV1},
        river_window_manager_v1::{self, RiverWindowManagerV1},
        river_window_v1::{self, Capabilities, Edges, RiverWindowV1},
    },
    xkb_bindings::{
        river_xkb_binding_v1::{self, RiverXkbBindingV1},
        river_xkb_bindings_v1::RiverXkbBindingsV1,
    },
};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    env,
    error::Error,
    fs, io,
    path::PathBuf,
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};
use wayland_client::{
    backend::{ObjectId, WaylandError},
    globals::{registry_queue_init, GlobalList},
    protocol::{wl_callback, wl_output, wl_registry},
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
};

type Point = (i32, i32);
type Clip = (i32, i32, i32, i32);
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const PROJECT_COUNT: usize = 9;
const VISIBLE_MARGIN: i32 = 32;
const OSD_BASE_ID: u32 = 0x7fff_fff0;
/// How long after a window first appears its own maximize requests are treated as restoring
/// a remembered state rather than as the user's choice.
const RESTORE_GRACE: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenshotKind {
    Output,
    Area,
    Window,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAction {
    Lock,
    Logout,
    Suspend,
    Hibernate,
    Reboot,
    PowerOff,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKey {
    VolumeUp,
    VolumeDown,
    Mute,
    MicMute,
    BrightnessUp,
    BrightnessDown,
    PlayPause,
    Next,
    Previous,
    Stop,
}

struct Window {
    handle: RiverWindowV1,
    node: RiverNodeV1,
    parent: Option<ObjectId>,
    app_id: Option<String>,
    title: String,
    identifier: Option<String>,
    /// The creation sequence stays fixed when the window is reordered or moved.
    arrival: u64,
    order: u64,
    slot: Option<usize>,
    dimensions: Point,
    floating_dimensions: Point,
    limits: SizeLimits,
    maximized: bool,
    fullscreen: bool,
    floating: bool,
    /// Whether the window has been shown at a real size yet.
    mapped: bool,
    /// When the window was first shown at a real size.
    mapped_at: Option<Instant>,
    /// Whether the user has clicked or touched the window since it appeared.
    interacted: bool,
    arrangement: Arrangement,
    rendered_clip: Clip,
    focused_border: bool,
    project: usize,
    output: Option<ObjectId>,
    offset: Point,
    positioned: bool,
    shown: bool,
}

impl Window {
    fn layout_order(&self) -> (usize, u64) {
        (self.slot.unwrap_or(usize::MAX), self.order)
    }

    fn restore_for_resize(&mut self, output: &Output, pointer: Option<Point>) {
        if self.maximized {
            self.maximized = false;
            self.handle.inform_unmaximized();
        }
        if self.fullscreen {
            self.fullscreen = false;
            self.handle.inform_not_fullscreen();
        }
        let area = output.work_area();
        if self.floating_dimensions.0 <= 0 || self.floating_dimensions.1 <= 0 {
            self.floating_dimensions = android::windowed_size(area.size);
        }
        let (x, y) = pointer.unwrap_or_else(|| {
            output.position_at((
                area.offset.0 + area.size.0 / 2,
                area.offset.1 + area.size.1 / 2,
            ))
        });
        self.offset = output.clamp_offset(output.offset_at((
            x.saturating_sub(self.floating_dimensions.0 / 2),
            y.saturating_sub(self.floating_dimensions.1 / 2),
        )));
        self.floating = true;
        self.positioned = true;
        self.slot = None;
    }

    fn show(&mut self, visible: bool) {
        if visible == self.shown {
            return;
        }
        if visible {
            self.handle.show();
        } else {
            self.handle.hide();
        }
        self.shown = visible;
    }
}

#[derive(PartialEq, Eq, Debug)]
enum Arrangement {
    Floating,
    Tiled(Tile),
    Maximized(Tile),
    Fullscreen(ObjectId),
}

#[derive(Default)]
struct SizeLimits {
    min: Point,
    max: Point,
}

impl SizeLimits {
    fn clamp(&self, (width, height): Point) -> Point {
        let axis = |requested: i32, min: i32, max: i32| {
            let min = if min > 0 { min } else { 48 };
            let max = if max > 0 { max.max(min) } else { i32::MAX };
            requested.clamp(min, max)
        };
        (
            axis(width, self.min.0, self.max.0),
            axis(height, self.min.1, self.max.1),
        )
    }
}

enum WindowRequest {
    Maximize(bool),
    Fullscreen(Option<ObjectId>),
    Unfullscreen,
}

struct Output {
    handle: RiverOutputV1,
    wl_output: Option<wl_output::WlOutput>,
    layer: Option<RiverLayerShellOutputV1>,
    name: Option<String>,
    position: Point,
    dimensions: Point,
    non_exclusive: Option<Tile>,
}

impl Output {
    fn monitor(&self) -> session::Monitor {
        session::Monitor {
            name: self.name.clone(),
            position: self.position,
        }
    }

    fn contains(&self, (x, y): Point) -> bool {
        let (left, top) = self.position;
        let (width, height) = self.dimensions;
        x >= left && x < left.saturating_add(width) && y >= top && y < top.saturating_add(height)
    }

    fn clamp_offset(&self, (x, y): Point) -> Point {
        let (width, height) = self.dimensions;
        let top = PANEL_HEIGHT.min((height - 1).max(0));
        (
            x.clamp(0, (width - VISIBLE_MARGIN).max(0)),
            y.clamp(top, (height - VISIBLE_MARGIN).max(top)),
        )
    }

    fn position_at(&self, (x, y): Point) -> Point {
        (
            self.position.0.saturating_add(x),
            self.position.1.saturating_add(y),
        )
    }

    fn offset_at(&self, (x, y): Point) -> Point {
        (
            x.saturating_sub(self.position.0),
            y.saturating_sub(self.position.1),
        )
    }

    /// The area below the panel and outside layer-shell exclusive zones, in output coordinates.
    fn work_area(&self) -> Tile {
        let width = self.dimensions.0.max(1);
        let height = self.dimensions.1.max(1);
        let top = PANEL_HEIGHT.min(height - 1);
        let base = Tile {
            offset: (0, top),
            size: (width, height - top),
        };
        self.non_exclusive
            .and_then(|area| {
                base.intersect(Tile {
                    offset: (
                        area.offset.0 - self.position.0,
                        area.offset.1 - self.position.1,
                    ),
                    size: area.size,
                })
            })
            .unwrap_or(base)
    }
}

struct Drag {
    window: ObjectId,
    output: ObjectId,
    origin: Point,
    resize: Option<Resize>,
    layout_move: Option<LayoutDrag>,
}

struct LayoutDrag {
    /// Global pointer position when the drag started.
    start: Point,
    delta: Point,
    swap_tiles: bool,
}

impl Drag {
    fn offset(&self, (dx, dy): Point) -> Point {
        (
            self.origin.0.saturating_add(dx),
            self.origin.1.saturating_add(dy),
        )
    }
}

struct TileResize {
    output: ObjectId,
    project: usize,
    layout: (LayoutKind, f32),
    area: Tile,
    count: usize,
    divider: tiling::Divider,
    delta: Point,
    applied: Point,
}

struct Resize {
    edges: Edges,
    origin_size: Point,
    last_size: Point,
    delta: Point,
}

impl Resize {
    fn update(&mut self, window: &mut Window, origin: Point) {
        let (dx, dy) = self.delta;
        let (width, height) = self.origin_size;
        let change_x = if self.edges.contains(Edges::Left) {
            dx.saturating_neg()
        } else if self.edges.contains(Edges::Right) {
            dx
        } else {
            0
        };
        let change_y = if self.edges.contains(Edges::Top) {
            dy.saturating_neg()
        } else if self.edges.contains(Edges::Bottom) {
            dy
        } else {
            0
        };
        let next = window.limits.clamp((
            width.saturating_add(change_x),
            height.saturating_add(change_y),
        ));
        let next = (
            if self.edges.intersects(Edges::Left | Edges::Right) {
                next.0
            } else {
                width
            },
            if self.edges.intersects(Edges::Top | Edges::Bottom) {
                next.1
            } else {
                height
            },
        );
        if next != self.last_size {
            window.handle.propose_dimensions(next.0, next.1);
            window.floating_dimensions = next;
            self.last_size = next;
            window.offset = (
                if self.edges.contains(Edges::Left) {
                    origin.0.saturating_add(width.saturating_sub(next.0))
                } else {
                    origin.0
                },
                if self.edges.contains(Edges::Top) {
                    origin.1.saturating_add(height.saturating_sub(next.1))
                } else {
                    origin.1
                },
            );
        }
    }
}

struct PendingDrag {
    window: ObjectId,
    edges: Option<Edges>,
    /// A modifier resize may fall back to floating when the tile has no shared edge.
    float_tiled: bool,
}

#[derive(Default)]
struct Seat {
    hovered: Option<ObjectId>,
    pointer: Option<Point>,
    focused: Option<ObjectId>,
    shell_focused: Option<ObjectId>,
    last_focus: [Option<ObjectId>; PROJECT_COUNT],
    pending_drag: Option<PendingDrag>,
    drag: Option<Drag>,
    tile_resize: Option<TileResize>,
    boundary_pressed: bool,
    released_drag: bool,
    pointer_bindings: Vec<RiverPointerBindingV1>,
    android_pointer_bindings: Option<[RiverPointerBindingV1; 2]>,
    android_pointer_bindings_enabled: bool,
    key_bindings: Vec<RiverXkbBindingV1>,
    layer: Option<RiverLayerShellSeatV1>,
    layer_focus: bool,
    cursor_set: bool,
}

enum PointerAction {
    Close,
    Move,
    Resize,
}

/// How long after windows change the placement is written for the next login. Changes in
/// between are written together.
const AUTOSAVE_DELAY: Duration = Duration::from_secs(30);
/// After choosing log out, restart or power off, windows close one by one; keep the placement
/// saved at that moment instead of overwriting it with the half-closed session.
const AUTOSAVE_HOLD: Duration = Duration::from_secs(120);
/// Waits for displays, seats and autostarted windows before opening the previous session.
const LOGIN_RESTORE_DELAY: Duration = Duration::from_secs(2);
/// Give an app time to map more of its own session windows before launching it again.
const RESTORE_WINDOW_SETTLE: Duration = Duration::from_secs(1);

/// The previous session's projects, restored one after another at login.
struct LoginRestore {
    start: Instant,
    projects: VecDeque<(usize, Session)>,
    active_project: usize,
    progress: Option<RestoreProgress>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SessionAction {
    Save,
    Restore,
    Close,
}

#[derive(Clone, Debug)]
enum Action {
    Focus(ObjectId),
    Close(ObjectId),
    SwitchProject(usize),
    StepProject(i32),
    SendToProject(usize),
    NextOutput,
    CloseFocused,
    CycleWindow,
    ToggleMaximize,
    ToggleFullscreen,
    ToggleFloating,
    ProjectSession(SessionAction),
    Desktop(Control, Option<ObjectId>),
    Spawn(String),
    /// Open a folder (the home folder when unset) in the file manager.
    OpenFolder(Option<PathBuf>),
    FocusDir(Dir),
    SwapDir(Dir),
    Promote,
    NextLayout,
    SetLayout(LayoutKind),
    MasterRatio(i32),
    ResizeBoundary(ObjectId, Point),
    Power(PowerAction),
    Screenshot(ScreenshotKind),
    Media(MediaKey),
    NightLight,
    GameMode,
    AndroidMode,
    KeyboardLayout,
    DismissNotifications,
    ReloadConfig,
}

struct AndroidOpening {
    attempt: Instant,
    origin: Option<usize>,
    project: usize,
    view: android::View,
    seat: ObjectId,
    deadline: Option<Instant>,
}

struct Wm {
    manager: RiverWindowManagerV1,
    keyboard: RiverXkbBindingsV1,
    qh: QueueHandle<Wm>,
    desktop: Desktop,
    config: Config,
    bindings: BTreeMap<Chord, Action>,
    rebind: bool,
    border: (u32, u32, u32, i32),
    events: Events,
    event_queue: Receiver<Event>,
    settings_window: Option<std::sync::mpsc::Sender<serde_json::Value>>,
    settings_requests: Vec<settings::Message>,
    settings_preview: bool,
    android_status: Option<android::Status>,
    android_busy: Option<android::Operation>,
    android_progress: Option<&'static str>,
    android_error: Option<String>,
    android_messages: Vec<android::Message>,
    android_opening: Option<AndroidOpening>,
    android_active: Option<android::DedicatedView>,
    android_windowed: Option<ObjectId>,
    android_parked: Option<ObjectId>,
    /// The configuration file and its text before the display page saved, restored when
    /// wlr-randr refuses the new settings.
    display_rollback: Option<(PathBuf, String)>,
    session_bus: Option<bus::Session>,
    system_bus: Option<bus::System>,
    idle: idle::Idle,
    night_light: gamma::NightLight,
    clipboard: clipboard::Clipboard,
    input: input::Input,
    layer_shell: Option<RiverLayerShellV1>,
    launch_focus: Option<(ObjectId, Instant)>,
    windows: HashMap<ObjectId, Window>,
    outputs: Vec<(ObjectId, Output)>,
    seats: HashMap<ObjectId, (RiverSeatV1, Seat)>,
    pending_windows: Vec<ObjectId>,
    window_requests: Vec<(ObjectId, WindowRequest)>,
    next_window_order: u64,
    pending_actions: Vec<(ObjectId, Action)>,
    new_seats: Vec<ObjectId>,
    stack: Vec<ObjectId>,
    restack: bool,
    active_project: usize,
    layouts: [(LayoutKind, f32); PROJECT_COUNT],
    tile_profiles: [Vec<session::TileProfile>; PROJECT_COUNT],
    dividers: HashMap<(ObjectId, usize), (usize, Vec<tiling::Divider>)>,
    urgent: [bool; PROJECT_COUNT],
    restore: Option<Restore>,
    animations: bool,
    transition: Option<Transition>,
    transition_front: Option<usize>,
    next_frame: Option<Instant>,
    timer_requested: bool,
    clock: String,
    clock_deadline: Instant,
    battery: Option<power::Battery>,
    battery_deadline: Instant,
    dbus_inhibited: bool,
    locked: bool,
    lock_started: Option<Instant>,
    sleep_release: Option<Instant>,
    applied_outputs: HashSet<String>,
    saved_state: Option<state::RuntimeState>,
    written_state: String,
    /// When to write the autosave; nothing is scheduled while windows stay as they are.
    autosave_deadline: Option<Instant>,
    /// The last autosave, without desktop file ids, to notice changes cheaply.
    autosaved: String,
    login_restore: Option<LoginRestore>,
    internal_actions: HashMap<u32, PathBuf>,
    game_mode: bool,
    finished: bool,
}

impl Wm {
    fn request_manage(&self) {
        self.manager.manage_dirty();
    }

    fn report_error(&mut self, message: String) {
        self.desktop.error(io::Error::other(message));
        self.request_manage();
    }

    fn family_root(&self, mut id: ObjectId) -> ObjectId {
        while let Some(parent) = self
            .windows
            .get(&id)
            .and_then(|window| window.parent.as_ref())
        {
            if !self.windows.contains_key(parent) {
                break;
            }
            id = parent.clone();
        }
        id
    }

    fn family(&self, id: &ObjectId) -> Vec<ObjectId> {
        let root = self.family_root(id.clone());
        self.stack
            .iter()
            .filter(|member| self.family_root((*member).clone()) == root)
            .cloned()
            .collect()
    }

    fn is_visible(&self, id: &ObjectId) -> bool {
        self.windows
            .get(id)
            .is_some_and(|window| window.project == self.active_project && window.output.is_some())
            && !self.is_android_parked(id)
    }

    fn output_named(&self, name: &str) -> Option<ObjectId> {
        self.outputs
            .iter()
            .find(|(_, output)| output.name.as_deref() == Some(name))
            .map(|(id, _)| id.clone())
    }

    fn primary_output(&self) -> Option<ObjectId> {
        self.config
            .display
            .primary
            .as_deref()
            .and_then(|name| self.output_named(name))
    }

    fn default_output(&self) -> Option<ObjectId> {
        self.primary_output()
            .or_else(|| self.outputs.first().map(|(id, _)| id.clone()))
    }

    fn game_output(&self, app_id: Option<&str>) -> Option<ObjectId> {
        let game = &self.config.game_mode;
        let name = game
            .output
            .as_deref()
            .filter(|_| game.matches_game(app_id))?;
        self.output_named(name)
    }

    fn place_new_windows(&mut self) {
        if self.pending_windows.is_empty() {
            return;
        }
        // Connector names arrive through wl_output after River announces its outputs.
        if self
            .outputs
            .iter()
            .any(|(_, output)| output.wl_output.is_some() && output.name.is_none())
        {
            return;
        }
        let preferred_output = self
            .primary_output()
            .or_else(|| {
                self.outputs
                    .iter()
                    .find(|(_, output)| {
                        self.seats
                            .values()
                            .filter_map(|(_, seat)| seat.pointer)
                            .any(|point| output.contains(point))
                    })
                    .map(|(id, _)| id.clone())
            })
            .or_else(|| self.outputs.first().map(|(id, _)| id.clone()));

        let mut games = Vec::new();
        for id in std::mem::take(&mut self.pending_windows) {
            if !self.windows.contains_key(&id) {
                continue;
            }
            let root = self.family_root(id.clone());
            let mut output = self.windows[&root]
                .output
                .clone()
                .or_else(|| preferred_output.clone());
            let mut fullscreen = false;
            let mut rule_focus = true;
            if root == id {
                let saved = self.windows[&id].identifier.clone().and_then(|identifier| {
                    self.saved_state
                        .as_mut()
                        .and_then(|state| state.windows.remove(&identifier))
                });
                if let Some(saved) = saved {
                    if let Some(named) = saved
                        .output
                        .as_deref()
                        .and_then(|name| self.output_named(name))
                    {
                        output = Some(named);
                    }
                    let window = self.windows.get_mut(&id).unwrap();
                    window.project = saved.project.min(PROJECT_COUNT - 1);
                    window.slot = saved.slot;
                    window.order = saved.order;
                    window.floating = saved.floating;
                    if saved.maximized {
                        window.maximized = true;
                        window.handle.inform_maximized();
                    }
                    if let Some(offset) = saved.offset {
                        window.offset = offset;
                        window.positioned = true;
                    }
                    if let Some(size) = saved.size {
                        window.floating_dimensions = size;
                    }
                    rule_focus = false;
                } else {
                    let (app_id, title) = {
                        let window = &self.windows[&id];
                        (window.app_id.clone(), window.title.clone())
                    };
                    if let Some(game_output) = self.game_output(app_id.as_deref()) {
                        output = Some(game_output);
                    }
                    // Many games fail to start when told to take a tile's size, so in game
                    // mode new windows float at the size they choose. A rule may still tile.
                    if app_id.as_deref() == Some(settings::APP_ID) || self.game_mode {
                        self.windows.get_mut(&id).unwrap().floating = true;
                    }
                    if self.config.game_mode.steam_rules {
                        let window = self.windows.get_mut(&id).unwrap();
                        if config::is_steam_game(app_id.as_deref()) {
                            window.project = self.config.game_mode.project - 1;
                            games.push((id.clone(), window.project));
                            rule_focus = false;
                        } else if config::is_steam_popup(app_id.as_deref(), &title) {
                            window.floating = true;
                        }
                    }
                    let rules: Vec<_> = self
                        .config
                        .rules
                        .iter()
                        .filter(|rule| rule.matches(app_id.as_deref(), &title))
                        .cloned()
                        .collect();
                    for rule in rules {
                        if let Some(named) = rule
                            .output
                            .as_deref()
                            .and_then(|name| self.output_named(name))
                        {
                            output = Some(named);
                        }
                        let window = self.windows.get_mut(&id).unwrap();
                        if let Some(project) = rule.project {
                            window.project = project - 1;
                            rule_focus = window.project == self.active_project;
                        }
                        if let Some(floating) = rule.floating {
                            window.floating = floating;
                        }
                        if let Some([width, height]) = rule.size {
                            window.floating_dimensions = (width.max(1), height.max(1));
                        }
                        if rule.maximized == Some(true) && !window.maximized {
                            window.maximized = true;
                            window.handle.inform_maximized();
                        }
                        fullscreen |= rule.fullscreen == Some(true);
                    }
                }
            }
            let window = self.windows.get_mut(&id).unwrap();
            if let Some(opening) = self
                .android_opening
                .as_ref()
                .filter(|_| root == id && android::is_home(window.app_id.as_deref()))
            {
                window.project = opening.project;
                window.floating = opening.view == android::View::Dedicated;
                rule_focus = false;
            }
            window.output = output;
            window.handle.use_csd();
            window
                .handle
                .set_capabilities(Capabilities::Maximize | Capabilities::Fullscreen);
            if root != id || window.output.is_none() {
                window.handle.propose_dimensions(0, 0);
            } else if window.floating {
                // A window that starts floating keeps the initial Floating arrangement, so
                // arrange_windows never configures it; propose its size here.
                let (width, height) = window.floating_dimensions;
                window.handle.propose_dimensions(width, height);
            }
            if fullscreen {
                self.window_requests
                    .push((id.clone(), WindowRequest::Fullscreen(None)));
            }
            if root == id && rule_focus && self.is_visible(&id) {
                if let Some((seat, started)) = self.launch_focus.take() {
                    if started.elapsed() < Duration::from_secs(8) && self.seats.contains_key(&seat)
                    {
                        self.focus(&seat, Some(id.clone()));
                    }
                }
            }
            self.stack.push(id);
            self.restack = true;
        }
        // Show a game that just started and give it the keyboard.
        for (id, project) in games {
            if !self.windows.contains_key(&id) {
                continue;
            }
            for (_, state) in self.seats.values_mut() {
                state.last_focus[project] = Some(id.clone());
                if state.focused.is_some() {
                    state.focused = None;
                }
            }
            self.switch_project(project);
            self.restore_focus();
        }
    }

    fn sync_window_assignments(&mut self) {
        let fallback = self.default_output();
        let assignments: Vec<_> = self
            .stack
            .iter()
            .map(|id| {
                let root = self.family_root(id.clone());
                let root = &self.windows[&root];
                let output = root
                    .output
                    .as_ref()
                    .filter(|id| self.outputs.iter().any(|(output, _)| output == *id))
                    .cloned()
                    .or_else(|| fallback.clone());
                (id.clone(), root.project, output)
            })
            .collect();
        for (id, project, output) in assignments {
            let window = self.windows.get_mut(&id).unwrap();
            window.project = project;
            window.output = output;
        }
    }

    fn raise(&mut self, id: &ObjectId) {
        let family = self.family(id);
        self.stack.retain(|member| !family.contains(member));
        self.stack
            .extend(family.into_iter().filter(|member| member != id));
        self.stack.push(id.clone());
        self.restack = true;
    }

    fn focus(&mut self, seat: &ObjectId, target: Option<ObjectId>) {
        let (handle, state) = self.seats.get_mut(seat).unwrap();
        if state.focused == target {
            return;
        }
        if state.shell_focused.is_none() && !state.layer_focus {
            if let Some(id) = &target {
                handle.focus_window(&self.windows[id].handle);
            } else {
                handle.clear_focus();
            }
        }
        if let Some(id) = &target {
            state.last_focus[self.active_project] = Some(id.clone());
        }
        state.focused = target;
    }

    fn restore_focus(&mut self) {
        let fallback = self
            .stack
            .iter()
            .rev()
            .find(|id| self.is_visible(id))
            .cloned();
        let updates: Vec<_> = self
            .seats
            .iter()
            .filter(|(_, (_, state))| !state.focused.as_ref().is_some_and(|id| self.is_visible(id)))
            .map(|(id, (_, state))| {
                let target = state.last_focus[self.active_project]
                    .as_ref()
                    .filter(|id| self.is_visible(id))
                    .cloned()
                    .or_else(|| fallback.clone());
                (id.clone(), target)
            })
            .collect();
        for (seat, target) in updates {
            if let Some(id) = &target {
                self.raise(id);
            }
            self.focus(&seat, target);
        }
    }

    fn sync_desktop_focus(&mut self) {
        for (id, (handle, state)) in &mut self.seats {
            if state.layer_focus {
                continue;
            }
            if let Some(role) = self.desktop.menu_focus(id) {
                if state.shell_focused.as_ref() != Some(&role.id()) {
                    handle.focus_shell_surface(role);
                    state.shell_focused = Some(role.id());
                }
            } else if state.shell_focused.take().is_some() {
                if let Some(window) = state.focused.as_ref().and_then(|id| self.windows.get(id)) {
                    handle.focus_window(&window.handle);
                } else {
                    handle.clear_focus();
                }
            }
        }
    }

    fn switch_project(&mut self, project: usize) {
        self.switch_project_with_direction(
            project,
            Direction::shortest(self.active_project, project),
        );
    }

    fn switch_project_with_direction(&mut self, project: usize, direction: Direction) {
        self.desktop.close_menu();
        self.urgent[project] = false;
        if project != self.active_project {
            if let Some(opening) = &mut self.android_opening {
                opening.origin = None;
            }
            self.end_android_view();
            let from = self.active_project;
            let mut members = self.windows.values().filter(|window| {
                (window.project == from || window.project == project) && window.output.is_some()
            });
            self.transition = (self.animations
                && members.clone().any(|window| window.dimensions.0 > 0)
                && !members.any(|window| window.fullscreen))
            .then(|| Transition::new(from, project, Instant::now(), direction));
            self.active_project = project;
            self.launch_focus = None;
            self.restore_focus();
        }
    }

    fn project_windows(&self, project: usize) -> Vec<ObjectId> {
        let mut windows: Vec<_> = self
            .windows
            .iter()
            .filter(|(id, window)| {
                window.project == project && self.family_root((*id).clone()) == **id
            })
            .map(|(id, _)| id.clone())
            .collect();
        windows.sort_unstable_by_key(|id| self.windows[id].layout_order());
        windows
    }

    fn session_windows(&self, project: usize) -> Vec<ObjectId> {
        let mut windows = self.project_windows(project);
        windows.retain(|id| {
            self.android_parked.as_ref() != Some(id)
                && !self
                    .android_active
                    .as_ref()
                    .is_some_and(|active| &active.window == id)
        });
        windows
    }

    /// Saves `windows` (top-level windows of `project`, in layout order) as the project session.
    fn save_windows(
        &self,
        seat: &ObjectId,
        project: usize,
        windows: &[ObjectId],
    ) -> io::Result<usize> {
        if windows.is_empty() {
            return Err(io::Error::other(locale::tr(
                "No windows to save in this project",
            )));
        }
        let saved = self.snapshot(seat, project, windows, &apps::catalog());
        session::save(&session::state_path(project)?, &saved)?;
        Ok(windows.len())
    }

    /// `windows` of `project` as a session. Without `apps`, desktop file ids are left out.
    fn snapshot(
        &self,
        seat: &ObjectId,
        project: usize,
        windows: &[ObjectId],
        apps: &[apps::App],
    ) -> Session {
        let focused = self.seats[seat].1.last_focus[project]
            .as_ref()
            .map(|id| self.family_root(id.clone()))
            .and_then(|id| windows.iter().position(|window| *window == id));
        let placements = windows
            .iter()
            .map(|id| {
                let window = &self.windows[id];
                let desktop_id = window
                    .app_id
                    .as_deref()
                    .and_then(|id| apps::for_window(apps, id))
                    .and_then(|app| app.id.clone());
                let monitor = self
                    .outputs
                    .iter()
                    .find(|(id, _)| Some(id) == window.output.as_ref())
                    .map(|(_, output)| session::Monitor {
                        name: output.name.clone(),
                        position: output.position,
                    });
                Placement {
                    app_id: window.app_id.clone(),
                    desktop_id,
                    monitor,
                    maximized: window.maximized,
                    fullscreen: window.fullscreen,
                }
            })
            .collect();
        let mut saved = Session::new(placements, focused);
        saved.layout = Some(self.layouts[project]);
        saved.tile_profiles = self.tile_profiles[project].clone();
        saved
    }

    fn autosave_snapshot(&self, seat: &ObjectId, apps: &[apps::App]) -> Autosave {
        let projects = (0..PROJECT_COUNT)
            .map(|project| {
                let mut windows = self.project_windows(project);
                if self.config.android_mode.enabled {
                    windows.retain(|id| !android::is_home(self.windows[id].app_id.as_deref()));
                }
                self.snapshot(seat, project, &windows, apps)
            })
            .collect();
        Autosave::new(self.persisted_project(), projects)
    }

    /// Writes the autosave once its time has come.
    fn autosave(&mut self) {
        if self.login_restore.is_some()
            || self
                .autosave_deadline
                .is_none_or(|deadline| Instant::now() < deadline)
        {
            return;
        }
        self.autosave_deadline = None;
        self.write_autosave();
    }

    /// Windows changed: write the autosave a little later, unless it is already due.
    fn schedule_autosave(&mut self) {
        if self.autosave_deadline.is_none() {
            self.autosave_deadline = Some(Instant::now() + AUTOSAVE_DELAY);
        }
    }

    fn write_autosave(&mut self) {
        let Some(seat) = self.seats.keys().next().cloned() else {
            return;
        };
        // Reading every desktop file each minute would be wasted work: compare without them.
        let sketch = serde_json::to_string(&self.autosave_snapshot(&seat, &[])).unwrap_or_default();
        if sketch == self.autosaved {
            return;
        }
        let autosave = self.autosave_snapshot(&seat, &apps::catalog());
        match session::autosave_path().and_then(|path| session::save(&path, &autosave)) {
            Ok(()) => self.autosaved = sketch,
            Err(error) => log!("autosave: {error}"),
        }
    }

    /// Opens the projects of the previous session one at a time, then shows the project that
    /// was active.
    fn advance_login_restore(&mut self) {
        let Some(login) = self.login_restore.as_mut() else {
            return;
        };
        if self.restore.is_some() || Instant::now() < login.start {
            return;
        }
        let Some(seat) = self.seats.keys().next().cloned() else {
            return;
        };
        if let Some((project, saved)) = login.projects.pop_front() {
            self.begin_restore(&seat, project, saved);
            self.advance_restore();
            return;
        }
        let active = login.active_project;
        self.login_restore = None;
        self.switch_project(active);
        self.schedule_autosave();
    }

    fn project_session(&mut self, seat: &ObjectId, project: usize, action: SessionAction) {
        self.desktop.close_menu();
        if (action == SessionAction::Restore && self.login_restore.is_some())
            || self.restore.as_ref().is_some_and(|restore| {
                restore.project == project || action == SessionAction::Restore
            })
        {
            self.desktop
                .notice(locale::tr("Session restore is already running").into());
            return;
        }
        let result = match action {
            SessionAction::Restore => self.restore_session(seat, project),
            SessionAction::Save | SessionAction::Close => {
                let windows = self.session_windows(project);
                self.save_windows(seat, project, &windows).map(|count| {
                    if action == SessionAction::Close {
                        self.switch_project(project);
                        for id in windows {
                            self.windows[&id].handle.close();
                        }
                        self.desktop.notice(crate::tr!(
                            "Project {project} saved · asked {count} app windows to close",
                            project = project + 1,
                            count = count,
                        ));
                    } else {
                        self.desktop.notice(crate::tr!(
                            "Project {project} saved · {count} windows",
                            project = project + 1,
                            count = count,
                        ));
                    }
                })
            }
        };
        if let Err(error) = result {
            self.desktop.error(error);
        }
    }

    fn restore_session(&mut self, seat: &ObjectId, project: usize) -> io::Result<()> {
        let saved = session::load(&session::state_path(project)?).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                io::Error::new(
                    error.kind(),
                    crate::tr!(
                        "No saved session for project {project}",
                        project = project + 1
                    ),
                )
            } else {
                error
            }
        })?;
        self.begin_restore(seat, project, saved);
        Ok(())
    }

    /// Reuses the open windows that match `saved` and launches the apps of the rest.
    fn begin_restore(&mut self, seat: &ObjectId, project: usize, saved: Session) {
        self.switch_project(project);
        if let Some(layout) = saved.layout {
            self.layouts[project] = layout;
        }
        self.tile_profiles[project] = saved.tile_profiles.clone();
        self.launch_focus = None;
        let mut available = self.session_windows(project);
        for id in &available {
            self.windows.get_mut(id).unwrap().slot = None;
        }
        let mut remaining = VecDeque::new();
        let apps = apps::catalog();
        for (slot, placement) in saved.windows.iter().enumerate() {
            let local = available.iter().position(|id| {
                apps::matches_placement(&apps, placement, self.windows[id].app_id.as_deref())
            });
            let id = local.map(|index| available.remove(index)).or_else(|| {
                // Waydroid's home is a singleton, so show-full-ui cannot create a second window.
                if self.config.android_mode.enabled && placement.matches(Some("Waydroid")) {
                    self.android_window().filter(|id| {
                        self.windows[id].project != project
                            || self.is_android_parked(id)
                            || self
                                .android_active
                                .as_ref()
                                .is_some_and(|active| &active.window == id)
                    })
                } else {
                    None
                }
            });
            if let Some(id) = id {
                self.apply_placement(
                    &id,
                    seat,
                    project,
                    slot,
                    placement,
                    saved.focused == Some(slot),
                );
            } else {
                remaining.push_back(slot);
            }
        }
        self.restore = Some(Restore {
            project,
            seat: seat.clone(),
            session: saved,
            apps,
            remaining,
            pending_until: None,
            progress: self
                .login_restore
                .as_ref()
                .and_then(|login| login.progress)
                .unwrap_or(RestoreProgress {
                    first_arrival: self.next_window_order,
                    launch_after: None,
                }),
            skipped: 0,
        });
        self.desktop.notice(crate::tr!(
            "Restoring project {project}…",
            project = project + 1
        ));
    }

    fn apply_placement(
        &mut self,
        id: &ObjectId,
        seat: &ObjectId,
        project: usize,
        slot: usize,
        placement: &Placement,
        focus: bool,
    ) {
        let output = placement
            .monitor
            .as_ref()
            .and_then(|monitor| {
                monitor
                    .name
                    .as_ref()
                    .and_then(|saved| {
                        self.outputs
                            .iter()
                            .find(|(_, output)| output.name.as_ref() == Some(saved))
                    })
                    .or_else(|| {
                        self.outputs.iter().find(|(_, output)| {
                            (monitor.name.is_none() || output.name.is_none())
                                && monitor.position == output.position
                        })
                    })
            })
            .map(|(id, _)| id.clone())
            .or_else(|| self.default_output());
        for member in self.family(id) {
            let window = self.windows.get_mut(&member).unwrap();
            window.project = project;
            window.output = output.clone();
        }
        if self.config.android_mode.enabled && android::is_home(self.windows[id].app_id.as_deref())
        {
            if self
                .android_active
                .as_ref()
                .is_some_and(|active| &active.window == id)
            {
                self.android_active = None;
                self.update_android_ui();
            }
            let floating = self.android_windowed.as_ref() != Some(id) || self.windows[id].floating;
            self.set_android_windowed(id, floating);
        }
        let window = self.windows.get_mut(id).unwrap();
        window.slot = Some(slot);
        if placement.maximized != window.maximized {
            window.maximized = placement.maximized;
            if placement.maximized {
                window.handle.inform_maximized();
            } else {
                window.handle.inform_unmaximized();
            }
        }
        if placement.fullscreen != window.fullscreen {
            window.fullscreen = placement.fullscreen;
            if placement.fullscreen {
                window.handle.inform_fullscreen();
            } else {
                window.handle.inform_not_fullscreen();
            }
        }
        if focus {
            if let Some((_, state)) = self.seats.get_mut(seat) {
                state.last_focus[project] = Some(id.clone());
                if self.is_visible(id) {
                    self.raise(id);
                    self.focus(seat, Some(id.clone()));
                }
            }
        }
    }

    fn advance_restore(&mut self) {
        let Some(mut restore) = self.restore.take() else {
            return;
        };
        while let Some(&slot) = restore.remaining.front() {
            let placement = &restore.session.windows[slot];
            // One launch can produce windows for several saved placements, including later projects.
            let candidate = self
                .windows
                .iter()
                .filter(|(id, window)| {
                    window.arrival >= restore.progress.first_arrival
                        && window.slot.is_none()
                        && self.family_root((*id).clone()) == **id
                        && apps::matches_placement(
                            &restore.apps,
                            placement,
                            window.app_id.as_deref(),
                        )
                })
                .min_by_key(|(_, window)| window.arrival)
                .map(|(id, _)| id.clone());
            if let Some(id) = candidate {
                self.apply_placement(
                    &id,
                    &restore.seat,
                    restore.project,
                    slot,
                    placement,
                    restore.session.focused == Some(slot),
                );
                if restore.pending_until.take().is_some() || restore.progress.launch_after.is_some()
                {
                    restore.progress.launch_after = Some(Instant::now() + RESTORE_WINDOW_SETTLE);
                }
                restore.remaining.pop_front();
                continue;
            }

            let now = Instant::now();
            if restore
                .pending_until
                .or(restore.progress.launch_after)
                .is_some_and(|deadline| now < deadline)
            {
                self.restore = Some(restore);
                return;
            }
            if restore.pending_until.take().is_some() {
                restore.skipped += 1;
                restore.remaining.pop_front();
                log!(
                    "project {}: no window appeared for {:?}",
                    restore.project + 1,
                    placement.app_id
                );
                continue;
            }

            restore.progress.launch_after = None;
            match apps::launch_session_app(&restore.apps, placement) {
                Ok(()) => {
                    restore.pending_until = Some(Instant::now() + Duration::from_secs(12));
                    self.restore = Some(restore);
                    return;
                }
                Err(error) => {
                    restore.skipped += 1;
                    restore.remaining.pop_front();
                    log!(
                        "project {}: {:?}: {error}",
                        restore.project + 1,
                        placement.app_id
                    );
                }
            }
        }
        if let Some(login) = self.login_restore.as_mut() {
            login.progress = Some(restore.progress);
        }
        let count = restore.session.windows.len() - restore.skipped;
        let project = restore.project + 1;
        let message = match restore.skipped {
            0 => crate::tr!(
                "Project {project} restored · {count} windows",
                project = project,
                count = count,
            ),
            skipped => crate::tr!(
                "Project {project} restored · {count} windows, {skipped} unavailable",
                project = project,
                count = count,
                skipped = skipped,
            ),
        };
        self.desktop.notice(message);
    }

    fn next_deadline(&self) -> Option<Instant> {
        if self.timer_requested {
            return None;
        }
        [
            self.next_frame,
            self.restore
                .as_ref()
                .and_then(|restore| restore.pending_until.or(restore.progress.launch_after)),
            Some(self.clock_deadline),
            Some(self.battery_deadline),
            self.desktop.notifications.next_deadline(),
            self.sleep_release,
            self.android_opening
                .as_ref()
                .and_then(|opening| opening.deadline),
            match &self.login_restore {
                Some(login) if self.restore.is_none() && !self.seats.is_empty() => {
                    Some(login.start)
                }
                Some(_) => None,
                None => self.autosave_deadline,
            },
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn preferred_output(&self, state: &Seat) -> Option<ObjectId> {
        self.outputs
            .iter()
            .find(|(_, output)| state.pointer.is_some_and(|point| output.contains(point)))
            .map(|(id, _)| id.clone())
            .or_else(|| {
                state
                    .focused
                    .as_ref()
                    .and_then(|id| self.windows.get(id)?.output.clone())
            })
            .or_else(|| self.default_output())
    }

    fn next_window(&self, seat: &Seat) -> Option<ObjectId> {
        let current = seat
            .focused
            .as_ref()
            .and_then(|id| self.windows.get(id))
            .map(|window| window.order);
        self.windows
            .iter()
            .filter(|(id, _)| self.is_visible(id))
            .min_by_key(|(_, window)| {
                (
                    current.is_some_and(|order| window.order <= order),
                    window.order,
                )
            })
            .map(|(id, _)| id.clone())
    }

    /// The window's rectangle in global coordinates, if it is on screen.
    fn global_rect(&self, id: &ObjectId) -> Option<Tile> {
        let window = self.windows.get(id)?;
        let (_, output) = self
            .outputs
            .iter()
            .find(|(known, _)| Some(known) == window.output.as_ref())?;
        let (offset, size) = match window.arrangement {
            Arrangement::Tiled(tile) | Arrangement::Maximized(tile) => (tile.offset, tile.size),
            Arrangement::Fullscreen(_) => ((0, 0), output.dimensions),
            Arrangement::Floating => (window.offset, window.dimensions),
        };
        Some(Tile {
            offset: output.position_at(offset),
            size: (size.0.max(1), size.1.max(1)),
        })
    }

    fn focused_root(&self, seat: &ObjectId) -> Option<ObjectId> {
        let focused = self.seats.get(seat)?.1.focused.clone()?;
        self.is_visible(&focused).then(|| self.family_root(focused))
    }

    /// Visible top-level windows on the active project in layout order.
    fn visible_roots(&self) -> Vec<ObjectId> {
        self.project_windows(self.active_project)
            .into_iter()
            .filter(|id| self.is_visible(id))
            .collect()
    }

    fn neighbor(&self, from: &ObjectId, direction: Dir, tiled_only: bool) -> Option<ObjectId> {
        let roots = self.visible_roots();
        if self.layouts[self.active_project].0 == LayoutKind::Monocle
            && !self.windows[from].floating
        {
            // In monocle every window covers the same area; walk the order instead.
            let same: Vec<_> = roots
                .iter()
                .filter(|id| {
                    self.windows[*id].output == self.windows[from].output
                        && !self.windows[*id].floating
                })
                .cloned()
                .collect();
            let index = same.iter().position(|id| id == from)?;
            let next = match direction {
                Dir::Left | Dir::Up => index.checked_sub(1)?,
                Dir::Right | Dir::Down => index + 1,
            };
            if let Some(id) = same.get(next) {
                return Some(id.clone());
            }
        }
        let from_rect = self.global_rect(from)?;
        let candidates: Vec<_> = roots
            .iter()
            .filter(|id| *id != from)
            .filter(|id| {
                !tiled_only || matches!(self.windows[*id].arrangement, Arrangement::Tiled(_))
            })
            .filter_map(|id| Some((id.clone(), self.global_rect(id)?)))
            .collect();
        tiling::neighbor(from_rect, &candidates, direction)
    }

    fn swap_windows(&mut self, a: &ObjectId, b: &ObjectId) {
        let (a_order, a_slot, a_output) = {
            let window = &self.windows[a];
            (window.order, window.slot, window.output.clone())
        };
        let (b_order, b_slot, b_output) = {
            let window = &self.windows[b];
            (window.order, window.slot, window.output.clone())
        };
        if a_output != b_output {
            for member in self.family(a) {
                self.windows.get_mut(&member).unwrap().output = b_output.clone();
            }
            for member in self.family(b) {
                self.windows.get_mut(&member).unwrap().output = a_output.clone();
            }
        }
        let window = self.windows.get_mut(a).unwrap();
        window.order = b_order;
        window.slot = b_slot;
        let window = self.windows.get_mut(b).unwrap();
        window.order = a_order;
        window.slot = a_slot;
    }

    fn handle_window_requests(&mut self) {
        for (id, request) in std::mem::take(&mut self.window_requests) {
            if self.pending_windows.contains(&id) && self.windows.contains_key(&id) {
                self.window_requests.push((id, request));
                continue;
            }
            if let WindowRequest::Fullscreen(Some(output)) = &request {
                if self.windows.contains_key(&id)
                    && self.outputs.iter().any(|(known, _)| known == output)
                {
                    let root = self.family_root(id.clone());
                    // Games with a configured display go fullscreen where they were placed.
                    if self
                        .game_output(self.windows[&root].app_id.as_deref())
                        .is_none()
                    {
                        for member in self.family(&id) {
                            self.windows.get_mut(&member).unwrap().output = Some(output.clone());
                        }
                    }
                }
            }
            let Some(window) = self.windows.get_mut(&id) else {
                continue;
            };
            match request {
                WindowRequest::Maximize(maximized) if maximized != window.maximized => {
                    window.maximized = maximized;
                    if maximized {
                        window.handle.inform_maximized();
                    } else {
                        window.handle.inform_unmaximized();
                    }
                }
                WindowRequest::Fullscreen(_) => {
                    if !window.fullscreen {
                        window.fullscreen = true;
                        window.handle.inform_fullscreen();
                    }
                }
                WindowRequest::Unfullscreen if window.fullscreen => {
                    window.fullscreen = false;
                    window.handle.inform_not_fullscreen();
                }
                _ => {}
            }
        }
    }

    fn arrange_windows(&mut self) {
        let mut groups: HashMap<_, Vec<_>> = HashMap::new();
        for (id, window) in &self.windows {
            if let Some(output) = window.output.as_ref() {
                if !window.floating && self.family_root(id.clone()) == *id {
                    groups
                        .entry((output, window.project))
                        .or_default()
                        .push((window.layout_order(), id.clone()));
                }
            }
        }
        let mut layout = HashMap::new();
        self.dividers.clear();
        for ((output_id, project), mut group) in groups {
            let (_, output) = self.outputs.iter().find(|(id, _)| id == output_id).unwrap();
            group.sort_unstable_by_key(|(order, _)| *order);
            let (kind, ratio) = self.layouts[project];
            let mut geometry = tiles(output.work_area(), group.len(), kind, ratio);
            if kind != LayoutKind::Monocle && group.len() > 1 {
                let monitor = output.monitor();
                if let Some(profile) = self.tile_profiles[project]
                    .iter()
                    .find(|profile| profile.matches(&monitor, kind, group.len()))
                {
                    profile.sizes.apply(&mut geometry);
                }
                if project == self.active_project
                    && !self.windows.values().any(|window| {
                        window.project == project
                            && window.output.as_ref() == Some(output_id)
                            && (window.fullscreen || window.maximized)
                    })
                {
                    self.dividers.insert(
                        (output_id.clone(), project),
                        (group.len(), tiling::dividers(&geometry)),
                    );
                }
            }
            layout.extend(group.iter().map(|(_, id)| id.clone()).zip(geometry));
        }

        for (id, window) in &mut self.windows {
            let output = window
                .output
                .as_ref()
                .and_then(|id| self.outputs.iter().find(|(known, _)| known == id));
            let arrangement = match output {
                Some((id, _)) if window.fullscreen && window.project == self.active_project => {
                    Arrangement::Fullscreen(id.clone())
                }
                Some((_, output)) if window.maximized => {
                    Arrangement::Maximized(output.work_area().inset((1, 1)))
                }
                _ => layout
                    .get(id)
                    .copied()
                    .map_or(Arrangement::Floating, Arrangement::Tiled),
            };
            if window.arrangement == arrangement {
                continue;
            }
            if debug_enabled() {
                log!(
                    "arrange {:?} {:?} project {} -> {:?}",
                    window.app_id.as_deref().unwrap_or("?"),
                    window.title,
                    window.project + 1,
                    arrangement
                );
            }
            if matches!(window.arrangement, Arrangement::Fullscreen(_))
                && !matches!(arrangement, Arrangement::Fullscreen(_))
            {
                window.handle.exit_fullscreen();
            }
            let was_tiled = matches!(window.arrangement, Arrangement::Tiled(_));
            let tiled = matches!(arrangement, Arrangement::Tiled(_));
            if was_tiled != tiled {
                window
                    .handle
                    .set_tiled(if tiled { Edges::all() } else { Edges::empty() });
            }
            match &arrangement {
                Arrangement::Fullscreen(_) => {
                    window.handle.fullscreen(&output.unwrap().1.handle);
                }
                Arrangement::Maximized(tile) => {
                    window.handle.propose_dimensions(tile.size.0, tile.size.1);
                }
                Arrangement::Tiled(tile) => {
                    if !matches!(window.arrangement, Arrangement::Tiled(old) if old.size == tile.size)
                    {
                        window.handle.propose_dimensions(tile.size.0, tile.size.1);
                    }
                }
                Arrangement::Floating => {
                    let (width, height) = window.floating_dimensions;
                    window.handle.propose_dimensions(width, height);
                }
            }
            window.arrangement = arrangement;
        }
    }

    fn toggle_maximize(&mut self, id: ObjectId) {
        let maximized = self.windows[&id].maximized;
        self.window_requests
            .push((id, WindowRequest::Maximize(!maximized)));
    }

    fn toggle_floating(&mut self, root: &ObjectId) {
        let window = self.windows.get_mut(root).unwrap();
        window.floating = !window.floating;
        window.positioned = false;
        if window.floating {
            let (width, height) = window.dimensions;
            window.floating_dimensions = ((width * 3 / 4).max(320), (height * 3 / 4).max(240));
        }
        self.raise(root);
    }

    fn send_window_to_project(&mut self, id: &ObjectId, project: usize) {
        if project >= PROJECT_COUNT || self.windows[id].project == project {
            return;
        }
        for member in self.family(id) {
            let window = self.windows.get_mut(&member).unwrap();
            window.project = project;
            window.slot = None;
        }
        self.restore_focus();
    }

    fn move_window_to_project(&mut self, id: &ObjectId, project: usize) {
        let root = self.family_root(id.clone());
        if project < PROJECT_COUNT
            && self.windows[&root].project != project
            && !self.move_android_view(&root, project)
        {
            self.send_window_to_project(&root, project);
        }
    }

    fn send_window_to_output(&mut self, id: &ObjectId, output: &ObjectId) {
        for member in self.family(id) {
            self.windows.get_mut(&member).unwrap().output = Some(output.clone());
        }
    }

    fn apply_actions(&mut self, qh: &QueueHandle<Self>) {
        for (seat, action) in std::mem::take(&mut self.pending_actions) {
            if !self.seats.contains_key(&seat) {
                continue;
            }
            self.apply_action(&seat, action, qh);
        }
    }

    fn apply_action(&mut self, seat: &ObjectId, action: Action, qh: &QueueHandle<Self>) {
        let focused_visible = self.seats[seat]
            .1
            .focused
            .clone()
            .filter(|id| self.is_visible(id));
        match action {
            Action::Focus(id) if self.is_visible(&id) => {
                self.desktop.close_menu();
                self.raise(&id);
                self.focus(seat, Some(id));
            }
            Action::Close(id) if self.is_visible(&id) => self.windows[&id].handle.close(),
            Action::SwitchProject(project) | Action::Desktop(Control::Project(project), _) => {
                self.switch_project(project);
            }
            Action::StepProject(steps) => {
                let project = step_project(self.active_project, steps);
                let direction = if steps > 0 {
                    Direction::Forward
                } else {
                    Direction::Backward
                };
                self.switch_project_with_direction(project, direction);
            }
            Action::CycleWindow => {
                let next = self.next_window(&self.seats[seat].1);
                self.desktop.close_menu();
                if let Some(id) = next {
                    self.raise(&id);
                    self.focus(seat, Some(id));
                }
            }
            Action::ToggleMaximize if !self.desktop.is_menu_open() => {
                if let Some(id) = focused_visible {
                    self.toggle_maximize(id);
                }
            }
            Action::ToggleFullscreen if !self.desktop.is_menu_open() => {
                if let Some(id) = focused_visible {
                    let request = if self.windows[&id].fullscreen {
                        WindowRequest::Unfullscreen
                    } else {
                        WindowRequest::Fullscreen(None)
                    };
                    self.window_requests.push((id, request));
                }
            }
            Action::ToggleFloating if !self.desktop.is_menu_open() => {
                if let Some(root) = self.focused_root(seat) {
                    self.toggle_floating(&root);
                }
            }
            Action::CloseFocused if !self.desktop.is_menu_open() => {
                if let Some(id) = focused_visible {
                    self.windows[&id].handle.close();
                }
            }
            Action::ProjectSession(action) => {
                self.project_session(seat, self.active_project, action);
            }
            Action::SendToProject(project) => {
                if let Some(id) = focused_visible {
                    self.move_window_to_project(&id, project);
                }
            }
            Action::NextOutput if self.outputs.len() > 1 => {
                let Some(id) = focused_visible else { return };
                let output = &self.windows[&id].output;
                let Some(index) = self
                    .outputs
                    .iter()
                    .position(|(id, _)| Some(id) == output.as_ref())
                else {
                    return;
                };
                let next = self.outputs[(index + 1) % self.outputs.len()].0.clone();
                self.send_window_to_output(&id, &next);
            }
            Action::Spawn(command) => {
                if let Err(error) = apps::spawn_shell(&command) {
                    self.desktop.error(error);
                } else {
                    self.launch_focus = Some((seat.clone(), Instant::now()));
                }
            }
            Action::OpenFolder(folder) => {
                let command = env::var("KAWARAWM_FILE_MANAGER")
                    .ok()
                    .filter(|command| !command.trim().is_empty())
                    .or_else(|| self.config.general.file_manager.clone());
                let folder = folder
                    .or_else(|| env::var_os("HOME").map(PathBuf::from))
                    .unwrap_or_else(|| PathBuf::from("/"));
                let events = self.events.clone();
                std::thread::spawn(move || {
                    if let Err(error) = apps::open_folder(command.as_deref(), &folder) {
                        events.send(Event::Error(error.to_string()));
                    }
                });
                self.launch_focus = Some((seat.clone(), Instant::now()));
            }
            Action::FocusDir(direction) => {
                let target = match self.focused_root(seat) {
                    Some(from) => self.neighbor(&from, direction, false),
                    None => self.visible_roots().into_iter().next(),
                };
                if let Some(id) = target {
                    self.raise(&id);
                    self.focus(seat, Some(id));
                }
            }
            Action::SwapDir(direction) => {
                if let Some(from) = self
                    .focused_root(seat)
                    .filter(|id| !self.windows[id].floating)
                {
                    if let Some(target) = self.neighbor(&from, direction, true) {
                        self.swap_windows(&from, &target);
                    }
                }
            }
            Action::Promote => {
                if let Some(from) = self
                    .focused_root(seat)
                    .filter(|id| !self.windows[id].floating)
                {
                    let output = self.windows[&from].output.clone();
                    let first = self
                        .visible_roots()
                        .into_iter()
                        .find(|id| self.windows[id].output == output && !self.windows[id].floating);
                    if let Some(first) = first.filter(|first| *first != from) {
                        self.swap_windows(&from, &first);
                    }
                }
            }
            Action::NextLayout | Action::Desktop(Control::Layout, _) => {
                let next = self.layouts[self.active_project].0.next();
                self.set_layout(next);
            }
            Action::SetLayout(kind) => self.set_layout(kind),
            Action::MasterRatio(delta) => {
                let mut previous = self.layouts[self.active_project].1;
                let output = focused_visible
                    .as_ref()
                    .and_then(|id| self.windows[id].output.as_ref())
                    .and_then(|id| self.outputs.iter().find(|(output, _)| output == id))
                    .or_else(|| self.outputs.first());
                if let Some((_, output)) = output {
                    let monitor = output.monitor();
                    let count = self.tiled_count(&output.handle.id(), self.active_project);
                    if let Some(value) = self.tile_profiles[self.active_project]
                        .iter()
                        .find(|profile| profile.matches(&monitor, LayoutKind::Master, count))
                        .and_then(|profile| profile.sizes.columns.get(&0))
                    {
                        previous = *value as f32;
                    }
                }
                self.layouts[self.active_project] = (
                    LayoutKind::Master,
                    (previous + delta as f32 / 100.0).clamp(0.15, 0.85),
                );
                for profile in &mut self.tile_profiles[self.active_project] {
                    if profile.kind == LayoutKind::Master {
                        profile.sizes.columns.clear();
                    }
                }
            }
            Action::ResizeBoundary(output, point) => {
                if self.seats[seat].1.boundary_pressed {
                    if let Some(divider) = self.divider_at(&output, point) {
                        self.begin_tile_resize(seat, output, divider);
                    }
                }
            }
            Action::Power(action) | Action::Desktop(Control::RunPower(action), _) => {
                self.desktop.close_menu();
                self.power(action);
            }
            Action::Screenshot(kind) => self.screenshot(seat, kind),
            Action::Media(key) => self.media(key),
            Action::NightLight | Action::Desktop(Control::ToggleNightLight, _) => {
                if !self.night_light.available() {
                    self.desktop
                        .notice(locale::tr("Night light is not supported").into());
                    return;
                }
                let next = !self.night_light.active();
                self.night_light.manual = Some(next);
                self.desktop.refresh_popup();
                self.desktop.notice(
                    if next {
                        locale::tr("Night light on")
                    } else {
                        locale::tr("Night light off")
                    }
                    .into(),
                );
            }
            Action::KeyboardLayout | Action::Desktop(Control::KeyboardLayout, _) => {
                if !self.input.next_layout() {
                    self.desktop.notice(
                        locale::tr("Set two or more layouts in [keyboard] layout to switch").into(),
                    );
                }
            }
            Action::DismissNotifications => {
                for notification in self.desktop.notifications.dismiss_all() {
                    self.closed(&notification, notify::CloseReason::Dismissed);
                }
            }
            Action::ReloadConfig => self.reload_config(),
            Action::AndroidMode | Action::Desktop(Control::AndroidMode, _) => {
                if self.config.android_mode.enabled {
                    self.toggle_android(seat);
                } else {
                    self.desktop_control(
                        seat,
                        Control::Settings(settings::Page::Android),
                        None,
                        qh,
                    );
                }
            }
            Action::GameMode | Action::Desktop(Control::GameMode, _) => {
                if self.android_active.is_some() || self.android_opening.is_some() {
                    self.desktop
                        .notice(locale::tr("Return to Linux before starting game mode.").into());
                    return;
                }
                if self.game_mode {
                    self.desktop.close_menu();
                    self.stop_game_mode();
                } else {
                    let output = self.preferred_output(&self.seats[seat].1);
                    self.desktop.close_menu();
                    self.desktop
                        .control(Control::AskGameMode, seat.clone(), output, qh);
                }
            }
            Action::Desktop(Control::StartGameMode, _) => {
                self.desktop.close_menu();
                if self.android_active.is_none() && self.android_opening.is_none() {
                    self.start_game_mode(seat);
                }
            }
            Action::Desktop(control, output) => self.desktop_control(seat, control, output, qh),
            _ => {}
        }
    }

    fn pwa_windows<'a>(
        &'a self,
        catalog: &'a [apps::App],
    ) -> impl Iterator<Item = (&'a str, &'a ObjectId, usize)> + 'a {
        self.stack.iter().rev().filter_map(move |id| {
            let window = self.windows.get(id)?;
            let desktop_id = apps::pwa_desktop_id(catalog, window.app_id.as_deref()?)?;
            (window.mapped && window.output.is_some() && self.family_root(id.clone()) == *id)
                .then_some((desktop_id, id, window.project))
        })
    }

    fn update_launcher_locations(&mut self) {
        let Some(catalog) = self.desktop.launcher_catalog() else {
            return;
        };
        let mut locations = HashMap::<String, desktop::AppLocations>::new();
        for (desktop_id, _, project) in self.pwa_windows(catalog) {
            let location = locations.entry(desktop_id.to_owned()).or_default();
            if project == self.active_project {
                location.here = true;
            } else if !location.elsewhere.contains(&project) {
                location.elsewhere.push(project);
            }
        }
        self.desktop.set_app_locations(locations);
    }

    fn focus_launcher_pwa(&mut self, seat: &ObjectId, index: usize, elsewhere: bool) -> bool {
        let target = (|| {
            let app = self.desktop.launcher_app(index)?;
            app.pwa_profile()?;
            let desktop_id = app.id.as_deref()?;
            let catalog = self.desktop.launcher_catalog()?;
            self.pwa_windows(catalog)
                .find(|(id, _, project)| {
                    *id == desktop_id && (*project != self.active_project) == elsewhere
                })
                .map(|(_, window, project)| (window.clone(), project))
        })();
        let Some((window, project)) = target else {
            return false;
        };
        if elsewhere {
            self.switch_project(project);
        } else {
            self.desktop.close_menu();
        }
        self.raise(&window);
        self.focus(seat, Some(window));
        true
    }

    fn desktop_control(
        &mut self,
        seat: &ObjectId,
        control: Control,
        output: Option<ObjectId>,
        qh: &QueueHandle<Self>,
    ) {
        match control {
            Control::OpenAndroidWindow if self.config.android_mode.enabled => {
                self.open_android_windowed(seat);
            }
            Control::Launch(index) if self.focus_launcher_pwa(seat, index, false) => {}
            Control::LaunchElsewhere(index) => {
                self.focus_launcher_pwa(seat, index, true);
            }
            Control::Task(id) => {
                if self.is_visible(&id) {
                    self.desktop.close_menu();
                    self.raise(&id);
                    self.focus(seat, Some(id));
                }
            }
            Control::TaskCommand(id, action) => {
                use desktop::TaskAction;
                if !self.is_visible(&id) {
                    self.desktop.close_menu();
                    return;
                }
                if !matches!(action, TaskAction::ChooseProject | TaskAction::Back) {
                    self.desktop.close_menu();
                }
                match action {
                    TaskAction::ChooseProject => self.desktop.task_menu_page(&id, true),
                    TaskAction::Back => self.desktop.task_menu_page(&id, false),
                    TaskAction::Maximize => self.toggle_maximize(id),
                    TaskAction::Float => self.toggle_floating(&id),
                    TaskAction::Move(project) => self.move_window_to_project(&id, project),
                    TaskAction::Close => self.windows[&id].handle.close(),
                }
            }
            Control::TaskClose(id) => {
                if let Some(window) = self.windows.get(&id) {
                    window.handle.close();
                }
            }
            Control::NotificationAction(id, key) => {
                if let Some(notification) = self.desktop.notifications.close(id) {
                    if notification.internal {
                        if let Some(path) = self.internal_actions.remove(&id) {
                            let _ = apps::spawn("gio", &["open", &path.to_string_lossy()]);
                        }
                    } else if let Some(bus) = &self.session_bus {
                        bus.action_invoked(id, &key);
                        bus.notification_closed(id, notify::CloseReason::Dismissed as u32);
                    }
                }
            }
            Control::NotificationClose(id) => {
                if let Some(notification) = self.desktop.notifications.close(id) {
                    self.closed(&notification, notify::CloseReason::Dismissed);
                }
            }
            Control::HistoryRemove(id) => {
                self.desktop.notifications.remove_from_history(id);
                self.desktop.refresh_popup();
            }
            Control::ClearNotifications => {
                self.desktop.notifications.clear_history();
                self.desktop.refresh_popup();
            }
            Control::ToggleDnd => {
                self.desktop.notifications.do_not_disturb ^= true;
                self.desktop.refresh_popup();
            }
            Control::EditConfig => {
                self.desktop.close_menu();
                match ensure_config_file() {
                    Ok(path) => {
                        if let Err(error) = apps::spawn("gio", &["open", &path.to_string_lossy()]) {
                            self.desktop.error(error);
                        }
                    }
                    Err(error) => self.desktop.error(error),
                }
            }
            Control::Settings(page) => {
                self.desktop.close_menu();
                if let Some(sender) = &self.settings_window {
                    let _ = sender.send(page.show_existing(&self.config));
                    if let Some(id) = self
                        .windows
                        .iter()
                        .find(|(_, window)| window.app_id.as_deref() == Some(settings::APP_ID))
                        .map(|(id, _)| id.clone())
                    {
                        self.switch_project(self.windows[&id].project);
                        self.raise(&id);
                        self.focus(seat, Some(id));
                    }
                } else {
                    let initial = settings::snapshot(
                        &self.config,
                        page.name(),
                        self.input.keyboard_settings_available(),
                    );
                    match settings::start(initial, self.events.clone()) {
                        Ok(sender) => {
                            self.settings_window = Some(sender);
                            self.launch_focus = Some((seat.clone(), Instant::now()));
                        }
                        Err(error) => self.desktop.error(error),
                    }
                }
                self.update_android_ui();
            }
            Control::Clipboard => {
                if !self.clipboard.available() {
                    self.desktop
                        .notice(locale::tr("Clipboard history is not supported").into());
                    return;
                }
                self.desktop.set_clipboard_view(&self.clipboard.history);
                let output = output.or_else(|| self.preferred_output(&self.seats[seat].1));
                self.desktop
                    .control(Control::Clipboard, seat.clone(), output, qh);
            }
            Control::ClipboardPick(index) => {
                self.desktop.close_menu();
                if let Some(text) = self.clipboard.history.get(index).cloned() {
                    self.clipboard.set_text(text, qh);
                    self.desktop.notice(locale::tr("Copied").into());
                }
            }
            Control::ClipboardClear => {
                self.clipboard.history.clear();
                self.desktop.set_clipboard_view(&[]);
            }
            Control::TrayActivate { key, x, y } => {
                self.desktop.close_menu();
                if let Some(bus) = &self.session_bus {
                    bus.tray(tray::Command::Activate { key, x, y });
                }
            }
            Control::TraySecondary { key, x, y } => {
                if let Some(bus) = &self.session_bus {
                    bus.tray(tray::Command::Secondary { key, x, y });
                }
            }
            Control::TrayMenu { key } => {
                if let Some(bus) = &self.session_bus {
                    bus.tray(tray::Command::Menu { key: key.clone() });
                }
                let output = output.or_else(|| self.preferred_output(&self.seats[seat].1));
                self.desktop
                    .control(Control::TrayMenu { key }, seat.clone(), output, qh);
            }
            Control::TrayMenuItem { key, id } => {
                self.desktop.close_menu();
                if let Some(bus) = &self.session_bus {
                    bus.tray(tray::Command::MenuEvent { key, id });
                }
            }
            Control::SessionCommand(project, action) => self.project_session(seat, project, action),
            Control::FocusSearch => {
                // Something else may hold keyboard focus: request it for the menu again in
                // sync_desktop_focus at the end of this manage sequence.
                if let Some((_, state)) = self.seats.get_mut(seat) {
                    state.shell_focused = None;
                }
            }
            control => {
                let output = output
                    .filter(|id| self.outputs.iter().any(|(known, _)| known == id))
                    .or_else(|| self.preferred_output(&self.seats[seat].1));
                if self.desktop.control(control, seat.clone(), output, qh) {
                    self.launch_focus = Some((seat.clone(), Instant::now()));
                }
            }
        }
    }

    fn closed(&self, notification: &notify::Notification, reason: notify::CloseReason) {
        if !notification.internal {
            if let Some(bus) = &self.session_bus {
                bus.notification_closed(notification.id, reason as u32);
            }
        }
    }

    /// Saves every project without its games and asks the other apps to close, then shows
    /// the game project.
    fn start_game_mode(&mut self, seat: &ObjectId) {
        let game = self.config.game_mode.clone();
        let mut projects = 0;
        let mut windows = 0;
        for project in 0..PROJECT_COUNT {
            let others: Vec<ObjectId> = self
                .project_windows(project)
                .into_iter()
                .filter(|id| {
                    let app_id = self.windows[id].app_id.as_deref();
                    !(game.keeps(app_id)
                        || self.config.android_mode.enabled && android::is_home(app_id))
                })
                .collect();
            if others.is_empty() {
                continue;
            }
            match self.save_windows(seat, project, &others) {
                Ok(count) => {
                    for id in &others {
                        self.windows[id].handle.close();
                    }
                    projects += 1;
                    windows += count;
                }
                // Keep the apps of a project whose layout could not be saved.
                Err(error) => self.desktop.error(error),
            }
        }
        self.game_mode = true;
        self.desktop.game_mode = true;
        self.desktop.refresh_popup();
        self.switch_project(game.project - 1);
        self.desktop.notice_with_body(
            locale::tr("Game mode on").into(),
            crate::tr!(
                "Saved and closed {windows} windows in {projects} projects.",
                windows = windows,
                projects = projects,
            ),
        );
    }

    fn stop_game_mode(&mut self) {
        self.game_mode = false;
        self.desktop.game_mode = false;
        self.desktop.refresh_popup();
        self.desktop.notice_with_body(
            locale::tr("Game mode off").into(),
            locale::tr("Restore closed projects by right-clicking their numbers.").into(),
        );
    }

    fn set_layout(&mut self, kind: LayoutKind) {
        self.layouts[self.active_project].0 = kind;
        let id = OSD_BASE_ID + 8;
        self.desktop.notifications.close(id);
        self.desktop.notifications.add(
            notify::Notification {
                id,
                app_name: format!("{} {}", locale::tr("Project"), self.active_project + 1),
                summary: kind.label().into(),
                body: String::new(),
                actions: Vec::new(),
                urgency: notify::Urgency::Normal,
                value: None,
                desktop_entry: None,
                transient: true,
                timeout: Some(Duration::from_millis(1500)),
                internal: true,
            },
            Instant::now(),
        );
    }

    fn lock(&mut self) {
        // The locker needs a moment to lock; do not start a second one meanwhile.
        let starting = self
            .lock_started
            .is_some_and(|started| started.elapsed() < Duration::from_secs(10));
        if self.locked || starting {
            return;
        }
        self.desktop.close_menu();
        match power::lock(self.config.commands.lock.as_deref(), || {
            self.desktop.lock_background()
        }) {
            Ok(()) => self.lock_started = Some(Instant::now()),
            Err(error) => self.desktop.error(error),
        }
    }

    fn power(&mut self, action: PowerAction) {
        if matches!(
            action,
            PowerAction::Logout | PowerAction::Reboot | PowerAction::PowerOff
        ) && self.login_restore.is_none()
        {
            self.write_autosave();
            self.autosave_deadline = Some(Instant::now() + AUTOSAVE_HOLD);
        }
        match action {
            PowerAction::Lock => self.lock(),
            PowerAction::Logout => {
                if self.manager.version() >= 4 {
                    self.desktop.begin_exit();
                    state::remove();
                    self.manager.exit_session();
                } else {
                    self.report_error(locale::tr("This River cannot end the session").into());
                }
            }
            _ => match &self.system_bus {
                Some(system) => system.send(bus::SystemCommand::Power(action)),
                None => self
                    .report_error(locale::tr("logind is not available for power actions").into()),
            },
        }
    }

    fn screenshot(&mut self, seat: &ObjectId, kind: ScreenshotKind) {
        let target = match kind {
            ScreenshotKind::Area => screenshot::Target::Area,
            ScreenshotKind::Output => {
                let output = self.preferred_output(&self.seats[seat].1);
                let name = output
                    .and_then(|id| self.outputs.iter().find(|(known, _)| *known == id))
                    .and_then(|(_, output)| output.name.clone())
                    .unwrap_or_default();
                screenshot::Target::Output(name)
            }
            ScreenshotKind::Window => {
                let Some(rect) = self.seats[seat]
                    .1
                    .focused
                    .clone()
                    .and_then(|id| self.global_rect(&id))
                else {
                    self.desktop
                        .notice(locale::tr("No window is focused").into());
                    return;
                };
                screenshot::Target::Region {
                    x: rect.offset.0,
                    y: rect.offset.1,
                    width: rect.size.0,
                    height: rect.size.1,
                }
            }
        };
        let directory = screenshot::directory(self.config.commands.screenshot_dir.as_deref());
        screenshot::take(target, directory, self.events.clone());
    }

    fn osd(&mut self, kind: OsdKind, value: u8, muted: bool) {
        let (id, title) = match kind {
            OsdKind::Volume => (OSD_BASE_ID, locale::tr("Volume")),
            OsdKind::Microphone => (OSD_BASE_ID + 1, locale::tr("Microphone")),
            OsdKind::Brightness => (OSD_BASE_ID + 2, locale::tr("Brightness")),
        };
        self.desktop.notifications.add(
            notify::Notification {
                id,
                app_name: String::new(),
                summary: title.into(),
                body: if muted {
                    locale::tr("Muted").into()
                } else {
                    String::new()
                },
                actions: Vec::new(),
                urgency: notify::Urgency::Low,
                value: Some(if muted { 0 } else { value }),
                desktop_entry: None,
                transient: true,
                timeout: Some(Duration::from_millis(1500)),
                internal: true,
            },
            Instant::now(),
        );
    }

    fn media(&mut self, key: MediaKey) {
        match key {
            MediaKey::VolumeUp | MediaKey::VolumeDown | MediaKey::Mute | MediaKey::MicMute => {
                media::volume(key, self.events.clone());
            }
            MediaKey::BrightnessUp | MediaKey::BrightnessDown => {
                let Some(backlight) = power::backlight(self.config.commands.backlight.as_deref())
                else {
                    self.desktop
                        .notice(locale::tr("No adjustable backlight").into());
                    return;
                };
                let Some(current) = backlight.current() else {
                    return;
                };
                let delta = if key == MediaKey::BrightnessUp { 5 } else { -5 };
                let next = backlight.step(current, delta);
                match &self.system_bus {
                    Some(system) => system.send(bus::SystemCommand::Brightness {
                        device: backlight.name.clone(),
                        value: next,
                    }),
                    None => {
                        if fs::write(backlight.path.join("brightness"), next.to_string()).is_err() {
                            let _ = apps::spawn("brightnessctl", &["set", &next.to_string()]);
                        }
                    }
                }
                self.osd(OsdKind::Brightness, backlight.percent(next), false);
            }
            _ => match &self.session_bus {
                Some(bus) => bus.media(key),
                None => self.report_error("D-Bus session bus is not available".into()),
            },
        }
    }

    fn apply_config(&mut self, config: Config, error: Option<String>) {
        let font_changed = config.appearance.font != self.config.appearance.font
            || config.appearance.font_index != self.config.appearance.font_index;
        let theme_changed = config.appearance.theme != self.config.appearance.theme;
        let android_changed = config.android_mode != self.config.android_mode;
        self.config = config;
        if android_changed {
            self.leave_android();
            if !self.config.android_mode.enabled {
                self.android_windowed = None;
                self.android_parked = None;
            }
            self.update_android_ui();
        }
        if theme_changed {
            self.desktop.set_theme(self.config.appearance.theme);
        }
        tiling::set_gap(self.config.general.gap);
        self.animations = self.manager.version() >= 2
            && self.config.general.animations
            && env::var_os("KAWARAWM_ANIMATIONS").is_none_or(|value| value != "0");
        let (bindings, binding_errors) = config::bindings(&self.config);
        self.bindings = bindings;
        self.rebind = true;
        let color = config::parse_color(&self.config.appearance.border_color).unwrap_or(0x7ac3b8);
        self.border = (
            color >> 16 & 0xff,
            color >> 8 & 0xff,
            color & 0xff,
            self.config.appearance.border_width,
        );
        for window in self.windows.values_mut() {
            window.focused_border = false;
            window.handle.set_borders(Edges::all(), 0, 0, 0, 0, 0);
        }
        self.idle.reset();
        self.applied_outputs.clear();
        let input_result = self.input.configure(
            &self.config.keyboard.with_system_defaults(),
            &self.config.touchpad,
            &self.config.mouse,
            &self.qh,
        );
        let wallpaper = Wallpaper {
            path: self.config.appearance.wallpaper.clone(),
            mode: self.config.appearance.wallpaper_mode,
        };
        let wallpaper_result = self.desktop.set_wallpaper(&wallpaper);
        let font_error = if font_changed {
            let face = self
                .config
                .appearance
                .font
                .as_deref()
                .map(|path| (path, self.config.appearance.font_index));
            self.desktop.set_font(face).err()
        } else {
            None
        };
        for message in error
            .into_iter()
            .chain(binding_errors)
            .chain(input_result.err())
            .chain(wallpaper_result.err())
            .chain(font_error)
        {
            self.desktop.error(io::Error::other(message));
        }
        self.clock_deadline = Instant::now();
        self.request_manage();
    }

    fn reload_config(&mut self) {
        let (config, error) = config::load();
        let ok = error.is_none();
        self.apply_config(config, error);
        self.config_reloaded(ok);
    }

    fn config_reloaded(&mut self, ok: bool) {
        if let Some(sender) = &self.settings_window {
            let _ =
                sender.send(serde_json::json!({"bindings": settings::binding_list(&self.config)}));
        }
        if ok {
            self.desktop
                .notice(locale::tr("Configuration reloaded").into());
        }
    }

    /// Applies a saved configuration file. Unlike Super+Alt+R, a file with a mistake
    /// keeps the settings in use, since it may be a save in the middle of editing.
    fn config_file_changed(&mut self) {
        let Some(path) = config::path() else {
            return;
        };
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            // Removed or being replaced: keep the settings in use.
            Err(error) if error.kind() == io::ErrorKind::NotFound => return,
            Err(error) => {
                self.desktop
                    .error(io::Error::other(format!("{}: {error}", path.display())));
                return;
            }
        };
        match config::parse(&text) {
            // Already in use, such as a change saved by the settings window.
            Ok(config) if config == self.config => {}
            Ok(config) => {
                self.apply_config(config, None);
                self.config_reloaded(true);
            }
            Err(error) => self.desktop.error(io::Error::other(format!(
                "{}: {error}\n{}",
                path.display(),
                locale::tr("The current settings stay in use until the file is fixed.")
            ))),
        }
    }

    /// Clock, battery, notification expiry and the sleep lock deadline.
    fn tick(&mut self) {
        let now = Instant::now();
        if now >= self.clock_deadline {
            let time = clock::LocalTime::now();
            self.clock = time.panel(self.config.general.twelve_hour_clock);
            let night = &self.config.night_light;
            let scheduled = night.enabled
                && match (
                    clock::parse_hhmm(&night.start),
                    clock::parse_hhmm(&night.end),
                ) {
                    (Some(start), Some(end)) => clock::within(time.minutes(), start, end),
                    _ => false,
                };
            if scheduled != self.night_light.scheduled {
                self.night_light.scheduled = scheduled;
                self.night_light.manual = None;
            }
            log::rotate_if_needed();
            self.clock_deadline = clock::next_minute();
        }
        if now >= self.battery_deadline {
            self.battery = power::battery();
            self.battery_deadline = now + Duration::from_secs(30);
        }
        for notification in self.desktop.notifications.expire(now) {
            self.closed(&notification, notify::CloseReason::Expired);
        }
        if self.sleep_release.is_some_and(|deadline| now >= deadline) {
            self.release_sleep();
        }
    }

    fn release_sleep(&mut self) {
        self.sleep_release = None;
        if let Some(system) = &self.system_bus {
            system.send(bus::SystemCommand::ReleaseSleepLock);
        }
    }

    fn wl_outputs(&self) -> Vec<(ObjectId, wl_output::WlOutput)> {
        self.outputs
            .iter()
            .filter_map(|(id, output)| Some((id.clone(), output.wl_output.clone()?)))
            .collect()
    }

    fn seats_changed(&mut self) {
        self.request_manage();
    }

    /// Idle timers, night light, input settings, clipboard seats and output configuration.
    fn sync_services(&mut self, qh: &QueueHandle<Self>) {
        let seats = self.desktop.wl_seats();
        for (id, seat) in &seats {
            self.clipboard.add_seat(id, seat, qh);
        }
        let fullscreen = self
            .windows
            .iter()
            .any(|(id, window)| window.fullscreen && self.is_visible(id));
        let inhibited = self.dbus_inhibited || fullscreen;
        let (lock_after, screen_off_after) = if inhibited {
            (0, 0)
        } else {
            (
                self.config.idle.lock_after,
                self.config.idle.screen_off_after,
            )
        };
        self.idle
            .configure(&seats, lock_after, screen_off_after, qh);
        let outputs = self.wl_outputs();
        let kelvin = self
            .night_light
            .active()
            .then_some(self.config.night_light.temperature);
        self.night_light.sync(&outputs, kelvin, qh);
        self.desktop.night_light = self
            .night_light
            .available()
            .then(|| self.night_light.active());
        if self.input.has_pending() {
            self.input.apply(qh);
        }
        let pending: Vec<_> = self
            .config
            .outputs
            .iter()
            .filter(|config| {
                !self.applied_outputs.contains(&config.name)
                    && self
                        .outputs
                        .iter()
                        .any(|(_, output)| output.name.as_deref() == Some(config.name.as_str()))
            })
            .cloned()
            .collect();
        for config in &pending {
            self.applied_outputs.insert(config.name.clone());
        }
        // One call, so wlr-randr applies every display in the same configuration.
        let events = self.events.clone();
        apply_outputs(&pending, move |error| {
            if let Some(error) = error {
                events.send(Event::Error(error));
            }
        });
    }

    fn save_runtime_state(&mut self) {
        if !self.pending_windows.is_empty() {
            return;
        }
        let windows = self
            .windows
            .iter()
            .filter(|(id, _)| self.family_root((*id).clone()) == **id)
            .filter_map(|(_, window)| {
                let identifier = window.identifier.clone()?;
                let output = window
                    .output
                    .as_ref()
                    .and_then(|id| self.outputs.iter().find(|(known, _)| known == id))
                    .and_then(|(_, output)| output.name.clone());
                Some((
                    identifier,
                    state::WindowState {
                        project: window.project,
                        output,
                        slot: window.slot,
                        order: window.order,
                        floating: window.floating,
                        maximized: window.maximized,
                        offset: window.positioned.then_some(window.offset),
                        size: window.floating.then_some(window.floating_dimensions),
                    },
                ))
            })
            .collect();
        let encoded = state::encode(&state::RuntimeState {
            active_project: self.persisted_project(),
            layouts: self.layouts.to_vec(),
            tile_profiles: self.tile_profiles.to_vec(),
            windows,
            game_mode: self.game_mode,
        });
        if encoded != self.written_state {
            if let Err(error) = state::save(&encoded) {
                log!("runtime state: {error}");
            }
            self.written_state = encoded;
            // Windows opened, closed or moved between projects, displays or tiles: save for
            // the next login too. Full screen and focus alone wait for the next such change.
            self.schedule_autosave();
        }
    }

    fn divider_at(&self, output: &ObjectId, point: Point) -> Option<tiling::Divider> {
        if self.transition.is_some() || self.locked {
            return None;
        }
        self.dividers
            .get(&(output.clone(), self.active_project))?
            .1
            .iter()
            .copied()
            .find(|divider| divider.contains(point))
    }

    fn tiled_count(&self, output: &ObjectId, project: usize) -> usize {
        self.windows
            .iter()
            .filter(|(id, window)| {
                window.project == project
                    && window.output.as_ref() == Some(output)
                    && !window.floating
                    && self.family_root((*id).clone()) == **id
            })
            .count()
    }

    fn begin_tile_resize(
        &mut self,
        seat_id: &ObjectId,
        output: ObjectId,
        divider: tiling::Divider,
    ) {
        if self.transition.is_some()
            || self.locked
            || self.seats.values().any(|(_, state)| {
                state
                    .tile_resize
                    .as_ref()
                    .is_some_and(|resize| resize.output == output)
            })
        {
            return;
        }
        let Some((_, geometry)) = self.outputs.iter().find(|(id, _)| *id == output) else {
            return;
        };
        let Some((count, _)) = self.dividers.get(&(output.clone(), self.active_project)) else {
            return;
        };
        let (seat, state) = self.seats.get_mut(seat_id).unwrap();
        if state.drag.is_some() || state.tile_resize.is_some() {
            return;
        }
        seat.op_start_pointer();
        state.pending_drag = None;
        state.tile_resize = Some(TileResize {
            output,
            project: self.active_project,
            layout: self.layouts[self.active_project],
            area: geometry.work_area(),
            count: *count,
            divider,
            delta: (0, 0),
            applied: (0, 0),
        });
    }

    fn update_tile_resizes(&mut self) {
        let active: Vec<_> = self
            .seats
            .iter()
            .filter(|(_, (_, state))| state.tile_resize.is_some())
            .map(|(id, _)| id.clone())
            .collect();
        for id in active {
            let (_, state) = self.seats.get_mut(&id).unwrap();
            let mut resize = state.tile_resize.take().unwrap();
            let released = std::mem::take(&mut state.released_drag);
            let output = self.outputs.iter().find(|(id, _)| *id == resize.output);
            let valid = !self.locked
                && resize.project == self.active_project
                && resize.layout == self.layouts[resize.project]
                && output.is_some_and(|(_, geometry)| geometry.work_area() == resize.area)
                && self.tiled_count(&resize.output, resize.project) == resize.count
                && !self.windows.values().any(|window| {
                    window.project == resize.project
                        && window.output.as_ref() == Some(&resize.output)
                        && (window.maximized || window.fullscreen)
                });
            if valid && resize.delta != resize.applied {
                let monitor = output.unwrap().1.monitor();
                let profiles = &mut self.tile_profiles[resize.project];
                let kind = resize.layout.0;
                let index = profiles
                    .iter()
                    .position(|profile| profile.matches(&monitor, kind, resize.count));
                let index = index.unwrap_or_else(|| {
                    profiles.push(session::TileProfile {
                        monitor,
                        kind,
                        count: resize.count,
                        sizes: Default::default(),
                    });
                    profiles.len() - 1
                });
                profiles[index].sizes.resize(resize.divider, resize.delta);
                resize.applied = resize.delta;
            }
            let (seat, state) = self.seats.get_mut(&id).unwrap();
            if released || !valid {
                seat.op_end();
                state.boundary_pressed = false;
            } else {
                state.tile_resize = Some(resize);
            }
        }

        let requests: Vec<_> = self
            .seats
            .iter()
            .filter_map(|(id, (_, state))| {
                let pending = state.pending_drag.as_ref()?;
                let edges = pending.edges?;
                let window = self.windows.get(&pending.window)?;
                let output_id = window.output.as_ref()?;
                let (_, output) = self.outputs.iter().find(|(id, _)| id == output_id)?;
                let Arrangement::Tiled(tile) = window.arrangement else {
                    return None;
                };
                if window.project != self.active_project
                    || state.drag.is_some()
                    || state.tile_resize.is_some()
                {
                    return None;
                }
                let pointer = state
                    .pointer
                    .map(|(x, y)| (x - output.position.0, y - output.position.1))
                    .unwrap_or((
                        tile.offset.0 + tile.size.0 / 2,
                        tile.offset.1 + tile.size.1 / 2,
                    ));
                let edges = if pending.float_tiled {
                    Edges::all()
                } else {
                    edges
                };
                let divider = self
                    .dividers
                    .get(&(output_id.clone(), self.active_project))?
                    .1
                    .iter()
                    .filter_map(|divider| {
                        divider
                            .distance(tile, pointer, edges)
                            .map(|distance| (distance, divider))
                    })
                    .min_by_key(|(distance, _)| *distance)?
                    .1;
                Some((id.clone(), output_id.clone(), *divider))
            })
            .collect();
        for (id, output, divider) in requests {
            self.begin_tile_resize(&id, output, divider);
        }
    }

    fn update_drags(&mut self) {
        let mut occupied: HashSet<_> = self
            .seats
            .values()
            .filter_map(|(_, state)| state.drag.as_ref().map(|drag| drag.window.clone()))
            .collect();
        let mut layout_drops = Vec::new();
        let mut floating_drops = Vec::new();
        let mut android_view_ended = false;
        for (seat, state) in self.seats.values_mut() {
            if state.tile_resize.is_some() {
                state.pending_drag = None;
                continue;
            }
            let released = std::mem::take(&mut state.released_drag);
            if let Some(drag) = &mut state.drag {
                let still_valid = self.windows.get(&drag.window).is_some_and(|window| {
                    window.project == self.active_project
                        && window.output.as_ref() == Some(&drag.output)
                        && match &drag.layout_move {
                            Some(layout) if layout.swap_tiles => {
                                !window.maximized
                                    && !window.fullscreen
                                    && matches!(window.arrangement, Arrangement::Tiled(_))
                            }
                            Some(_) => window.maximized || window.fullscreen,
                            None => {
                                !window.maximized
                                    && !window.fullscreen
                                    && (window.parent.is_some() || window.floating)
                            }
                        }
                });
                if let Some(resize) = &mut drag.resize {
                    if let Some(window) = self.windows.get_mut(&drag.window) {
                        if still_valid {
                            resize.update(window, drag.origin);
                        }
                        if released || !still_valid {
                            window.handle.inform_resize_end();
                        }
                    }
                }
                if released || !still_valid {
                    seat.op_end();
                    if released && still_valid {
                        if let Some(layout) = &drag.layout_move {
                            let point = (
                                layout.start.0.saturating_add(layout.delta.0),
                                layout.start.1.saturating_add(layout.delta.1),
                            );
                            let point = if layout.swap_tiles {
                                point
                            } else {
                                state.pointer.unwrap_or(point)
                            };
                            layout_drops.push((drag.window.clone(), point, layout.swap_tiles));
                        } else if drag.resize.is_none() {
                            floating_drops.push((drag.window.clone(), state.pointer));
                        }
                    }
                    occupied.remove(&drag.window);
                    state.drag = None;
                }
            }

            let Some(pending) = state.pending_drag.take() else {
                continue;
            };
            let id = pending.window;
            if state.drag.is_some() || occupied.contains(&id) {
                continue;
            }
            let Some(window) = self
                .windows
                .get_mut(&id)
                .filter(|window| window.project == self.active_project)
            else {
                continue;
            };
            let Some((output, geometry)) = self
                .outputs
                .iter()
                .find(|(known, _)| Some(known) == window.output.as_ref())
            else {
                continue;
            };
            let android = pending.float_tiled
                && self.config.android_mode.enabled
                && self.android_parked.as_ref() != Some(&id)
                && android::is_home(window.app_id.as_deref());
            let restored_android =
                android && pending.edges.is_some() && (window.maximized || window.fullscreen);
            if restored_android {
                window.restore_for_resize(geometry, state.pointer);
                if self
                    .android_active
                    .as_ref()
                    .is_some_and(|active| active.window == id)
                {
                    self.android_active = None;
                    android_view_ended = true;
                }
                self.android_windowed = Some(id.clone());
            }
            let layout = if pending.edges.is_none() && window.parent.is_none() {
                match window.arrangement {
                    _ if android && window.fullscreen => Some((
                        Tile {
                            offset: (0, 0),
                            size: geometry.dimensions,
                        },
                        false,
                    )),
                    _ if android && window.maximized => {
                        Some((geometry.work_area().inset((1, 1)), false))
                    }
                    // Moving a tiled window rearranges the tiles. Restore a maximized tile first.
                    Arrangement::Tiled(tile) | Arrangement::Maximized(tile)
                        if !window.floating && !window.fullscreen =>
                    {
                        if window.maximized {
                            window.maximized = false;
                            window.handle.inform_unmaximized();
                        }
                        Some((tile, true))
                    }
                    _ => None,
                }
            } else {
                None
            };
            if debug_enabled() {
                log!(
                    "drag {:?}: layout {:?} edges {:?}",
                    window.app_id,
                    layout,
                    pending.edges
                );
            }
            if let Some((tile, swap_tiles)) = layout {
                let center = geometry.position_at((
                    tile.offset.0 + tile.size.0 / 2,
                    tile.offset.1 + tile.size.1 / 2,
                ));
                seat.op_start_pointer();
                occupied.insert(id.clone());
                state.drag = Some(Drag {
                    window: id,
                    output: output.clone(),
                    origin: tile.offset,
                    resize: None,
                    layout_move: Some(LayoutDrag {
                        start: state.pointer.unwrap_or(center),
                        delta: (0, 0),
                        swap_tiles,
                    }),
                });
                self.restack = true;
                continue;
            }
            if pending.float_tiled && window.parent.is_none() {
                if let Arrangement::Tiled(tile) = window.arrangement {
                    window.floating = true;
                    window.floating_dimensions = tile.size;
                    window.offset = tile.offset;
                    window.positioned = true;
                }
            }
            if !(window.parent.is_some() || window.floating)
                || window.maximized
                || window.fullscreen
            {
                continue;
            }
            let resize = if let Some(edges) = pending.edges {
                let size =
                    if !restored_android && window.dimensions.0 > 0 && window.dimensions.1 > 0 {
                        window.dimensions
                    } else {
                        window.floating_dimensions
                    };
                if size.0 <= 0 || size.1 <= 0 {
                    continue;
                }
                window.handle.inform_resize_start();
                Some(Resize {
                    edges,
                    origin_size: size,
                    last_size: size,
                    delta: (0, 0),
                })
            } else {
                None
            };
            window.offset = geometry.clamp_offset(window.offset);
            window.positioned = true;
            seat.op_start_pointer();
            occupied.insert(id.clone());
            state.drag = Some(Drag {
                window: id,
                output: output.clone(),
                origin: window.offset,
                resize,
                layout_move: None,
            });
        }
        if android_view_ended {
            self.update_android_ui();
        }
        for (id, point, swap_tiles) in layout_drops {
            if swap_tiles {
                self.drop_tile(&id, point);
            } else {
                self.drop_on_output(&id, point);
            }
        }
        for (id, point) in floating_drops {
            self.drop_floating_window(&id, point);
        }
    }

    fn drop_floating_window(&mut self, id: &ObjectId, pointer: Option<Point>) {
        let window = &self.windows[id];
        let Some(source) = self
            .outputs
            .iter()
            .find(|(output, _)| Some(output) == window.output.as_ref())
        else {
            return;
        };
        let target = pointer
            .filter(|_| window.parent.is_none())
            .and_then(|point| {
                self.outputs
                    .iter()
                    .find(|(_, output)| output.contains(point))
            })
            .unwrap_or(source);
        let position = source.1.position_at(window.offset);
        let offset = target.1.clamp_offset(target.1.offset_at(position));
        let target = (target.0 != source.0).then(|| target.0.clone());
        self.windows.get_mut(id).unwrap().offset = offset;
        if let Some(target) = target {
            self.send_window_to_output(id, &target);
        }
    }

    /// Finishes dragging a tiled window: trade places with the tile under the pointer, or
    /// move to the output under the pointer.
    fn drop_tile(&mut self, id: &ObjectId, point: Point) {
        if debug_enabled() {
            log!("drop at {point:?}");
        }
        let inside = |tile: Tile| {
            point.0 >= tile.offset.0
                && point.1 >= tile.offset.1
                && point.0 < tile.offset.0.saturating_add(tile.size.0)
                && point.1 < tile.offset.1.saturating_add(tile.size.1)
        };
        let target = self.visible_roots().into_iter().find(|other| {
            other != id
                && matches!(self.windows[other].arrangement, Arrangement::Tiled(_))
                && self.global_rect(other).is_some_and(inside)
        });
        if let Some(target) = target {
            self.swap_windows(id, &target);
        } else if self.drop_on_output(id, point) {
            let window = self.windows.get_mut(id).unwrap();
            window.slot = None;
            window.order = self.next_window_order;
            self.next_window_order += 1;
        }
        self.restack = true;
    }

    fn drop_on_output(&mut self, id: &ObjectId, point: Point) -> bool {
        let Some(output) = self
            .outputs
            .iter()
            .find(|(_, output)| output.contains(point))
            .filter(|(output, _)| self.windows[id].output.as_ref() != Some(output))
            .map(|(output, _)| output.clone())
        else {
            return false;
        };
        self.send_window_to_output(id, &output);
        true
    }

    fn install_bindings(&mut self, qh: &QueueHandle<Self>) {
        let seats: Vec<ObjectId> = if std::mem::take(&mut self.rebind) {
            self.new_seats.clear();
            self.seats.keys().cloned().collect()
        } else {
            std::mem::take(&mut self.new_seats)
        };
        for id in seats {
            let Some((seat, state)) = self.seats.get_mut(&id) else {
                continue;
            };
            if state.pointer_bindings.is_empty() {
                for (button, modifiers, action) in [
                    (BTN_RIGHT, Modifiers::Mod4, PointerAction::Close),
                    (BTN_LEFT, Modifiers::Mod4, PointerAction::Move),
                    (
                        BTN_LEFT,
                        Modifiers::Mod4 | Modifiers::Shift,
                        PointerAction::Resize,
                    ),
                ] {
                    let binding =
                        seat.get_pointer_binding(button, modifiers, qh, (id.clone(), action));
                    binding.enable();
                    state.pointer_bindings.push(binding);
                }
            }
            if !state.cursor_set && seat.version() >= 2 {
                state.cursor_set = true;
                if let Some(theme) = &self.config.appearance.cursor_theme {
                    seat.set_xcursor_theme(theme.clone(), self.config.appearance.cursor_size);
                }
            }
            for binding in state.key_bindings.drain(..) {
                binding.destroy();
            }
            for (chord, action) in &self.bindings {
                let binding = self.keyboard.get_xkb_binding(
                    seat,
                    chord.keysym,
                    Modifiers::from_bits_truncate(chord.modifiers),
                    qh,
                    (id.clone(), action.clone()),
                );
                binding.enable();
                state.key_bindings.push(binding);
            }
        }
    }

    fn sync_android_pointer_bindings(&mut self, qh: &QueueHandle<Self>) {
        // River consumes clicks that match a binding, so only enable these over Waydroid.
        for (id, (seat, state)) in &mut self.seats {
            let enabled = self.config.android_mode.enabled
                && !self.locked
                && !self.game_mode
                && state.hovered.as_ref().is_some_and(|id| {
                    self.android_parked.as_ref() != Some(id)
                        && self.windows.get(id).is_some_and(|window| {
                            android::is_home(window.app_id.as_deref())
                                && window.mapped
                                && window.project == self.active_project
                                && window.output.is_some()
                        })
                });
            if state.android_pointer_bindings_enabled == enabled {
                continue;
            }
            state.android_pointer_bindings_enabled = enabled;
            let bindings = state.android_pointer_bindings.get_or_insert_with(|| {
                [
                    (Modifiers::Mod1, PointerAction::Move),
                    (Modifiers::Mod1 | Modifiers::Shift, PointerAction::Resize),
                ]
                .map(|(modifiers, action)| {
                    seat.get_pointer_binding(BTN_LEFT, modifiers, qh, (id.clone(), action))
                })
            });
            for binding in bindings {
                if enabled {
                    binding.enable();
                } else {
                    binding.disable();
                }
            }
        }
    }

    fn manage(&mut self, qh: &QueueHandle<Self>) {
        self.timer_requested = false;
        self.handle_android_messages();
        self.apply_settings_requests();
        self.tick();
        self.install_bindings(qh);
        self.place_new_windows();
        self.sync_window_assignments();
        self.apply_actions(qh);
        self.sync_android();
        self.handle_window_requests();
        self.advance_restore();
        self.advance_login_restore();
        self.update_tile_resizes();
        self.update_drags();
        self.arrange_windows();
        self.sync_android_pointer_bindings(qh);
        self.restore_focus();
        self.sync_desktop_focus();
        self.sync_services(qh);
        self.save_runtime_state();
        self.autosave();
    }

    fn floating_offset(&self, window: &Window, output: &Output) -> Point {
        let (offset, size) = match window.parent.as_ref().and_then(|id| self.windows.get(id)) {
            Some(parent) => match parent.arrangement {
                Arrangement::Tiled(tile) | Arrangement::Maximized(tile) => (tile.offset, tile.size),
                Arrangement::Fullscreen(_) => ((0, 0), output.dimensions),
                Arrangement::Floating if parent.positioned => {
                    (output.clamp_offset(parent.offset), parent.dimensions)
                }
                Arrangement::Floating => (self.floating_offset(parent, output), parent.dimensions),
            },
            None => {
                let area = output.work_area();
                (area.offset, area.size)
            }
        };
        let (width, height) = window.dimensions;
        let top = PANEL_HEIGHT.min((output.dimensions.1 - 1).max(0));
        (
            (offset.0 + (size.0 - width) / 2).clamp(0, (output.dimensions.0 - width).max(0)),
            (offset.1 + (size.1 - height) / 2).clamp(top, (output.dimensions.1 - height).max(top)),
        )
    }

    fn panel_state(&self) -> PanelState {
        let mut occupied = [false; PROJECT_COUNT];
        for window in self.windows.values() {
            occupied[window.project] = true;
        }
        let focused: HashSet<_> = self
            .seats
            .values()
            .filter_map(|(_, seat)| seat.focused.clone())
            .map(|id| self.family_root(id))
            .collect();
        let tasks = self
            .visible_roots()
            .into_iter()
            .map(|id| {
                let window = &self.windows[&id];
                let label = if window.title.is_empty() {
                    window.app_id.clone().unwrap_or_else(|| "?".into())
                } else {
                    window.title.clone()
                };
                Task {
                    focused: focused.contains(&id),
                    maximized: window.maximized,
                    floating: window.floating,
                    id,
                    label,
                }
            })
            .collect();
        PanelState {
            active: self.active_project,
            occupied,
            urgent: self.urgent,
            layout: self.layouts[self.active_project].0,
            tasks,
            clock: self.clock.clone(),
            battery: self.battery,
            keyboard_layout: (self.input.layout_count() > 1)
                .then(|| self.input.layout_name.clone())
                .flatten(),
            unread: self.desktop.notifications.unread,
            dnd: self.desktop.notifications.do_not_disturb,
            night_light: self.night_light.active(),
            game_mode: self.game_mode,
            android_mode: self.desktop.android_mode,
        }
    }

    fn render(&mut self, qh: &QueueHandle<Self>) {
        let frame = self.transition_frame();
        let previous = frame.as_ref().map(|frame| frame.from);
        let front = frame.as_ref().map(|frame| frame.front);
        let parked = self
            .android_parked
            .as_ref()
            .map(|id| self.family(id))
            .unwrap_or_default();
        if self.transition_front != front {
            self.restack = true;
            self.transition_front = front;
        }
        let dialog_offsets: HashMap<_, _> = self
            .windows
            .iter()
            .filter(|(_, window)| {
                (window.project == self.active_project || previous == Some(window.project))
                    && window.arrangement == Arrangement::Floating
                    && !window.positioned
            })
            .filter_map(|(id, window)| {
                let (_, output) = self
                    .outputs
                    .iter()
                    .find(|(id, _)| Some(id) == window.output.as_ref())?;
                Some((id.clone(), self.floating_offset(window, output)))
            })
            .collect();
        let (red, green, blue, border_width) = self.border;
        for (id, window) in &mut self.windows {
            let output = window.output.as_ref().and_then(|id| {
                self.outputs
                    .iter()
                    .find(|(output, _)| output == id)
                    .map(|(_, state)| state)
            });
            let visible = (window.project == self.active_project
                || previous == Some(window.project))
                && !parked.contains(id);
            let border = border_width > 0
                && window.project == self.active_project
                && output.is_some()
                && matches!(
                    window.arrangement,
                    Arrangement::Floating | Arrangement::Tiled(_)
                )
                && self
                    .seats
                    .values()
                    .any(|(_, seat)| seat.focused.as_ref() == Some(id));
            if border != window.focused_border {
                let channel = |value: u32| value * 0x0101_0101;
                window.handle.set_borders(
                    Edges::all(),
                    if border { border_width } else { 0 },
                    channel(red),
                    channel(green),
                    channel(blue),
                    u32::MAX,
                );
                window.focused_border = border;
            }
            if let Some(output) = output.filter(|_| visible) {
                let drag = self
                    .seats
                    .values()
                    .filter_map(|(_, seat)| seat.drag.as_ref())
                    .find(|drag| &drag.window == id);
                let layout_offset = drag.and_then(|drag| {
                    drag.layout_move
                        .as_ref()
                        .map(|layout| drag.offset(layout.delta))
                });
                let (mut offset, size) = match window.arrangement {
                    Arrangement::Fullscreen(_) => {
                        // River owns fullscreen geometry. The drop can change its output.
                        window.show(true);
                        continue;
                    }
                    Arrangement::Tiled(tile) | Arrangement::Maximized(tile) => {
                        (layout_offset.unwrap_or(tile.offset), tile.size)
                    }
                    Arrangement::Floating if !window.positioned => {
                        window.offset = dialog_offsets[id];
                        (window.offset, (0, 0))
                    }
                    Arrangement::Floating if drag.is_some() => (window.offset, (0, 0)),
                    Arrangement::Floating => (output.clamp_offset(window.offset), (0, 0)),
                };
                let mut clip = (0, 0, size.0, size.1);
                if let Some(frame) = &frame {
                    let shift = frame.offset(window.project, output.dimensions);
                    offset = (
                        offset.0.saturating_add(shift.0),
                        offset.1.saturating_add(shift.1),
                    );
                    let Some(bounds) = transition::clip(offset, output.dimensions, size) else {
                        window.show(false);
                        continue;
                    };
                    clip = bounds;
                }
                window.show(true);
                let (x, y) = output.position_at(offset);
                window.node.set_position(x, y);
                if window.handle.version() >= 2 && clip != window.rendered_clip {
                    window.handle.set_clip_box(clip.0, clip.1, clip.2, clip.3);
                    window.rendered_clip = clip;
                }
            } else {
                window.show(false);
            }
        }
        if std::mem::take(&mut self.restack) {
            let mut placed = HashSet::new();
            let mut ancestors = Vec::new();
            let in_front = |id: &&ObjectId| {
                self.windows
                    .get(*id)
                    .is_some_and(|window| Some(window.project) == front)
            };
            let floating_last = |id: &&ObjectId| {
                self.windows
                    .get(*id)
                    .is_some_and(|window| window.floating && window.parent.is_none())
            };
            let ordered = self
                .stack
                .iter()
                .filter(|id| !in_front(id) && !floating_last(id))
                .chain(
                    self.stack
                        .iter()
                        .filter(|id| !in_front(id) && floating_last(id)),
                )
                .chain(self.stack.iter().filter(in_front));
            for id in ordered {
                // Emit ancestors before their children even if the parent was last focused.
                let mut next = Some(id);
                while let Some((id, window)) =
                    next.and_then(|id| self.windows.get(id).map(|window| (id, window)))
                {
                    if !placed.insert(id) {
                        break;
                    }
                    ancestors.push(&window.node);
                    next = window.parent.as_ref();
                }
                for node in ancestors.drain(..).rev() {
                    node.place_top();
                }
            }
        }
        self.update_launcher_locations();
        let panel = self.panel_state();
        let fullscreen_outputs = self
            .windows
            .iter()
            .filter(|(id, _)| !parked.contains(id))
            .filter_map(|(_, window)| match &window.arrangement {
                Arrangement::Fullscreen(output) => Some(output),
                _ => None,
            })
            .collect();
        let toast_output = self
            .seats
            .values()
            .next()
            .and_then(|(_, seat)| self.preferred_output(seat));
        if let Err(error) = self.desktop.render(
            &self.outputs,
            &panel,
            &fullscreen_outputs,
            toast_output.as_ref(),
            qh,
        ) {
            log!("desktop rendering failed: {error}");
        }
    }

    fn transition_frame(&mut self) -> Option<Frame> {
        self.next_frame = None;
        let transition = self.transition.as_ref()?;
        let now = Instant::now();
        let frame = transition.frame(now).filter(|frame| {
            !self.windows.values().any(|window| {
                (window.project == self.active_project || window.project == frame.from)
                    && window.fullscreen
            })
        });
        self.next_frame = frame.as_ref().map(|_| transition.next_frame(now));
        if frame.is_none() {
            self.transition = None;
        }
        frame
    }

    fn idle_changed(&mut self, kind: idle::IdleKind, idle: bool) {
        match (kind, idle) {
            (idle::IdleKind::Lock, true) => self.lock(),
            (idle::IdleKind::ScreenOff, true) => {
                let outputs = self.wl_outputs();
                self.idle.set_screens(false, &outputs, &self.qh);
            }
            (idle::IdleKind::ScreenOff, false) => {
                let outputs = self.wl_outputs();
                self.idle.set_screens(true, &outputs, &self.qh);
            }
            (idle::IdleKind::Lock, false) => {}
        }
    }

    /// Work that background threads finished.
    fn background(&mut self) {
        let mut changed = self.desktop.update_quick_settings();
        while let Ok(event) = self.event_queue.try_recv() {
            changed = true;
            self.handle_event(event);
        }
        if changed {
            self.request_manage();
        }
    }

    fn mark_urgent(&mut self, notification: &notify::Notification) {
        let names: Vec<String> = [
            notification.desktop_entry.clone(),
            Some(notification.app_name.clone()),
        ]
        .into_iter()
        .flatten()
        .filter(|name| !name.is_empty())
        .map(|name| name.to_lowercase())
        .collect();
        if names.is_empty() {
            return;
        }
        for window in self.windows.values() {
            if window.project == self.active_project || window.parent.is_some() {
                continue;
            }
            let Some(app_id) = window.app_id.as_deref().map(str::to_lowercase) else {
                continue;
            };
            if names
                .iter()
                .any(|name| session::same_app_id(name, &app_id) || app_id.ends_with(name.as_str()))
            {
                self.urgent[window.project] = true;
            }
        }
    }

    fn handle_event(&mut self, event: Event) {
        match event {
            Event::Settings(message) => self.settings_requests.push(message),
            Event::Android(message) => self.android_messages.push(message),
            Event::ConfigChanged => self.config_file_changed(),
            Event::Notify(notification) => {
                self.mark_urgent(&notification);
                self.desktop.notifications.add(notification, Instant::now());
                self.desktop.refresh_popup();
            }
            Event::CloseNotification(id) => {
                if self.desktop.notifications.close(id).is_some() {
                    if let Some(bus) = &self.session_bus {
                        bus.notification_closed(id, notify::CloseReason::Closed as u32);
                    }
                }
            }
            Event::Tray(items) => self.desktop.set_tray(items),
            Event::TrayMenu { key, items } => self.desktop.tray_menu(key, items),
            Event::Inhibited(inhibited) => self.dbus_inhibited = inhibited,
            Event::PrepareForSleep(true) => {
                if self.config.idle.lock_before_sleep {
                    self.lock();
                    self.sleep_release = Some(Instant::now() + Duration::from_secs(3));
                } else {
                    self.release_sleep();
                }
            }
            Event::PrepareForSleep(false) => {
                let outputs = self.wl_outputs();
                self.idle.set_screens(true, &outputs, &self.qh);
                self.idle.reset();
                if self.config.idle.lock_before_sleep {
                    if let Some(system) = &self.system_bus {
                        system.send(bus::SystemCommand::TakeSleepLock);
                    }
                }
            }
            Event::LockRequested => self.lock(),
            Event::CanHibernate(can) => self.desktop.can_hibernate = can,
            Event::ClipboardText(text) => {
                self.clipboard.record(text);
                self.desktop.set_clipboard_view(&self.clipboard.history);
            }
            Event::Screenshot(Ok(path)) => {
                if let Ok(bytes) = fs::read(&path) {
                    let qh = self.qh.clone();
                    self.clipboard.set(vec!["image/png".into()], bytes, &qh);
                }
                let id = self.desktop.notice_with_body(
                    locale::tr("Screenshot saved").into(),
                    format!(
                        "{}\n{}",
                        path.file_name().unwrap_or_default().to_string_lossy(),
                        locale::tr("Copied to the clipboard · click to open")
                    ),
                );
                self.desktop.add_default_action(id);
                self.internal_actions.insert(id, path);
            }
            Event::Screenshot(Err(error)) | Event::Error(error) => {
                self.desktop.error(io::Error::other(error));
            }
            Event::Osd { kind, value, muted } => self.osd(kind, value, muted),
        }
    }

    fn apply_settings_requests(&mut self) {
        use settings::{Message, Request};
        for message in std::mem::take(&mut self.settings_requests) {
            let page;
            let result = match message {
                Message::Request(Request::Preview { path, mode }) => {
                    page = "wallpaper";
                    let result = settings::wallpaper(path, &mode)
                        .and_then(|preview| self.desktop.set_wallpaper(&preview));
                    self.settings_preview |= result.is_ok();
                    result
                }
                Message::Closed(failed) => {
                    self.settings_window = None;
                    if failed {
                        self.desktop.error(io::Error::other(locale::tr(
                            "Settings requires Python, PyGObject and GTK 4",
                        )));
                    }
                    let _ = self.restore_wallpaper();
                    continue;
                }
                Message::DisplaysApplied(error) => {
                    let available = self.input.keyboard_settings_available();
                    let rollback = self.display_rollback.take();
                    let reply = match (error, rollback) {
                        (None, _) => {
                            serde_json::json!({"page": "display", "saved": true, "settings": settings::snapshot(&self.config, "display", available)})
                        }
                        (Some(error), rollback) => {
                            // Put the file back so the refused settings do not return at login.
                            if let Some((path, source)) = rollback {
                                match settings::write(&path, &source)
                                    .map_err(|error| error.to_string())
                                    .and_then(|_| config::parse(&source))
                                {
                                    Ok(config) => {
                                        self.apply_config(config, None);
                                        self.applied_outputs.extend(
                                            self.config.outputs.iter().map(|o| o.name.clone()),
                                        );
                                    }
                                    Err(error) => self.desktop.error(io::Error::other(error)),
                                }
                            }
                            serde_json::json!({"page": "display", "error": error, "apply": true})
                        }
                    };
                    if let Some(sender) = &self.settings_window {
                        let _ = sender.send(reply);
                    }
                    continue;
                }
                Message::Request(Request::CancelPreview) => {
                    page = "wallpaper";
                    self.restore_wallpaper()
                }
                Message::Request(Request::Android(request)) => {
                    self.android_request(request);
                    continue;
                }
                Message::Request(Request::Apply {
                    page: name,
                    changes,
                }) => {
                    let available = self.input.keyboard_settings_available();
                    let changed_outputs: Vec<String> = changes
                        .get("outputs")
                        .and_then(|outputs| outputs.as_array())
                        .into_iter()
                        .flatten()
                        .filter_map(|output| output["name"].as_str().map(str::to_owned))
                        .collect();
                    let edit = (|| -> Result<(Config, PathBuf, String), String> {
                        let path = ensure_config_file().map_err(|error| error.to_string())?;
                        let source =
                            fs::read_to_string(&path).map_err(|error| error.to_string())?;
                        let (text, config) = settings::edit(&source, &name, changes, available)?;
                        settings::write(&path, &text).map_err(|error| error.to_string())?;
                        Ok((config, path, source))
                    })();
                    let reply = match edit {
                        Ok((config, path, source)) if name == "display" => {
                            self.apply_config(config, None);
                            // Apply only the edited displays now, together; the rest are
                            // already as configured. The reply waits for wlr-randr.
                            self.applied_outputs
                                .extend(self.config.outputs.iter().map(|o| o.name.clone()));
                            let outputs: Vec<_> = self
                                .config
                                .outputs
                                .iter()
                                .filter(|output| changed_outputs.contains(&output.name))
                                .cloned()
                                .collect();
                            self.display_rollback = Some((path, source));
                            let events = self.events.clone();
                            apply_outputs(&outputs, move |error| {
                                events.send(Event::Settings(settings::Message::DisplaysApplied(
                                    error,
                                )));
                            });
                            continue;
                        }
                        Ok((config, _, _)) => {
                            self.apply_config(config, None);
                            serde_json::json!({"page": name, "saved": true, "settings": settings::snapshot(&self.config, &name, available)})
                        }
                        Err(error) => {
                            serde_json::json!({"page": name, "error": error, "apply": true})
                        }
                    };
                    if let Some(sender) = &self.settings_window {
                        let _ = sender.send(reply);
                    }
                    continue;
                }
            };
            if let Some(sender) = &self.settings_window {
                let _ = sender.send(serde_json::json!({"page": page, "error": result.err()}));
            }
        }
    }

    fn restore_wallpaper(&mut self) -> Result<(), String> {
        if !std::mem::take(&mut self.settings_preview) {
            return Ok(());
        }
        self.desktop.set_wallpaper(&Wallpaper {
            path: self.config.appearance.wallpaper.clone(),
            mode: self.config.appearance.wallpaper_mode,
        })
    }
}

/// Runs wlr-randr on a background thread for these displays and reports any error.
fn apply_outputs(
    outputs: &[config::OutputConfig],
    done: impl FnOnce(Option<String>) + Send + 'static,
) {
    if outputs.is_empty() {
        return done(None);
    }
    let args: Vec<String> = outputs
        .iter()
        .flat_map(config::OutputConfig::wlr_randr_args)
        .collect();
    std::thread::spawn(move || {
        done(
            match std::process::Command::new("wlr-randr").args(&args).output() {
                Ok(output) if output.status.success() => None,
                Ok(output) => Some(format!(
                    "wlr-randr: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                )),
                Err(error) => Some(format!(
                    "{}: wlr-randr: {error}",
                    locale::tr("Display configuration needs wlr-randr")
                )),
            },
        )
    });
}

fn debug_enabled() -> bool {
    static DEBUG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *DEBUG.get_or_init(|| env::var_os("KAWARAWM_DEBUG").is_some_and(|value| value != "0"))
}

const DEFAULT_CONFIG: &str = include_str!("../data/config.toml");

fn ensure_config_file() -> io::Result<PathBuf> {
    let path = config::path().ok_or_else(|| io::Error::other("No configuration directory"))?;
    if !path.exists() {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, DEFAULT_CONFIG)?;
    }
    Ok(path)
}

impl Dispatch<wl_registry::WlRegistry, wayland_client::globals::GlobalListContents> for Wm {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &wayland_client::globals::GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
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
        wm.background();
    }
}

impl Dispatch<RiverWindowManagerV1, ()> for Wm {
    wayland_client::event_created_child!(Wm, RiverWindowManagerV1, [
        river_window_manager_v1::EVT_WINDOW_OPCODE => (RiverWindowV1, ()),
        river_window_manager_v1::EVT_OUTPUT_OPCODE => (RiverOutputV1, ()),
        river_window_manager_v1::EVT_SEAT_OPCODE => (RiverSeatV1, ())
    ]);

    fn event(
        wm: &mut Self,
        manager: &RiverWindowManagerV1,
        event: river_window_manager_v1::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        use river_window_manager_v1::Event;
        match event {
            Event::Window { id } => {
                let node = id.get_node(qh, ());
                wm.pending_windows.push(id.id());
                wm.windows.insert(
                    id.id(),
                    Window {
                        handle: id,
                        node,
                        parent: None,
                        app_id: None,
                        title: String::new(),
                        identifier: None,
                        arrival: wm.next_window_order,
                        order: wm.next_window_order,
                        slot: None,
                        dimensions: (0, 0),
                        floating_dimensions: (0, 0),
                        limits: SizeLimits::default(),
                        fullscreen: false,
                        maximized: false,
                        floating: false,
                        mapped: false,
                        mapped_at: None,
                        interacted: false,
                        arrangement: Arrangement::Floating,
                        rendered_clip: (0, 0, 0, 0),
                        focused_border: false,
                        project: wm.active_project,
                        output: None,
                        offset: (0, 0),
                        positioned: false,
                        shown: true,
                    },
                );
                wm.next_window_order += 1;
            }
            Event::Output { id } => {
                log!("output added: {}", id.id());
                let layer = wm
                    .layer_shell
                    .as_ref()
                    .map(|shell| shell.get_output(&id, qh, id.id()));
                wm.outputs.push((
                    id.id(),
                    Output {
                        handle: id,
                        wl_output: None,
                        layer,
                        name: None,
                        position: (0, 0),
                        dimensions: (0, 0),
                        non_exclusive: None,
                    },
                ));
            }
            Event::Seat { id } => {
                let layer = wm
                    .layer_shell
                    .as_ref()
                    .map(|shell| shell.get_seat(&id, qh, id.id()));
                wm.new_seats.push(id.id());
                wm.seats.insert(
                    id.id(),
                    (
                        id,
                        Seat {
                            layer,
                            ..Seat::default()
                        },
                    ),
                );
            }
            Event::ManageStart => {
                wm.manage(qh);
                manager.manage_finish();
            }
            Event::RenderStart => {
                wm.render(qh);
                manager.render_finish();
            }
            Event::SessionLocked => {
                wm.locked = true;
                wm.lock_started = None;
                wm.desktop.close_menu();
                if wm.sleep_release.is_some() {
                    wm.release_sleep();
                }
            }
            Event::SessionUnlocked => {
                wm.locked = false;
                let outputs = wm.wl_outputs();
                wm.idle.set_screens(true, &outputs, qh);
                wm.idle.reset();
                wm.request_manage();
            }
            Event::Unavailable => {
                log!("River is already controlled by another WM");
                manager.destroy();
                wm.finished = true;
            }
            Event::Finished => {
                manager.destroy();
                wm.finished = true;
            }
        }
    }
}

impl Dispatch<RiverWindowV1, ()> for Wm {
    fn event(
        wm: &mut Self,
        window: &RiverWindowV1,
        event: river_window_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            river_window_v1::Event::Closed => {
                let id = window.id();
                if wm.android_windowed.as_ref() == Some(&id) {
                    wm.android_windowed = None;
                }
                if wm.android_parked.as_ref() == Some(&id) {
                    wm.android_parked = None;
                }
                if let Some(state) = wm.windows.remove(&id) {
                    state.node.destroy();
                }
                for child in wm
                    .windows
                    .values_mut()
                    .filter(|child| child.parent.as_ref() == Some(&id))
                {
                    child.parent = None;
                }
                wm.stack.retain(|member| member != &id);
                window.destroy();
            }
            river_window_v1::Event::Title { title } => {
                if let Some(state) = wm.windows.get_mut(&window.id()) {
                    state.title = title.unwrap_or_default();
                }
            }
            river_window_v1::Event::AppId { app_id } => {
                if let Some(state) = wm.windows.get_mut(&window.id()) {
                    state.app_id = app_id.filter(|id| !id.is_empty());
                }
            }
            river_window_v1::Event::Identifier { identifier } => {
                if let Some(state) = wm.windows.get_mut(&window.id()) {
                    state.identifier = Some(identifier);
                }
            }
            river_window_v1::Event::Parent { parent } => {
                if let Some(state) = wm.windows.get_mut(&window.id()) {
                    let parent = parent.map(|parent| parent.id());
                    if state.parent != parent {
                        state.parent = parent;
                        state.positioned = false;
                    }
                    wm.restack = true;
                }
            }
            river_window_v1::Event::Dimensions { width, height } => {
                if let Some(state) = wm.windows.get_mut(&window.id()) {
                    state.dimensions = (width, height);
                    state.mapped |= width > 0 && height > 0;
                    if state.mapped && state.mapped_at.is_none() {
                        state.mapped_at = Some(Instant::now());
                    }
                    if state.arrangement == Arrangement::Floating {
                        state.floating_dimensions = state.dimensions;
                    }
                }
            }
            river_window_v1::Event::DimensionsHint {
                min_width,
                min_height,
                max_width,
                max_height,
            } => {
                if let Some(state) = wm.windows.get_mut(&window.id()) {
                    state.limits = SizeLimits {
                        min: (min_width, min_height),
                        max: (max_width, max_height),
                    };
                }
            }
            river_window_v1::Event::PointerMoveRequested { seat } => {
                if debug_enabled() {
                    log!(
                        "move requested by {:?}",
                        wm.windows.get(&window.id()).and_then(|w| w.app_id.clone())
                    );
                }
                if let Some((_, state)) = wm
                    .seats
                    .get_mut(&seat.id())
                    .filter(|(_, state)| state.drag.is_none())
                {
                    state.pending_drag = Some(PendingDrag {
                        window: window.id(),
                        edges: None,
                        float_tiled: false,
                    });
                }
            }
            river_window_v1::Event::PointerResizeRequested {
                seat,
                edges: WEnum::Value(edges),
            } => {
                if let Some((_, state)) = wm
                    .seats
                    .get_mut(&seat.id())
                    .filter(|(_, state)| state.drag.is_none())
                {
                    state.pending_drag = Some(PendingDrag {
                        window: window.id(),
                        edges: Some(edges),
                        float_tiled: false,
                    });
                }
            }
            river_window_v1::Event::MaximizeRequested => {
                // Apps that remember being maximized ask for it before their first frame, or
                // just after it: Firefox-based browsers restore the size mode once the window
                // is open. Honouring that would cover the other tiles, so a new window joins
                // the tiling first. A request the user caused, such as a title bar double
                // click, still maximizes, as does any request once the window has settled.
                let honoured = wm.windows.get(&window.id()).is_some_and(|state| {
                    state
                        .mapped_at
                        .is_some_and(|at| state.interacted || at.elapsed() >= RESTORE_GRACE)
                });
                if honoured {
                    wm.window_requests
                        .push((window.id(), WindowRequest::Maximize(true)));
                } else if debug_enabled() {
                    log!("ignored a maximize request from a window that just appeared");
                }
            }
            river_window_v1::Event::UnmaximizeRequested => wm
                .window_requests
                .push((window.id(), WindowRequest::Maximize(false))),
            river_window_v1::Event::FullscreenRequested { output } => wm.window_requests.push((
                window.id(),
                WindowRequest::Fullscreen(output.map(|output| output.id())),
            )),
            river_window_v1::Event::ExitFullscreenRequested => wm
                .window_requests
                .push((window.id(), WindowRequest::Unfullscreen)),
            _ => {}
        }
    }
}

impl Dispatch<RiverSeatV1, ()> for Wm {
    fn event(
        wm: &mut Self,
        seat: &RiverSeatV1,
        event: river_seat_v1::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        use river_seat_v1::Event;
        let Some((_, state)) = wm.seats.get_mut(&seat.id()) else {
            return;
        };
        match event {
            Event::Removed => {
                wm.desktop.remove_seat(&seat.id());
                wm.clipboard.remove_seat(&seat.id());
                let (_, state) = wm.seats.remove(&seat.id()).unwrap();
                for binding in state
                    .pointer_bindings
                    .into_iter()
                    .chain(state.android_pointer_bindings.into_iter().flatten())
                {
                    binding.destroy();
                }
                for binding in state.key_bindings {
                    binding.destroy();
                }
                if let Some(layer) = state.layer {
                    layer.destroy();
                }
                seat.destroy();
                wm.idle.reset();
            }
            Event::WlSeat { name } => {
                wm.desktop.bind_seat(seat.id(), name, qh);
                wm.idle.reset();
            }
            Event::WindowInteraction { window } => {
                if let Some(state) = wm.windows.get_mut(&window.id()) {
                    state.interacted |= state.mapped;
                }
                wm.pending_actions
                    .push((seat.id(), Action::Focus(window.id())));
            }
            Event::PointerEnter { window } => state.hovered = Some(window.id()),
            Event::PointerLeave => state.hovered = None,
            Event::PointerPosition { x, y } => state.pointer = Some((x, y)),
            Event::OpDelta { dx, dy } => {
                if let Some(resize) = state.tile_resize.as_mut().filter(|_| !state.released_drag) {
                    resize.delta = (dx, dy);
                }
                if let Some(drag) = state.drag.as_mut().filter(|_| !state.released_drag) {
                    if let Some(layout) = &mut drag.layout_move {
                        layout.delta = (dx, dy);
                    } else if let Some(resize) = &mut drag.resize {
                        resize.delta = (dx, dy);
                    } else if let Some(window) = wm.windows.get_mut(&drag.window) {
                        window.offset = drag.offset((dx, dy));
                    }
                }
            }
            Event::OpRelease => state.released_drag = true,
            _ => {}
        }
    }
}

impl Dispatch<RiverOutputV1, ()> for Wm {
    fn event(
        wm: &mut Self,
        output: &RiverOutputV1,
        event: river_output_v1::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let Some((_, state)) = wm.outputs.iter_mut().find(|(id, _)| *id == output.id()) else {
            return;
        };
        match event {
            river_output_v1::Event::WlOutput { name } => {
                state.wl_output = wm.desktop.bind_output(output.id(), name, qh);
            }
            river_output_v1::Event::Position { x, y } => state.position = (x, y),
            river_output_v1::Event::Dimensions { width, height } => {
                state.dimensions = (width, height);
                log!("output {}: {width} × {height}", output.id());
            }
            river_output_v1::Event::Removed => {
                if let Some(wl_output) = state.wl_output.take() {
                    wl_output.release();
                }
                if let Some(layer) = state.layer.take() {
                    layer.destroy();
                }
                wm.desktop.remove_output(&output.id());
                wm.idle.remove_output(&output.id());
                wm.outputs.retain(|(id, _)| *id != output.id());
                output.destroy();
            }
        }
    }
}

impl Dispatch<wl_output::WlOutput, ObjectId> for Wm {
    fn event(
        wm: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        id: &ObjectId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event {
            if let Some((_, output)) = wm.outputs.iter_mut().find(|(known, _)| known == id) {
                output.name = Some(name);
            }
            wm.request_manage();
        }
    }
}

impl Dispatch<RiverLayerShellOutputV1, ObjectId> for Wm {
    fn event(
        wm: &mut Self,
        _: &RiverLayerShellOutputV1,
        event: river_layer_shell_output_v1::Event,
        id: &ObjectId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let river_layer_shell_output_v1::Event::NonExclusiveArea {
            x,
            y,
            width,
            height,
        } = event;
        if let Some((_, output)) = wm.outputs.iter_mut().find(|(known, _)| known == id) {
            output.non_exclusive = Some(Tile {
                offset: (x, y),
                size: (width, height),
            });
        }
    }
}

impl Dispatch<RiverLayerShellSeatV1, ObjectId> for Wm {
    fn event(
        wm: &mut Self,
        _: &RiverLayerShellSeatV1,
        event: river_layer_shell_seat_v1::Event,
        id: &ObjectId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some((handle, state)) = wm.seats.get_mut(id) else {
            return;
        };
        match event {
            river_layer_shell_seat_v1::Event::FocusExclusive => {
                // River ignores focus requests while a layer surface has exclusive focus.
                state.layer_focus = true;
                state.shell_focused = None;
            }
            river_layer_shell_seat_v1::Event::FocusNonExclusive => {
                state.layer_focus = false;
                state.shell_focused = None;
            }
            river_layer_shell_seat_v1::Event::FocusNone => {
                if std::mem::take(&mut state.layer_focus) && wm.desktop.menu_focus(id).is_none() {
                    if let Some(window) = state.focused.as_ref().and_then(|id| wm.windows.get(id)) {
                        handle.focus_window(&window.handle);
                    }
                }
            }
        }
    }
}

impl Dispatch<RiverPointerBindingV1, (ObjectId, PointerAction)> for Wm {
    fn event(
        wm: &mut Self,
        _: &RiverPointerBindingV1,
        event: river_pointer_binding_v1::Event,
        (seat, action): &(ObjectId, PointerAction),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if !matches!(event, river_pointer_binding_v1::Event::Pressed) {
            return;
        }
        let Some((_, state)) = wm.seats.get_mut(seat) else {
            return;
        };
        let Some(window) = state.hovered.clone() else {
            return;
        };
        match action {
            PointerAction::Close => wm
                .pending_actions
                .push((seat.clone(), Action::Close(window))),
            PointerAction::Move | PointerAction::Resize if state.drag.is_none() => {
                let edges =
                    matches!(action, PointerAction::Resize).then_some(Edges::Right | Edges::Bottom);
                state.pending_drag = Some(PendingDrag {
                    window: window.clone(),
                    edges,
                    float_tiled: true,
                });
                wm.pending_actions
                    .push((seat.clone(), Action::Focus(window)));
            }
            _ => {}
        }
    }
}

impl Dispatch<RiverXkbBindingV1, (ObjectId, Action)> for Wm {
    fn event(
        wm: &mut Self,
        _: &RiverXkbBindingV1,
        event: river_xkb_binding_v1::Event,
        action: &(ObjectId, Action),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, river_xkb_binding_v1::Event::Pressed) {
            wm.pending_actions.push(action.clone());
        }
    }
}

wayland_client::delegate_noop!(Wm: ignore RiverNodeV1);
wayland_client::delegate_noop!(Wm: ignore RiverXkbBindingsV1);
wayland_client::delegate_noop!(Wm: ignore RiverLayerShellV1);

fn dispatch_until(
    queue: &mut EventQueue<Wm>,
    wm: &mut Wm,
    manager: &RiverWindowManagerV1,
    deadline: Instant,
) -> Result<(), Box<dyn Error>> {
    use rustix::{
        event::{poll, PollFd, PollFlags, Timespec},
        io::Errno,
    };

    queue.dispatch_pending(wm)?;
    if wm.finished || wm.next_deadline() != Some(deadline) {
        return Ok(());
    }
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        wm.timer_requested = true;
        manager.manage_dirty();
        return Ok(());
    }
    let interests = match queue.flush() {
        Ok(()) => PollFlags::IN,
        Err(WaylandError::Io(error)) if error.kind() == std::io::ErrorKind::WouldBlock => {
            PollFlags::IN | PollFlags::OUT
        }
        Err(error) => return Err(error.into()),
    };
    let Some(read) = queue.prepare_read() else {
        return Ok(());
    };
    let timeout = Timespec {
        tv_sec: remaining.as_secs() as i64,
        tv_nsec: remaining.subsec_nanos().into(),
    };
    let mut fd = [PollFd::from_borrowed_fd(read.connection_fd(), interests)];
    match poll(&mut fd, Some(&timeout)) {
        Ok(_)
            if fd[0]
                .revents()
                .intersects(PollFlags::IN | PollFlags::ERR | PollFlags::HUP) =>
        {
            match read.read() {
                Ok(_) => {}
                Err(WaylandError::Io(error)) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(_) | Err(Errno::INTR) => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

/// Exports settings that launched programs read, before any thread starts.
fn prepare_environment(config: &Config) {
    let set_default = |key: &str, value: Option<String>| {
        if env::var_os(key).is_none_or(|current| current.is_empty()) {
            if let Some(value) = value {
                env::set_var(key, value);
            }
        }
    };
    set_default("KAWARAWM_TERMINAL", config.general.terminal.clone());
    if let Some(theme) = &config.appearance.cursor_theme {
        set_default("XCURSOR_THEME", Some(theme.clone()));
        set_default(
            "XCURSOR_SIZE",
            Some(config.appearance.cursor_size.to_string()),
        );
    }
}

fn start_services(events: &Events) -> (Option<bus::Session>, Option<bus::System>) {
    let session = bus::Session::start(events)
        .map_err(|error| log!("{error}"))
        .ok();
    let system = bus::System::start(events)
        .map_err(|error| log!("{error}"))
        .ok();
    (session, system)
}

/// The previous session's projects that had windows, or nothing to restore.
fn login_restore() -> Option<LoginRestore> {
    let autosave = session::autosave_path()
        .and_then(|path| session::load_autosave(&path))
        .map_err(|error| {
            if error.kind() != io::ErrorKind::NotFound {
                log!("previous session: {error}");
            }
        })
        .ok()?;
    let projects: VecDeque<_> = autosave
        .projects
        .into_iter()
        .take(PROJECT_COUNT)
        .enumerate()
        .filter(|(_, saved)| !saved.windows.is_empty())
        .collect();
    (!projects.is_empty()).then(|| LoginRestore {
        start: Instant::now() + LOGIN_RESTORE_DELAY,
        projects,
        active_project: autosave.active_project.min(PROJECT_COUNT - 1),
        progress: None,
    })
}

fn bind_optional<I>(
    globals: &GlobalList,
    qh: &QueueHandle<Wm>,
    version: std::ops::RangeInclusive<u32>,
) -> Option<I>
where
    I: Proxy + 'static,
    Wm: Dispatch<I, ()>,
{
    globals.bind(qh, version, ()).ok()
}

fn main() -> Result<(), Box<dyn Error>> {
    log::init();
    let (config, config_error) = config::load();
    prepare_environment(&config);
    let restarted = env::var_os("KAWARAWM_RESTARTED").is_some();
    if !restarted {
        state::remove();
    }
    let saved_state = restarted.then(state::load).flatten();

    let connection = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<Wm>(&connection)?;
    let qh = queue.handle();
    let manager: RiverWindowManagerV1 = globals.bind(&qh, 1..=4, ())?;
    let keyboard = globals.bind(&qh, 1..=1, ())?;
    let (events, event_queue) = Events::new(connection.clone(), qh.clone());
    let wallpaper = Wallpaper {
        path: config.appearance.wallpaper.clone(),
        mode: config.appearance.wallpaper_mode,
    };
    let desktop = Desktop::new(
        &globals,
        manager.clone(),
        &qh,
        connection.clone(),
        &wallpaper,
        config
            .appearance
            .font
            .as_deref()
            .map(|path| (path, config.appearance.font_index)),
    )?;
    let (session_bus, system_bus) = start_services(&events);
    if session_bus.is_none() {
        log!("notifications and the tray are unavailable without a session bus");
    }
    let layouts = saved_state
        .as_ref()
        .map(|state| state.layouts.clone())
        .filter(|layouts| layouts.len() == PROJECT_COUNT)
        .map(|layouts| std::array::from_fn(|index| layouts[index]))
        .unwrap_or([(config.general.layout, config.general.master_ratio); PROJECT_COUNT]);
    let next_window_order = saved_state
        .as_ref()
        .and_then(|state| state.windows.values().map(|window| window.order + 1).max())
        .unwrap_or(0);
    let mut wm = Wm {
        keyboard,
        qh: qh.clone(),
        desktop,
        config: Config::default(),
        bindings: BTreeMap::new(),
        rebind: true,
        border: (0x7a, 0xc3, 0xb8, 2),
        idle: idle::Idle::new(&globals, &qh),
        night_light: gamma::NightLight::new(&globals, &qh),
        clipboard: clipboard::Clipboard::new(&globals, &qh, events.clone()),
        input: input::Input::new(&globals, &qh),
        layer_shell: bind_optional(&globals, &qh, 1..=1),
        events,
        event_queue,
        settings_window: None,
        settings_requests: Vec::new(),
        display_rollback: None,
        settings_preview: false,
        android_status: None,
        android_busy: None,
        android_progress: None,
        android_error: None,
        android_messages: Vec::new(),
        android_opening: None,
        android_active: None,
        android_windowed: None,
        android_parked: None,
        session_bus,
        system_bus,
        launch_focus: None,
        windows: HashMap::new(),
        outputs: Vec::new(),
        seats: HashMap::new(),
        pending_windows: Vec::new(),
        window_requests: Vec::new(),
        next_window_order,
        pending_actions: Vec::new(),
        new_seats: Vec::new(),
        stack: Vec::new(),
        restack: false,
        active_project: saved_state
            .as_ref()
            .map_or(0, |state| state.active_project.min(PROJECT_COUNT - 1)),
        layouts,
        tile_profiles: std::array::from_fn(|project| {
            saved_state
                .as_ref()
                .and_then(|state| state.tile_profiles.get(project))
                .cloned()
                .unwrap_or_default()
        }),
        dividers: HashMap::new(),
        urgent: [false; PROJECT_COUNT],
        restore: None,
        animations: false,
        transition: None,
        transition_front: None,
        next_frame: None,
        timer_requested: false,
        clock: String::new(),
        clock_deadline: Instant::now(),
        battery: None,
        battery_deadline: Instant::now(),
        dbus_inhibited: false,
        locked: false,
        lock_started: None,
        sleep_release: None,
        applied_outputs: HashSet::new(),
        saved_state,
        written_state: String::new(),
        autosave_deadline: None,
        autosaved: String::new(),
        login_restore: None,
        internal_actions: HashMap::new(),
        game_mode: false,
        finished: false,
        manager: manager.clone(),
    };
    wm.game_mode = wm.saved_state.as_ref().is_some_and(|state| state.game_mode);
    wm.desktop.game_mode = wm.game_mode;
    wm.update_android_ui();
    wm.apply_config(config, config_error);
    if let Some(path) = config::path() {
        let events = wm.events.clone();
        watch::start(path, move || events.send(Event::ConfigChanged));
    }
    if wm.config.idle.lock_before_sleep {
        if let Some(system) = &wm.system_bus {
            system.send(bus::SystemCommand::TakeSleepLock);
        }
    }
    if !restarted {
        autostart::run(&wm.config);
        if wm.config.session.restore_on_login {
            wm.login_restore = login_restore();
        }
    } else {
        log!("restarted; windows keep their projects");
    }
    while !wm.finished {
        let result = if let Some(deadline) = wm.next_deadline() {
            dispatch_until(&mut queue, &mut wm, &manager, deadline)
        } else {
            queue
                .blocking_dispatch(&mut wm)
                .map(|_| ())
                .map_err(Into::into)
        };
        if let Err(error) = result {
            if wm.desktop.is_exiting() {
                state::remove();
                return Ok(());
            }
            return Err(error);
        }
    }
    state::remove();
    connection.flush()?;
    Ok(())
}
