//! Test helper: drags with a virtual pointer (wlr-virtual-pointer).
//!
//!   cargo run --example drag -- X1 Y1 X2 Y2 [WIDTH HEIGHT] [--super]
//!
//! Coordinates are in the layout of size WIDTH×HEIGHT (default 1280×720). The pointer moves
//! to (X1, Y1), presses the left button (holding Super with --super is not possible from a
//! pointer, so --super only documents intent), moves in steps to (X2, Y2) and releases.

use std::{thread, time::Duration};
use wayland_client::{
    globals::{registry_queue_init, GlobalListContents},
    protocol::wl_registry,
    Connection, Dispatch, QueueHandle,
};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
    zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
};

struct State;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

wayland_client::delegate_noop!(State: ignore ZwlrVirtualPointerManagerV1);
wayland_client::delegate_noop!(State: ignore ZwlrVirtualPointerV1);

const BTN_LEFT: u32 = 0x110;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<u32> = std::env::args()
        .skip(1)
        .filter(|arg| !arg.starts_with("--"))
        .map(|arg| arg.parse())
        .collect::<Result<_, _>>()?;
    let [x1, y1, x2, y2] = args[..4] else {
        return Err("usage: drag X1 Y1 X2 Y2 [WIDTH HEIGHT]".into());
    };
    let (width, height) = (*args.get(4).unwrap_or(&1280), *args.get(5).unwrap_or(&720));
    let connection = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<State>(&connection)?;
    let qh = queue.handle();
    let manager: ZwlrVirtualPointerManagerV1 = globals.bind(&qh, 1..=2, ())?;
    let pointer = manager.create_virtual_pointer(None, &qh, ());
    let mut time = 0u32;
    let step = |pointer: &ZwlrVirtualPointerV1, queue: &mut wayland_client::EventQueue<State>| {
        pointer.frame();
        queue.roundtrip(&mut State).unwrap();
        thread::sleep(Duration::from_millis(30));
    };
    let move_to = |x: u32, y: u32, time: &mut u32| {
        *time += 30;
        pointer.motion_absolute(*time, x, y, width, height);
    };
    move_to(x1, y1, &mut time);
    step(&pointer, &mut queue);
    time += 30;
    pointer.button(
        time,
        BTN_LEFT,
        wayland_client::protocol::wl_pointer::ButtonState::Pressed,
    );
    step(&pointer, &mut queue);
    for i in 1..=20 {
        let x = x1 as i64 + (x2 as i64 - x1 as i64) * i / 20;
        let y = y1 as i64 + (y2 as i64 - y1 as i64) * i / 20;
        move_to(x as u32, y as u32, &mut time);
        step(&pointer, &mut queue);
    }
    thread::sleep(Duration::from_millis(300));
    time += 30;
    pointer.button(
        time,
        BTN_LEFT,
        wayland_client::protocol::wl_pointer::ButtonState::Released,
    );
    step(&pointer, &mut queue);
    pointer.destroy();
    queue.roundtrip(&mut State)?;
    Ok(())
}
