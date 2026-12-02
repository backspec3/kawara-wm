pub mod window_management {
    use wayland_client;
    use wayland_client::protocol::*;

    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocol/river-window-management-v1.xml");
    }

    use self::__interfaces::*;
    wayland_scanner::generate_client_code!("protocol/river-window-management-v1.xml");
}

pub mod xkb_bindings {
    use super::window_management::river_seat_v1;
    use wayland_client;

    pub mod __interfaces {
        use super::super::window_management::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocol/river-xkb-bindings-v1.xml");
    }

    use self::__interfaces::*;
    wayland_scanner::generate_client_code!("protocol/river-xkb-bindings-v1.xml");
}

pub mod layer_shell {
    use super::window_management::{river_output_v1, river_seat_v1};
    use wayland_client;

    pub mod __interfaces {
        use super::super::window_management::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocol/river-layer-shell-v1.xml");
    }

    use self::__interfaces::*;
    wayland_scanner::generate_client_code!("protocol/river-layer-shell-v1.xml");
}

pub mod input_management {
    use wayland_client;
    use wayland_client::protocol::*;

    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocol/river-input-management-v1.xml");
    }

    use self::__interfaces::*;
    wayland_scanner::generate_client_code!("protocol/river-input-management-v1.xml");
}

pub mod libinput_config {
    use super::input_management::river_input_device_v1;
    use wayland_client;

    pub mod __interfaces {
        use super::super::input_management::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocol/river-libinput-config-v1.xml");
    }

    use self::__interfaces::*;
    wayland_scanner::generate_client_code!("protocol/river-libinput-config-v1.xml");
}

pub mod xkb_config {
    use super::input_management::river_input_device_v1;
    use wayland_client;

    pub mod __interfaces {
        use super::super::input_management::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocol/river-xkb-config-v1.xml");
    }

    use self::__interfaces::*;
    wayland_scanner::generate_client_code!("protocol/river-xkb-config-v1.xml");
}
