mod apps;
mod desktop;
mod locale;
mod paint;
mod protocol;
mod quick;
mod session;
mod tiling;
mod transition;

use desktop::{Control, Desktop, PanelState, PANEL_HEIGHT};
use session::{Pending, Placement, Restore, Session};
use tiling::{tiles, work_area, Tile};
use transition::{step_project, Direction, Frame, Transition};

use protocol::{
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
    collections::{HashMap, HashSet, VecDeque},
    error::Error,
    io,
    time::{Duration, Instant},
};
use wayland_client::{
    backend::{ObjectId, WaylandError},
    globals::registry_queue_init,
    protocol::{wl_output, wl_registry},
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
};

type Point = (i32, i32);
type Clip = (i32, i32, i32, i32);
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const PROJECT_COUNT: usize = 9;
const VISIBLE_MARGIN: i32 = 32;

struct Window {
    handle: RiverWindowV1,
    node: RiverNodeV1,
    parent: Option<ObjectId>,
    app_id: Option<String>,
    title: String,
    order: u64,
    slot: Option<usize>,
    dimensions: Point,
    floating_dimensions: Point,
    limits: SizeLimits,
    maximized: bool,
    fullscreen: bool,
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

#[derive(PartialEq, Eq)]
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
    name: Option<String>,
    position: Point,
    dimensions: Point,
}

impl Output {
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
}

struct Drag {
    window: ObjectId,
    output: ObjectId,
    origin: Point,
    resize: Option<Resize>,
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

#[derive(Default)]
struct Seat {
    hovered: Option<ObjectId>,
    pointer: Option<Point>,
    focused: Option<ObjectId>,
    shell_focused: Option<ObjectId>,
    last_focus: [Option<ObjectId>; PROJECT_COUNT],
    pending_drag: Option<(ObjectId, Option<Edges>)>,
    drag: Option<Drag>,
    released_drag: bool,
    pointer_bindings: Vec<RiverPointerBindingV1>,
    key_bindings: Vec<RiverXkbBindingV1>,
}

enum PointerAction {
    Close,
    Move,
    Resize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SessionAction {
    Save,
    Restore,
    Close,
}

#[derive(Clone)]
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
    ProjectSession(SessionAction),
    Desktop(Control, Option<ObjectId>),
}

struct Wm {
    keyboard: RiverXkbBindingsV1,
    desktop: Desktop,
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
    restore: Option<Restore>,
    animations: bool,
    transition: Option<Transition>,
    transition_front: Option<usize>,
    next_frame: Option<Instant>,
    timer_requested: bool,
    finished: bool,
}

impl Wm {
    fn new(keyboard: RiverXkbBindingsV1, desktop: Desktop, animations: bool) -> Self {
        Self {
            keyboard,
            desktop,
            launch_focus: None,
            windows: HashMap::new(),
            outputs: Vec::new(),
            seats: HashMap::new(),
            pending_windows: Vec::new(),
            window_requests: Vec::new(),
            next_window_order: 0,
            pending_actions: Vec::new(),
            new_seats: Vec::new(),
            stack: Vec::new(),
            restack: false,
            active_project: 0,
            restore: None,
            animations,
            transition: None,
            transition_front: None,
            next_frame: None,
            timer_requested: false,
            finished: false,
        }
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
    }

