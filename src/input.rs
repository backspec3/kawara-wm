//! Keyboard and pointer configuration through River's input management protocols.

use crate::{
    config::{AccelProfile, ClickMethod, Keyboard, Pointer},
    log,
    protocol::{
        input_management::{
            river_input_device_v1::{self, RiverInputDeviceV1},
            river_input_manager_v1::{self, RiverInputManagerV1},
        },
        libinput_config::{
            river_libinput_config_v1::{self, RiverLibinputConfigV1},
            river_libinput_device_v1::{self, RiverLibinputDeviceV1},
            river_libinput_result_v1::{self, RiverLibinputResultV1},
        },
        xkb_config::{
            river_xkb_config_v1::{self, RiverXkbConfigV1},
            river_xkb_keyboard_v1::{self, RiverXkbKeyboardV1},
            river_xkb_keymap_v1::{self, RiverXkbKeymapV1},
        },
    },
    Wm,
};
use std::{collections::HashMap, ffi::CString, fs::File, io::Write, os::fd::AsFd, ptr};
use wayland_client::{
    backend::ObjectId, globals::GlobalList, Connection, Dispatch, Proxy, QueueHandle, WEnum,
};

struct Device {
    handle: RiverInputDeviceV1,
    keyboard: bool,
    configured: bool,
}

struct Libinput {
    handle: RiverLibinputDeviceV1,
    device: Option<ObjectId>,
    touchpad: bool,
    pending: bool,
}

struct XkbKeyboard {
    handle: RiverXkbKeyboardV1,
    layout: u32,
    keymap_set: bool,
}

pub struct Input {
    // The input manager and libinput globals only need to stay bound; their events arrive
    // through the dispatch implementations below.
    _manager: Option<RiverInputManagerV1>,
    xkb: Option<RiverXkbConfigV1>,
    _libinput: Option<RiverLibinputConfigV1>,
    devices: HashMap<ObjectId, Device>,
    libinput_devices: HashMap<ObjectId, Libinput>,
    keyboards: HashMap<ObjectId, XkbKeyboard>,
    keymap: Option<(RiverXkbKeymapV1, bool)>,
    keyboard: Keyboard,
    numlock: bool,
    touchpad: Pointer,
    mouse: Pointer,
    pub layout_name: Option<String>,
}

/// Compiles an xkb keymap from rules, model, layout, variant and options.
pub fn compile_keymap(keyboard: &Keyboard) -> Option<String> {
    let library = xkbcommon_dl::xkbcommon_option()?;
    let text = |value: &Option<String>| {
        value
            .as_deref()
            .filter(|value| !value.is_empty())
            .and_then(|value| CString::new(value).ok())
    };
    let (model, layout, variant, options) = (
        text(&keyboard.model),
        text(&keyboard.layout),
        text(&keyboard.variant),
        text(&keyboard.options),
    );
    let pointer =
        |value: &Option<CString>| value.as_ref().map_or(ptr::null(), |value| value.as_ptr());
    let names = xkbcommon_dl::xkb_rule_names {
        rules: ptr::null(),
        model: pointer(&model),
        layout: pointer(&layout),
        variant: pointer(&variant),
        options: pointer(&options),
    };
    // The context, keymap and returned string are released before returning; the CStrings
    // outlive the compile call.
    unsafe {
        let context =
            (library.xkb_context_new)(xkbcommon_dl::xkb_context_flags::XKB_CONTEXT_NO_FLAGS);
        if context.is_null() {
            return None;
        }
        let keymap = (library.xkb_keymap_new_from_names)(
            context,
            &names,
            xkbcommon_dl::xkb_keymap_compile_flags::XKB_KEYMAP_COMPILE_NO_FLAGS,
        );
        (library.xkb_context_unref)(context);
        if keymap.is_null() {
            return None;
        }
        let string = (library.xkb_keymap_get_as_string)(
            keymap,
            xkbcommon_dl::xkb_keymap_format::XKB_KEYMAP_FORMAT_TEXT_V1,
        );
        (library.xkb_keymap_unref)(keymap);
        if string.is_null() {
            return None;
        }
        let text = std::ffi::CStr::from_ptr(string)
            .to_string_lossy()
            .into_owned();
        libc::free(string as *mut libc::c_void);
        Some(text)
    }
}

impl Input {
    pub fn keyboard_settings_available(&self) -> bool {
        self.xkb.is_some()
    }

