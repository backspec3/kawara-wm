//! Locking and turning displays off after inactivity (ext-idle-notify-v1 and
//! wlr-output-power-management).

use crate::Wm;
use std::collections::HashMap;
use wayland_client::{
    backend::ObjectId,
    globals::GlobalList,
    protocol::{wl_output::WlOutput, wl_seat::WlSeat},
    Connection, Dispatch, Proxy, QueueHandle,
};
use wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1::{self, ExtIdleNotificationV1},
    ext_idle_notifier_v1::ExtIdleNotifierV1,
};
use wayland_protocols_wlr::output_power_management::v1::client::{
    zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1,
    zwlr_output_power_v1::{self, ZwlrOutputPowerV1},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdleKind {
    Lock,
    ScreenOff,
}

pub struct Idle {
    notifier: Option<ExtIdleNotifierV1>,
    power: Option<ZwlrOutputPowerManagerV1>,
    notifications: Vec<ExtIdleNotificationV1>,
    applied: Option<(Vec<ObjectId>, u32, u32)>,
    outputs: HashMap<ObjectId, ZwlrOutputPowerV1>,
    pub screens_off: bool,
}

impl Idle {
    pub fn new(globals: &GlobalList, qh: &QueueHandle<Wm>) -> Self {
        Self {
            notifier: globals.bind(qh, 1..=1, ()).ok(),
            power: globals.bind(qh, 1..=1, ()).ok(),
            notifications: Vec::new(),
            applied: None,
            outputs: HashMap::new(),
            screens_off: false,
        }
    }

    /// (Re)creates idle timers. Zero disables a timer; recreating resets the countdown.
    pub fn configure(
        &mut self,
        seats: &[(ObjectId, WlSeat)],
        lock_after: u32,
        screen_off_after: u32,
        qh: &QueueHandle<Wm>,
    ) {
        let key = (
            seats.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(),
            lock_after,
            screen_off_after,
        );
        if self.applied.as_ref() == Some(&key) {
            return;
        }
        self.applied = Some(key);
        for notification in self.notifications.drain(..) {
            notification.destroy();
        }
        let Some(notifier) = &self.notifier else {
            return;
        };
        for (_, seat) in seats {
            for (seconds, kind) in [
                (lock_after, IdleKind::Lock),
                (screen_off_after, IdleKind::ScreenOff),
            ] {
                if seconds > 0 {
                    self.notifications.push(notifier.get_idle_notification(
                        seconds.saturating_mul(1000),
                        seat,
                        qh,
                        kind,
                    ));
                }
            }
        }
    }

    /// Forces the next `configure` call to rebuild the timers.
    pub fn reset(&mut self) {
        self.applied = None;
    }

    pub fn set_screens(
        &mut self,
        on: bool,
        outputs: &[(ObjectId, WlOutput)],
        qh: &QueueHandle<Wm>,
    ) {
        self.screens_off = !on;
        let Some(power) = &self.power else {
            return;
        };
        let mode = if on {
            zwlr_output_power_v1::Mode::On
        } else {
            zwlr_output_power_v1::Mode::Off
        };
        for (id, output) in outputs {
            let control = self
                .outputs
                .entry(id.clone())
                .or_insert_with(|| power.get_output_power(output, qh, id.clone()));
            control.set_mode(mode);
        }
    }

    pub fn remove_output(&mut self, id: &ObjectId) {
        if let Some(control) = self.outputs.remove(id) {
            control.destroy();
        }
    }
}

impl Dispatch<ExtIdleNotificationV1, IdleKind> for Wm {
    fn event(
        wm: &mut Self,
        _: &ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        kind: &IdleKind,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_idle_notification_v1::Event::Idled => wm.idle_changed(*kind, true),
            ext_idle_notification_v1::Event::Resumed => wm.idle_changed(*kind, false),
            _ => {}
        }
    }
}

impl Dispatch<ZwlrOutputPowerV1, ObjectId> for Wm {
    fn event(
        wm: &mut Self,
        control: &ZwlrOutputPowerV1,
        event: zwlr_output_power_v1::Event,
        id: &ObjectId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, zwlr_output_power_v1::Event::Failed) {
            if wm
                .idle
                .outputs
                .get(id)
                .is_some_and(|known| known.id() == control.id())
            {
                wm.idle.outputs.remove(id);
            }
            control.destroy();
        }
    }
}

wayland_client::delegate_noop!(Wm: ignore ExtIdleNotifierV1);
wayland_client::delegate_noop!(Wm: ignore ZwlrOutputPowerManagerV1);
