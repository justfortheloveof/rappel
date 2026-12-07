//! Client types generated from the vendored `vicinae-hotkey-v1` protocol XML.
//!
//! The scanner macros expand from the derived code-generation copy of the
//! vendored XML (see `build.rs` and `protocols/README.md`): the bitfield
//! `modifiers` enum becomes a plain `uint` argument, so the generated client
//! needs no `bitflags` dependency; the modifier bit values are applied by the
//! keybind mapping layer.

pub mod __interfaces {
    use wayland_client::backend as wayland_backend;
    use wayland_client::protocol::__interfaces::*;
    wayland_scanner::generate_interfaces!("protocols/vicinae-hotkey-v1.codegen.xml");
}

// The generated code reaches the crate and the core protocol types through
// `super::wayland_client` and `super::<interface module>`, so both names must
// live in this module's namespace. The redundancy lint cannot see the
// macro-expanded references; removing the import breaks the build.
use self::__interfaces::*;
#[allow(clippy::single_component_path_imports)]
use wayland_client;
use wayland_client::protocol::*;

wayland_scanner::generate_client_code!("protocols/vicinae-hotkey-v1.codegen.xml");