    pub fn new(globals: &GlobalList, qh: &QueueHandle<Wm>) -> Self {
        Self {
            _manager: globals.bind(qh, 1..=2, ()).ok(),
            xkb: globals.bind(qh, 1..=3, ()).ok(),
            _libinput: globals.bind(qh, 1..=2, ()).ok(),
            devices: HashMap::new(),
            libinput_devices: HashMap::new(),
            keyboards: HashMap::new(),
            keymap: None,
            keyboard: Keyboard::default(),
            numlock: false,
            touchpad: Pointer::default(),
            mouse: Pointer::default(),
            layout_name: None,
        }
    }

    pub fn configure(
        &mut self,
        keyboard: &Keyboard,
        touchpad: &Pointer,
        mouse: &Pointer,
        qh: &QueueHandle<Wm>,
    ) -> Result<(), String> {
        let keymap_changed = (
            &keyboard.layout,
            &keyboard.variant,
            &keyboard.model,
            &keyboard.options,
        ) != (
            &self.keyboard.layout,
            &self.keyboard.variant,
            &self.keyboard.model,
            &self.keyboard.options,
        );
        self.keyboard = keyboard.clone();
        let numlock = keyboard.numlock_on();
        if numlock != self.numlock {
            self.numlock = numlock;
            for known in self.keyboards.values_mut() {
                known.keymap_set = false;
            }
        }
        self.touchpad = touchpad.clone();
        self.mouse = mouse.clone();
        for device in self.devices.values_mut() {
            device.configured = false;
        }
        for device in self.libinput_devices.values_mut() {
            device.pending = true;
        }
        if keymap_changed {
            if let Some((keymap, _)) = self.keymap.take() {
                keymap.destroy();
            }
            for keyboard in self.keyboards.values_mut() {
                keyboard.keymap_set = false;
            }
            if keyboard.layout.is_some() || keyboard.options.is_some() || keyboard.model.is_some() {
                let Some(xkb) = &self.xkb else {
                    return Err("this River does not support keyboard configuration".into());
                };
                let text = compile_keymap(keyboard)
                    .ok_or_else(|| "could not compile the keyboard layout".to_owned())?;
                let file =
                    rustix::fs::memfd_create("kawarawm-keymap", rustix::fs::MemfdFlags::CLOEXEC)
                        .map_err(std::io::Error::from)
                        .map(File::from)
                        .and_then(|mut file| {
                            file.write_all(text.as_bytes())?;
                            file.write_all(&[0])?;
                            Ok(file)
                        })
                        .map_err(|error| error.to_string())?;
                let keymap = xkb.create_keymap(
                    file.as_fd(),
                    river_xkb_config_v1::KeymapFormat::TextV1,
                    qh,
                    (),
                );
                self.keymap = Some((keymap, false));
            }
        }
        self.apply(qh);
        Ok(())
    }

    /// Applies pending settings; called from the manage sequence.
    pub fn apply(&mut self, qh: &QueueHandle<Wm>) {
        for device in self
            .devices
            .values_mut()
            .filter(|device| !device.configured)
        {
            device.configured = true;
            if device.keyboard {
                device
                    .handle
                    .set_repeat_info(self.keyboard.repeat_rate, self.keyboard.repeat_delay);
            }
        }
        if let Some((keymap, true)) = &self.keymap {
            for keyboard in self
                .keyboards
                .values_mut()
                .filter(|keyboard| !keyboard.keymap_set)
            {
                keyboard.handle.set_keymap(keymap);
                keyboard.keymap_set = true;
                if self.numlock {
                    keyboard.handle.numlock_enable();
                }
            }
        }
        for device in self
            .libinput_devices
            .values_mut()
            .filter(|device| device.pending)
        {
            device.pending = false;
            let settings = if device.touchpad {
                &self.touchpad
            } else {
                &self.mouse
            };
            apply_pointer(&device.handle, settings, qh);
            if let Some(factor) = settings.scroll_factor {
                if let Some(input) = device.device.as_ref().and_then(|id| self.devices.get(id)) {
                    input.handle.set_scroll_factor(factor.max(0.0));
                }
            }
        }
    }

    pub fn has_pending(&self) -> bool {
        self.devices.values().any(|device| !device.configured)
            || self.libinput_devices.values().any(|device| device.pending)
            || (matches!(self.keymap, Some((_, true)))
                && self.keyboards.values().any(|keyboard| !keyboard.keymap_set))
    }