    fn place_new_windows(&mut self) {
        if self.pending_windows.is_empty() {
            return;
        }
        let preferred_output = self
            .outputs
            .iter()
            .find(|(_, output)| {
                self.seats
                    .values()
                    .filter_map(|(_, seat)| seat.pointer)
                    .any(|point| output.contains(point))
            })
            .or(self.outputs.first())
            .map(|(id, _)| id.clone());

        for id in std::mem::take(&mut self.pending_windows) {
            if !self.windows.contains_key(&id) {
                continue;
            }
            let root = self.family_root(id.clone());
            let output = self.windows[&root]
                .output
                .clone()
                .or_else(|| preferred_output.clone());
            let window = self.windows.get_mut(&id).unwrap();
            window.output = output;
            window.handle.use_csd();
            window
                .handle
                .set_capabilities(Capabilities::Maximize | Capabilities::Fullscreen);
            if root != id || window.output.is_none() {
                window.handle.propose_dimensions(0, 0);
            }
            if root == id && self.is_visible(&id) {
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
    }

    fn sync_window_assignments(&mut self) {
        let fallback = self.outputs.first().map(|(id, _)| id.clone());
        let assignments: Vec<_> = self
            .windows
            .keys()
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
        if state.shell_focused.is_none() {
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
        if project != self.active_project {
            self.desktop.clear_notice();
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

    fn save_session(&self, seat: &ObjectId, project: usize) -> io::Result<usize> {
        let windows = self.project_windows(project);
        if windows.is_empty() {
            return Err(io::Error::other("No windows to save in this project"));
        }
        let apps = apps::session_catalog();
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
                    .and_then(|id| apps::for_window(&apps, id))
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
        session::save(
            &session::state_path(project)?,
            &Session::new(placements, focused),
        )?;
        Ok(windows.len())
    }

    fn project_session(&mut self, seat: &ObjectId, project: usize, action: SessionAction) {
        self.desktop.close_menu();
        if self
            .restore
            .as_ref()
            .is_some_and(|restore| restore.project == project || action == SessionAction::Restore)
        {
            self.desktop
                .notice("Session restore is already running".into());
            return;
        }
        let result = match action {
            SessionAction::Restore => self.restore_session(seat, project),
            SessionAction::Save | SessionAction::Close => {
                self.save_session(seat, project).map(|count| {
                    if action == SessionAction::Close {
                        self.switch_project(project);
                        for id in self.project_windows(project) {
                            self.windows[&id].handle.close();
                        }
                        self.desktop.notice(format!(
                            "Project {} saved · asked {count} app windows to close",
                            project + 1
                        ));
                    } else {
                        self.desktop
                            .notice(format!("Project {} saved · {count} windows", project + 1));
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
                    format!("No saved session for project {}", project + 1),
                )
            } else {
                error
            }
        })?;
        self.switch_project(project);
        self.launch_focus = None;
        let mut available = self.project_windows(project);
        for id in &available {
            self.windows.get_mut(id).unwrap().slot = None;
        }
        let mut remaining = VecDeque::new();
        for (slot, placement) in saved.windows.iter().enumerate() {
            if let Some(index) = available
                .iter()
                .position(|id| placement.matches(self.windows[id].app_id.as_deref()))
            {
                let id = available.remove(index);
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
            apps: if remaining.is_empty() {
                Vec::new()
            } else {
                apps::session_catalog()
            },
            remaining,
            pending: None,
            skipped: 0,
        });
        self.desktop
            .notice(format!("Restoring project {}…", project + 1));
        Ok(())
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
            .or_else(|| self.outputs.first())
            .map(|(id, _)| id.clone());
        for member in self.family(id) {
            let window = self.windows.get_mut(&member).unwrap();
            window.project = project;
            window.output = output.clone();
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
        if let Some(pending) = restore.pending.as_ref() {
            let placement = &restore.session.windows[pending.slot];
            let candidate = self
                .windows
                .iter()
                .filter(|(id, window)| {
                    window.order >= pending.first_order
                        && window.slot.is_none()
                        && self.family_root((*id).clone()) == **id
                        && placement.matches(window.app_id.as_deref())
                })
                .min_by_key(|(_, window)| window.order)
                .map(|(id, _)| id.clone());
            if let Some(id) = candidate {
                self.apply_placement(
                    &id,
                    &restore.seat,
                    restore.project,
                    pending.slot,
                    placement,
                    restore.session.focused == Some(pending.slot),
                );
            } else if Instant::now() < pending.deadline {
                self.restore = Some(restore);
                return;
            } else {
                restore.skipped += 1;
                eprintln!(
                    "project {}: no window appeared for {:?}",
                    restore.project + 1,
                    placement.app_id
                );
            }
            restore.pending = None;
        }
        while let Some(slot) = restore.remaining.pop_front() {
            let placement = &restore.session.windows[slot];
            let first_order = self.next_window_order;
            match apps::launch_session_app(&restore.apps, placement) {
                Ok(()) => {
                    restore.pending = Some(Pending {
                        slot,
                        first_order,
                        deadline: Instant::now() + Duration::from_secs(12),
                    });
                    self.restore = Some(restore);
                    return;
                }
                Err(error) => {
                    restore.skipped += 1;
                    eprintln!(
                        "project {}: {:?}: {error}",
                        restore.project + 1,
                        placement.app_id
                    );
                }
            }
        }
        let count = restore.session.windows.len() - restore.skipped;
        let message = if restore.skipped == 0 {
            format!("Project {} restored · {count} windows", restore.project + 1)
        } else {
            format!(
                "Project {} restored · {count} windows, {} unavailable",
                restore.project + 1,
                restore.skipped
            )
        };
        self.desktop.notice(message);
    }

    fn next_deadline(&self) -> Option<Instant> {
        if self.timer_requested {
            return None;
        }
        self.next_frame
            .into_iter()
            .chain(
                self.restore
                    .as_ref()
                    .and_then(|restore| restore.pending.as_ref())
                    .map(|pending| pending.deadline),
            )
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
            .or_else(|| self.outputs.first().map(|(id, _)| id.clone()))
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

    fn handle_window_requests(&mut self) {
        for (id, request) in std::mem::take(&mut self.window_requests) {
            if let WindowRequest::Fullscreen(Some(output)) = &request {
                if self.windows.contains_key(&id)
                    && self.outputs.iter().any(|(known, _)| known == output)
                {
                    for member in self.family(&id) {
                        self.windows.get_mut(&member).unwrap().output = Some(output.clone());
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
                if self.family_root(id.clone()) == *id {
                    groups
                        .entry((output, window.project))
                        .or_default()
                        .push((window.layout_order(), id.clone()));
                }
            }
        }
        let mut layout = HashMap::new();
        for ((output, _), mut group) in groups {
            let (_, output) = self.outputs.iter().find(|(id, _)| id == output).unwrap();
            group.sort_unstable_by_key(|(order, _)| *order);
            layout.extend(
                group
                    .iter()
                    .map(|(_, id)| id.clone())
                    .zip(tiles(output.dimensions, group.len())),
            );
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
                    Arrangement::Maximized(work_area(output.dimensions).inset((1, 1)))
                }
                _ => layout
                    .get(id)
                    .copied()
                    .map_or(Arrangement::Floating, Arrangement::Tiled),
            };
            if window.arrangement == arrangement {
                continue;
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

    fn apply_actions(&mut self, qh: &QueueHandle<Self>) {
        for (seat, action) in std::mem::take(&mut self.pending_actions) {
            let Some((_, state)) = self.seats.get(&seat) else {
                continue;
            };
            match action {
                Action::Focus(id) if self.is_visible(&id) => {
                    self.desktop.close_menu();
                    self.desktop.clear_notice();
                    self.raise(&id);
                    self.focus(&seat, Some(id));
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
                Action::CycleWindow | Action::Desktop(Control::Cycle, _) => {
                    let next = self.next_window(state);
                    self.desktop.close_menu();
                    if let Some(id) = next {
                        self.raise(&id);
                        self.focus(&seat, Some(id));
                    }
                }
                Action::ToggleMaximize | Action::ToggleFullscreen
                    if !self.desktop.is_menu_open() =>
                {
                    if let Some(id) = state.focused.as_ref().filter(|id| self.is_visible(id)) {
                        let window = &self.windows[id];
                        let request = match action {
                            Action::ToggleFullscreen if window.fullscreen => {
                                WindowRequest::Unfullscreen
                            }
                            Action::ToggleFullscreen => WindowRequest::Fullscreen(None),
                            _ => WindowRequest::Maximize(!window.maximized),
                        };
                        self.window_requests.push((id.clone(), request));
                    }
                }
                Action::CloseFocused if !self.desktop.is_menu_open() => {
                    if let Some(id) = state.focused.as_ref().filter(|id| self.is_visible(id)) {
                        self.windows[id].handle.close();
                    }
                }
                Action::ProjectSession(action) => {
                    self.project_session(&seat, self.active_project, action);
                }
                Action::Desktop(Control::SessionCommand(project, action), _) => {
                    self.project_session(&seat, project, action);
                }
                Action::Desktop(control, output) => {
                    let output = output
                        .filter(|id| self.outputs.iter().any(|(known, _)| known == id))
                        .or_else(|| self.preferred_output(state));
                    if self.desktop.control(control, seat.clone(), output, qh) {
                        self.launch_focus = Some((seat, Instant::now()));
                    }
                }
                Action::SendToProject(project) if project != self.active_project => {
                    if let Some(id) = state.focused.as_ref().filter(|id| self.is_visible(id)) {
                        for member in self.family(id) {
                            let window = self.windows.get_mut(&member).unwrap();
                            window.project = project;
                            window.slot = None;
                        }
                        self.restore_focus();
                    }
                }
                Action::NextOutput if self.outputs.len() > 1 => {
                    let Some(id) = state.focused.as_ref().filter(|id| self.is_visible(id)) else {
                        continue;
                    };
                    let output = &self.windows[id].output;
                    let Some(index) = self
                        .outputs
                        .iter()
                        .position(|(id, _)| Some(id) == output.as_ref())
                    else {
                        continue;
                    };
                    let next = self.outputs[(index + 1) % self.outputs.len()].0.clone();
                    for member in self.family(id) {
                        self.windows.get_mut(&member).unwrap().output = Some(next.clone());
                    }
                }
                _ => {}
            }
        }
    }

    fn update_drags(&mut self) {
        let mut occupied: HashSet<_> = self
            .seats
            .values()
            .filter_map(|(_, state)| state.drag.as_ref().map(|drag| drag.window.clone()))
            .collect();
        for (seat, state) in self.seats.values_mut() {
            let released = std::mem::take(&mut state.released_drag);
            if let Some(drag) = &mut state.drag {
                let still_on_output = self.windows.get(&drag.window).is_some_and(|window| {
                    window.project == self.active_project
                        && window.output.as_ref() == Some(&drag.output)
                        && window.parent.is_some()
                        && !window.maximized
                        && !window.fullscreen
                });
                if let Some(resize) = &mut drag.resize {
                    if let Some(window) = self.windows.get_mut(&drag.window) {
                        if still_on_output {
                            resize.update(window, drag.origin);
                        }
                        if released || !still_on_output {
                            window.handle.inform_resize_end();
                        }
                    }
                }
                if released || !still_on_output {
                    seat.op_end();
                    occupied.remove(&drag.window);
                    state.drag = None;
                }
            }

            let Some((id, edges)) = state.pending_drag.take() else {
                continue;
            };
            if state.drag.is_some() || occupied.contains(&id) {
                continue;
            }
            let Some(window) = self.windows.get_mut(&id).filter(|window| {
                window.project == self.active_project
                    && window.parent.is_some()
                    && !window.maximized
                    && !window.fullscreen
            }) else {
                continue;
            };
            let Some((output, geometry)) = self
                .outputs
                .iter()
                .find(|(id, _)| Some(id) == window.output.as_ref())
            else {
                continue;
            };
            let resize = if let Some(edges) = edges {
                if window.dimensions.0 <= 0 || window.dimensions.1 <= 0 {
                    continue;
                }
                window.handle.inform_resize_start();
                Some(Resize {
                    edges,
                    origin_size: window.dimensions,
                    last_size: window.dimensions,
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
            });
        }
    }

    fn install_bindings(&mut self, qh: &QueueHandle<Self>) {
        for id in std::mem::take(&mut self.new_seats) {
            let Some((seat, state)) = self.seats.get_mut(&id) else {
                continue;
            };
            for (button, modifiers, action) in [
                (BTN_RIGHT, Modifiers::Mod4, PointerAction::Close),
                (BTN_LEFT, Modifiers::Mod4, PointerAction::Move),
                (
                    BTN_LEFT,
                    Modifiers::Mod4 | Modifiers::Shift,
                    PointerAction::Resize,
                ),
            ] {
                let binding = seat.get_pointer_binding(button, modifiers, qh, (id.clone(), action));
                binding.enable();
                state.pointer_bindings.push(binding);
            }

            let modifiers = Modifiers::Mod4 | Modifiers::Mod1;
            let projects = (0..PROJECT_COUNT).flat_map(|project| {
                let key = u32::from(b'1') + project as u32;
                [
                    (key, modifiers, Action::SwitchProject(project)),
                    (
                        key,
                        modifiers | Modifiers::Shift,
                        Action::SendToProject(project),
                    ),
                ]
            });
            for (key, modifiers, action) in projects.chain([
                (
                    xkbcommon_dl::keysyms::Down,
                    modifiers,
                    Action::StepProject(1),
                ),
                (
                    xkbcommon_dl::keysyms::Up,
                    modifiers,
                    Action::StepProject(-1),
                ),
                (u32::from(b'm'), modifiers, Action::NextOutput),
                (
                    u32::from(b's'),
                    modifiers,
                    Action::ProjectSession(SessionAction::Save),
                ),
                (
                    u32::from(b'o'),
                    modifiers,
                    Action::ProjectSession(SessionAction::Restore),
                ),
                (
                    u32::from(b'x'),
                    modifiers,
                    Action::ProjectSession(SessionAction::Close),
                ),
                (
                    0xff0d,
                    Modifiers::Mod4,
                    Action::Desktop(Control::Terminal, None),
                ),
                (0x20, Modifiers::Mod4, Action::Desktop(Control::Apps, None)),
                (u32::from(b'q'), Modifiers::Mod4, Action::CloseFocused),
                (0xff09, modifiers, Action::CycleWindow),
                (u32::from(b'f'), Modifiers::Mod4, Action::ToggleMaximize),
                (0xffc8, Modifiers::Mod4, Action::ToggleFullscreen),
            ]) {
                let binding =
                    self.keyboard
                        .get_xkb_binding(seat, key, modifiers, qh, (id.clone(), action));
                binding.enable();
                state.key_bindings.push(binding);
            }
        }
    }

    fn manage(&mut self, qh: &QueueHandle<Self>) {
        self.timer_requested = false;
        self.install_bindings(qh);
        self.place_new_windows();
        self.sync_window_assignments();
        self.apply_actions(qh);
        self.handle_window_requests();
        self.advance_restore();
        self.update_drags();
        self.arrange_windows();
        self.restore_focus();
        self.sync_desktop_focus();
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
                let area = work_area(output.dimensions);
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

    fn render(&mut self, qh: &QueueHandle<Self>) {
        let frame = self.transition_frame();
        let previous = frame.as_ref().map(|frame| frame.from);
        let front = frame.as_ref().map(|frame| frame.front);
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
        for (id, window) in &mut self.windows {
            let output = window.output.as_ref().and_then(|id| {
                self.outputs
                    .iter()
                    .find(|(output, _)| output == id)
                    .map(|(_, state)| state)
            });
            let visible = window.project == self.active_project || previous == Some(window.project);
            let border = window.project == self.active_project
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
                    if border { 2 } else { 0 },
                    channel(0x7a),
                    channel(0xc3),
                    channel(0xb8),
                    u32::MAX,
                );
                window.focused_border = border;
            }
            if let Some(output) = output.filter(|_| visible) {
                let dragging = self
                    .seats
                    .values()
                    .any(|(_, seat)| seat.drag.as_ref().is_some_and(|drag| &drag.window == id));
                let (mut offset, size) = match window.arrangement {
                    Arrangement::Fullscreen(_) => {
                        window.show(true);
                        continue;
                    }
                    Arrangement::Tiled(tile) | Arrangement::Maximized(tile) => {
                        (tile.offset, tile.size)
                    }
                    Arrangement::Floating if !window.positioned => {
                        window.offset = dialog_offsets[id];
                        (window.offset, (0, 0))
                    }
                    Arrangement::Floating if dragging => (window.offset, (0, 0)),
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
            let ordered = self
                .stack
                .iter()
                .filter(|id| !in_front(id))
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
        let mut occupied = [false; PROJECT_COUNT];
        for window in self.windows.values() {
            occupied[window.project] = true;
        }
        let title = self
            .stack
            .iter()
            .rev()
            .find(|id| {
                self.is_visible(id)
                    && self
                        .seats
                        .values()
                        .any(|(_, seat)| seat.focused.as_ref() == Some(id))
            })
            .map(|id| self.windows[id].title.clone())
            .unwrap_or_default();
        let panel = PanelState {
            active: self.active_project,
            occupied,
            title,
        };
        let fullscreen_outputs = self
            .windows
            .values()
            .filter_map(|window| match &window.arrangement {
                Arrangement::Fullscreen(output) => Some(output),
                _ => None,
            })
            .collect();
        if let Err(error) = self
            .desktop
            .render(&self.outputs, &panel, &fullscreen_outputs, qh)
        {
            eprintln!("desktop rendering failed: {error}");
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
                        order: wm.next_window_order,
                        slot: None,
                        dimensions: (0, 0),
                        floating_dimensions: (0, 0),
                        limits: SizeLimits::default(),
                        fullscreen: false,
                        maximized: false,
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
                eprintln!("output added: {}", id.id());
                wm.outputs.push((
                    id.id(),
                    Output {
                        handle: id,
                        wl_output: None,
                        name: None,
                        position: (0, 0),
                        dimensions: (0, 0),
                    },
                ));
            }
            Event::Seat { id } => {
                wm.new_seats.push(id.id());
                wm.seats.insert(id.id(), (id, Seat::default()));
            }
            Event::ManageStart => {
                wm.manage(qh);
                manager.manage_finish();
            }
            Event::RenderStart => {
                wm.render(qh);
                manager.render_finish();
            }
            Event::Unavailable => {
                eprintln!("River is already controlled by another WM");
                manager.destroy();
                wm.finished = true;
            }
            Event::Finished => {
                manager.destroy();
                wm.finished = true;
            }
            _ => {}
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
                if let Some((_, state)) = wm
                    .seats
                    .get_mut(&seat.id())
                    .filter(|(_, state)| state.drag.is_none())
                {
                    state.pending_drag = Some((window.id(), None));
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
                    state.pending_drag = Some((window.id(), Some(edges)));
                }
            }
            river_window_v1::Event::MaximizeRequested => wm
                .window_requests
                .push((window.id(), WindowRequest::Maximize(true))),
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
                let (_, state) = wm.seats.remove(&seat.id()).unwrap();
                for binding in state.pointer_bindings {
                    binding.destroy();
                }
                for binding in state.key_bindings {
                    binding.destroy();
                }
                seat.destroy();
            }
            Event::WlSeat { name } => wm.desktop.bind_seat(seat.id(), name, qh),
            Event::WindowInteraction { window } => {
                wm.pending_actions
                    .push((seat.id(), Action::Focus(window.id())));
            }
            Event::PointerEnter { window } => state.hovered = Some(window.id()),
            Event::PointerLeave => state.hovered = None,
            Event::PointerPosition { x, y } => state.pointer = Some((x, y)),
            Event::OpDelta { dx, dy } => {
                if let Some(drag) = state.drag.as_mut().filter(|_| !state.released_drag) {
                    if let Some(resize) = &mut drag.resize {
                        resize.delta = (dx, dy);
                    } else if let Some(window) = wm.windows.get_mut(&drag.window) {
                        window.offset = (
                            drag.origin.0.saturating_add(dx),
                            drag.origin.1.saturating_add(dy),
                        );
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
                eprintln!("output {}: {width} × {height}", output.id());
            }
            river_output_v1::Event::Removed => {
                if let Some(wl_output) = state.wl_output.take() {
                    wl_output.release();
                }
                wm.desktop.remove_output(&output.id());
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
                state.pending_drag = Some((window.clone(), edges));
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

fn main() -> Result<(), Box<dyn Error>> {
    let connection = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<Wm>(&connection)?;
    let qh = queue.handle();
    let manager: RiverWindowManagerV1 = globals.bind(&qh, 1..=4, ())?;
    let keyboard = globals.bind(&qh, 1..=1, ())?;
    let animations = manager.version() >= 2
        && std::env::var_os("KAWARAWM_ANIMATIONS").is_none_or(|value| value != "0");
    let desktop = Desktop::new(&globals, manager.clone(), &qh, connection.clone())?;
    let mut wm = Wm::new(keyboard, desktop, animations);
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
                return Ok(());
            }
            return Err(error);
        }
    }
    connection.flush()?;
    Ok(())
}
