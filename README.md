# Rappel

Clipboard manager for Windows and Linux (Wayland)

## Development

### Build and run on Linux

The app runs natively on Linux under Wayland, verified on Hyprland. A plain
workspace build is all it takes:

```bash
cargo build
```

or `cargo build --release`. There is nothing to install. On Linux the picker is
summoned and hidden with a global keybind, Alt+grave by default (rebindable in
settings); there is no tray icon. Settings live at
`~/.config/rappel/settings.toml` and the log at
`~/.local/state/rappel/rappel.log`.

Known gaps compared with the Windows build:

- Copies made by XWayland (X11) apps are invisible to the clipboard watcher:
  capture is Wayland-only.
- Clipboard content the app itself wrote dies with the app's process; on a
  desktop with a system clipboard manager a pasteable copy may persist, but the
  app's own copy does not survive its exit.
- There is no in-app quit on Linux: the process ends by kill or logout.

Outside Hyprland (or when `HYPRLAND_INSTANCE_SIGNATURE`/`XDG_RUNTIME_DIR` are
unset), clipboard capture, filtering and selection still work, but window
hide/summon and the global keybind are disabled and one ERROR is logged. This
is expected degradation.

### Build on Ubuntu on WSL

WSL is used to cross-build the Windows executable; on Linux the app runs
natively under Wayland. Cross-compiling to a Windows executable from Linux
needs the GNU Rust target and a MinGW linker.

One-time setup:

```bash
mise install
sudo apt update
sudo apt install mingw-w64
rustup target add x86_64-pc-windows-gnu
```

The repository pins Rust in `mise.toml`. If `mise run` reports the config is
untrusted, trust it locally with `mise trust`. The usual checks are:

```bash
mise run fmt-check
mise run lint
mise run test
mise run check
```

Build the release executable:

```bash
mise run build-windows-release
```

It is written to `target/x86_64-pc-windows-gnu/release/rappel.exe`.