    pub fn layout_count(&self) -> usize {
        self.keyboard.layouts().len()
    }

    pub fn next_layout(&mut self) -> bool {
        let count = self.layout_count() as u32;
        if count < 2 {
            return false;
        }
        for keyboard in self.keyboards.values() {
            keyboard
                .handle
                .set_layout_by_index(((keyboard.layout + 1) % count) as i32);
        }
        true
    }

    fn layout_label(&self, index: u32, name: Option<String>) -> Option<String> {
        self.keyboard
            .layouts()
            .get(index as usize)
            .cloned()
            .or_else(|| name.map(|name| name.chars().take(3).collect::<String>().to_lowercase()))
    }
}

fn apply_pointer(device: &RiverLibinputDeviceV1, settings: &Pointer, qh: &QueueHandle<Wm>) {
    use river_libinput_device_v1 as d;
    if let Some(on) = settings.tap {
        device.set_tap(
            if on {
                d::TapState::Enabled
            } else {
                d::TapState::Disabled
            },
            qh,
            ("tap",),
        );
    }
    if let Some(on) = settings.tap_drag {
        device.set_drag(
            if on {
                d::DragState::Enabled
            } else {
                d::DragState::Disabled
            },
            qh,
            ("tap-drag",),
        );
    }
    if let Some(on) = settings.natural_scroll {
        device.set_natural_scroll(
            if on {
                d::NaturalScrollState::Enabled
            } else {
                d::NaturalScrollState::Disabled
            },
            qh,
            ("natural-scroll",),
        );
    }
    if let Some(on) = settings.disable_while_typing {
        device.set_dwt(
            if on {
                d::DwtState::Enabled
            } else {
                d::DwtState::Disabled
            },
            qh,
            ("disable-while-typing",),
        );
    }
    if let Some(on) = settings.middle_emulation {
        device.set_middle_emulation(
            if on {
                d::MiddleEmulationState::Enabled
            } else {
                d::MiddleEmulationState::Disabled
            },
            qh,
            ("middle-emulation",),
        );
    }
    if let Some(on) = settings.left_handed {
        device.set_left_handed(
            if on {
                d::LeftHandedState::Enabled
            } else {
                d::LeftHandedState::Disabled
            },
            qh,
            ("left-handed",),
        );
    }
    if let Some(profile) = settings.accel_profile {
        device.set_accel_profile(
            match profile {
                AccelProfile::Flat => d::AccelProfile::Flat,
                AccelProfile::Adaptive => d::AccelProfile::Adaptive,
            },
            qh,
            ("accel-profile",),
        );
    }
    if let Some(speed) = settings.accel_speed {
        device.set_accel_speed(
            speed.clamp(-1.0, 1.0).to_ne_bytes().to_vec(),
            qh,
            ("accel-speed",),
        );
    }
    if let Some(method) = settings.click_method {
        device.set_click_method(
            match method {
                ClickMethod::None => d::ClickMethod::None,
                ClickMethod::ButtonAreas => d::ClickMethod::ButtonAreas,
                ClickMethod::Clickfinger => d::ClickMethod::Clickfinger,
            },
            qh,
            ("click-method",),
        );
    }
}

impl Dispatch<RiverInputManagerV1, ()> for Wm {
    wayland_client::event_created_child!(Wm, RiverInputManagerV1, [
        river_input_manager_v1::EVT_INPUT_DEVICE_OPCODE => (RiverInputDeviceV1, ())
    ]);

    fn event(
        wm: &mut Self,
        _: &RiverInputManagerV1,
        event: river_input_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let river_input_manager_v1::Event::InputDevice { id } = event {
            wm.input.devices.insert(
                id.id(),
                Device {
                    handle: id,
                    keyboard: false,
                    configured: true,
                },
            );
        }
    }
}

impl Dispatch<RiverInputDeviceV1, ()> for Wm {
    fn event(
        wm: &mut Self,
        device: &RiverInputDeviceV1,
        event: river_input_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            river_input_device_v1::Event::Type {
                _type: WEnum::Value(kind),
            } => {
                if let Some(known) = wm.input.devices.get_mut(&device.id()) {
                    known.keyboard = kind == river_input_device_v1::Type::Keyboard;
                    known.configured = false;
                }
                wm.request_manage();
            }
            river_input_device_v1::Event::Removed => {
                wm.input.devices.remove(&device.id());
                device.destroy();
            }
            _ => {}
        }
    }
}

