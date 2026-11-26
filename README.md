# Rappel

Clipboard manager for Windows

## Development

### Build on Ubuntu on WSL

WSL is used to build and test the app; the app itself only runs on Windows
because its clipboard monitor and global hotkey need Win32. Cross-compiling to
a Windows executable from Linux needs the GNU Rust target and a MinGW linker.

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
