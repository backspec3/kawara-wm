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