impl Dispatch<RiverXkbConfigV1, ()> for Wm {
    wayland_client::event_created_child!(Wm, RiverXkbConfigV1, [
        river_xkb_config_v1::EVT_XKB_KEYBOARD_OPCODE => (RiverXkbKeyboardV1, ())
    ]);

    fn event(
        wm: &mut Self,
        _: &RiverXkbConfigV1,
        event: river_xkb_config_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let river_xkb_config_v1::Event::XkbKeyboard { id } = event {
            wm.input.keyboards.insert(
                id.id(),
                XkbKeyboard {
                    handle: id,
                    layout: 0,
                    keymap_set: false,
                },
            );
            wm.request_manage();
        }
    }
}

impl Dispatch<RiverXkbKeyboardV1, ()> for Wm {
    fn event(
        wm: &mut Self,
        keyboard: &RiverXkbKeyboardV1,
        event: river_xkb_keyboard_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            river_xkb_keyboard_v1::Event::Layout { index, name } => {
                if let Some(known) = wm.input.keyboards.get_mut(&keyboard.id()) {
                    known.layout = index;
                }
                let label = wm.input.layout_label(index, name);
                if wm.input.layout_name != label {
                    wm.input.layout_name = label;
                    wm.request_manage();
                }
            }
            river_xkb_keyboard_v1::Event::Removed => {
                wm.input.keyboards.remove(&keyboard.id());
                keyboard.destroy();
            }
            _ => {}
        }
    }
}

impl Dispatch<RiverXkbKeymapV1, ()> for Wm {
    fn event(
        wm: &mut Self,
        keymap: &RiverXkbKeymapV1,
        event: river_xkb_keymap_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let ours = wm
            .input
            .keymap
            .as_ref()
            .is_some_and(|(known, _)| known.id() == keymap.id());
        match event {
            river_xkb_keymap_v1::Event::Success if ours => {
                if let Some((_, ready)) = &mut wm.input.keymap {
                    *ready = true;
                }
                wm.request_manage();
            }
            river_xkb_keymap_v1::Event::Failure { error_msg } => {
                log!("keyboard layout: {error_msg}");
                if ours {
                    wm.input.keymap = None;
                    keymap.destroy();
                }
                wm.report_error(format!("Keyboard layout: {error_msg}"));
            }
            _ => {}
        }
    }
}

impl Dispatch<RiverLibinputConfigV1, ()> for Wm {
    wayland_client::event_created_child!(Wm, RiverLibinputConfigV1, [
        river_libinput_config_v1::EVT_LIBINPUT_DEVICE_OPCODE => (RiverLibinputDeviceV1, ())
    ]);

    fn event(
        wm: &mut Self,
        _: &RiverLibinputConfigV1,
        event: river_libinput_config_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let river_libinput_config_v1::Event::LibinputDevice { id } = event {
            wm.input.libinput_devices.insert(
                id.id(),
                Libinput {
                    handle: id,
                    device: None,
                    touchpad: false,
                    pending: false,
                },
            );
        }
    }
}

impl Dispatch<RiverLibinputDeviceV1, ()> for Wm {
    fn event(
        wm: &mut Self,
        device: &RiverLibinputDeviceV1,
        event: river_libinput_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(known) = wm.input.libinput_devices.get_mut(&device.id()) else {
            return;
        };
        match event {
            river_libinput_device_v1::Event::InputDevice { device: input } => {
                known.device = Some(input.id());
                if device.version() < 2 {
                    known.pending = true;
                    wm.request_manage();
                }
            }
            river_libinput_device_v1::Event::TapSupport { finger_count } => {
                known.touchpad = finger_count > 0;
            }
            river_libinput_device_v1::Event::Done => {
                known.pending = true;
                wm.request_manage();
            }
            river_libinput_device_v1::Event::Removed => {
                wm.input.libinput_devices.remove(&device.id());
                device.destroy();
            }
            _ => {}
        }
    }
}

impl Dispatch<RiverLibinputResultV1, (&'static str,)> for Wm {
    fn event(
        _: &mut Self,
        _: &RiverLibinputResultV1,
        event: river_libinput_result_v1::Event,
        (setting,): &(&'static str,),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            river_libinput_result_v1::Event::Unsupported => {
                log!("input setting {setting} is not supported by a device")
            }
            river_libinput_result_v1::Event::Invalid => log!("input setting {setting} is invalid"),
            _ => {}
        }
    }
}
