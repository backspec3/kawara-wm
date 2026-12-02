//! Night light: warmer colors through wlr-gamma-control.

use crate::Wm;
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::Write,
    os::fd::AsFd,
};
use wayland_client::{
    backend::ObjectId, globals::GlobalList, protocol::wl_output::WlOutput, Connection, Dispatch,
    QueueHandle,
};
use wayland_protocols_wlr::gamma_control::v1::client::{
    zwlr_gamma_control_manager_v1::ZwlrGammaControlManagerV1,
    zwlr_gamma_control_v1::{self, ZwlrGammaControlV1},
};

struct Control {
    handle: ZwlrGammaControlV1,
    size: Option<u32>,
    applied: Option<u32>,
}

pub struct NightLight {
    manager: Option<ZwlrGammaControlManagerV1>,
    controls: HashMap<ObjectId, Control>,
    /// Outputs that refused gamma control; they are not asked again.
    failed: HashSet<ObjectId>,
    /// A manual override from the toggle, kept until the schedule next changes state.
    pub manual: Option<bool>,
    pub scheduled: bool,
}

/// Relative RGB gains for a color temperature in kelvin (Tanner Helland's approximation).
pub fn whitepoint(kelvin: u32) -> [f64; 3] {
    let t = f64::from(kelvin.clamp(1000, 10000)) / 100.0;
    let red = if t <= 66.0 {
        255.0
    } else {
        329.698_727_446 * (t - 60.0).powf(-0.133_204_759_2)
    };
    let green = if t <= 66.0 {
        99.470_802_586_1 * t.ln() - 161.119_568_166_1
    } else {
        288.122_169_528_3 * (t - 60.0).powf(-0.075_514_849_2)
    };
    let blue = if t >= 66.0 {
        255.0
    } else if t <= 19.0 {
        0.0
    } else {
        138.517_731_223_1 * (t - 10.0).ln() - 305.044_792_730_7
    };
    [red, green, blue].map(|channel| (channel / 255.0).clamp(0.0, 1.0))
}

/// The gamma table: `size` red values, then green, then blue, as native-endian u16.
pub fn ramp(size: u32, kelvin: u32) -> Vec<u8> {
    let gains = whitepoint(kelvin);
    let mut table = Vec::with_capacity(size as usize * 6);
    for gain in gains {
        for i in 0..size {
            let level = f64::from(i) / f64::from(size.saturating_sub(1).max(1));
            let value = (level * gain * 65535.0).round().clamp(0.0, 65535.0) as u16;
            table.extend_from_slice(&value.to_ne_bytes());
        }
    }
    table
}

impl NightLight {
    pub fn new(globals: &GlobalList, qh: &QueueHandle<Wm>) -> Self {
        Self {
            manager: globals.bind(qh, 1..=1, ()).ok(),
            controls: HashMap::new(),
            failed: HashSet::new(),
            manual: None,
            scheduled: false,
        }
    }

    pub fn available(&self) -> bool {
        self.manager.is_some()
    }

    pub fn active(&self) -> bool {
        self.manual.unwrap_or(self.scheduled)
    }

    /// Applies `kelvin` to every output, or restores normal colors with `None`.
    pub fn sync(
        &mut self,
        outputs: &[(ObjectId, WlOutput)],
        kelvin: Option<u32>,
        qh: &QueueHandle<Wm>,
    ) {
        let Some(manager) = &self.manager else {
            return;
        };
        let Some(kelvin) = kelvin else {
            // Destroying the control restores the original gamma table.
            for (_, control) in self.controls.drain() {
                control.handle.destroy();
            }
            return;
        };
        self.controls
            .retain(|id, _| outputs.iter().any(|(known, _)| known == id));
        for (id, output) in outputs.iter().filter(|(id, _)| !self.failed.contains(id)) {
            let control = self.controls.entry(id.clone()).or_insert_with(|| Control {
                handle: manager.get_gamma_control(output, qh, id.clone()),
                size: None,
                applied: None,
            });
            let Some(size) = control.size else {
                continue;
            };
            if control.applied == Some(kelvin) {
                continue;
            }
            let table = ramp(size, kelvin);
            let written =
                rustix::fs::memfd_create("kawarawm-gamma", rustix::fs::MemfdFlags::CLOEXEC)
                    .map_err(std::io::Error::from)
                    .map(File::from)
                    .and_then(|mut file| {
                        file.write_all(&table)?;
                        Ok(file)
                    });
            match written {
                Ok(file) => {
                    control.handle.set_gamma(file.as_fd());
                    control.applied = Some(kelvin);
                }
                Err(error) => crate::log!("night light: {error}"),
            }
        }
    }
}

impl Dispatch<ZwlrGammaControlV1, ObjectId> for Wm {
    fn event(
        wm: &mut Self,
        handle: &ZwlrGammaControlV1,
        event: zwlr_gamma_control_v1::Event,
        id: &ObjectId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_gamma_control_v1::Event::GammaSize { size } => {
                if let Some(control) = wm.night_light.controls.get_mut(id) {
                    control.size = Some(size);
                    control.applied = None;
                }
                wm.request_manage();
            }
            zwlr_gamma_control_v1::Event::Failed => {
                crate::log!("night light is not available for output {id}");
                wm.night_light.controls.remove(id);
                wm.night_light.failed.insert(id.clone());
                handle.destroy();
                if wm.night_light.active() {
                    wm.desktop.notice(
                        crate::locale::text(
                            "This display does not support night light",
                            "このディスプレイは夜間モードに対応していません",
                        )
                        .into(),
                    );
                    wm.request_manage();
                }
            }
            _ => {}
        }
    }
}

wayland_client::delegate_noop!(Wm: ignore ZwlrGammaControlManagerV1);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neutral_white_keeps_identity_and_warm_reduces_blue() {
        let neutral = whitepoint(6500);
        assert!(neutral.iter().all(|gain| *gain > 0.97));
        let warm = whitepoint(3000);
        assert_eq!(warm[0], 1.0);
        assert!(warm[2] < 0.7);
        let table = ramp(4, 6600);
        assert_eq!(table.len(), 4 * 3 * 2);
        assert_eq!(u16::from_ne_bytes([table[6], table[7]]), 65535);
    }
}
