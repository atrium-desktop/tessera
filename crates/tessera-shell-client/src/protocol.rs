//! Client bindings for the private `tessera_shell_v1` protocol (ADR-0297).

#![allow(non_upper_case_globals, non_camel_case_types, missing_docs, dead_code)]

// The generated code resolves `super::wayland_client`.
#[allow(clippy::single_component_path_imports)]
use wayland_client;
use wayland_client::protocol::*;

pub mod __interfaces {
    use wayland_client::backend as wayland_backend;
    use wayland_client::protocol::__interfaces::*;
    wayland_scanner::generate_interfaces!(
        "../tessera-wayland-protocols/protocols/tessera-shell-v1.xml"
    );
}
use self::__interfaces::*;

wayland_scanner::generate_client_code!(
    "../tessera-wayland-protocols/protocols/tessera-shell-v1.xml"
);
