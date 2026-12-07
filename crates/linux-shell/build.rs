//! Build inputs for the vendored protocol XML.
//!
//! `wayland-scanner` 0.31 is a proc-macro crate with no API a build script
//! can call, so code generation happens where the macro expands — inside the
//! crate — once the keybind client lands. Until then this script only tracks
//! the vendored XML as a build input.

fn main() {
    println!("cargo:rerun-if-changed=protocols/vicinae-hotkey-v1.xml");
}
