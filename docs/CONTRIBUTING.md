# Contributing to Rappel

Thanks for your interest in improving Rappel. This guide covers local setup, the build and test workflow, and the project layout. For user-facing documentation, see [`README.md`](../README.md).

## Prerequisites

- Rust: the exact toolchain is pinned in `rust-toolchain.toml`.
- [mise](https://mise.jdx.dev/): runs the project tasks in `mise.toml` and reads the pinned toolchain file.
- MinGW-w64 linker: required to link the `x86_64-pc-windows-gnu` target.

## Setup

Install the toolchain, trust the project configuration locally, and install the pre-commit hook:

```bash
mise trust
mise install
mise run hooks-install
```

`mise run hooks-install` points this clone's `core.hooksPath` at `.githooks`, which runs formatting, lint, and test checks before each commit.

## Building

Build the release executable:

```bash
mise run build-windows-release
```

## Checks and tests

The pre-commit task runs the "fast" checks:

```bash
mise run pre-commit
```

Run `mise run ci` before opening a pull request when you can.

The Windows test suite replaces the current clipboard content and serializes its own clipboard tests.

## Project structure

Rappel is a Cargo workspace; dependencies point inward from adapters to policy.

| Crate                  | Role                                                                                                                                                  |
| ---------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------- |
| `crates/core`          | Platform-independent policy: content model, history, filtering, picker state, keyboard mapping, settings, restore outcomes, and the native shell port |
| `crates/ui-shell`      | egui/eframe widgets and rendering; translates UI events into core state and owns no OS handles                                                        |
| `crates/windows-shell` | Windows clipboard monitor and owner, format capture and restore, and global hotkey                                                                    |
| `crates/linux-shell`   | Linux/Wayland/Hyprland adapter: clipboard monitor, visibility and global keybind                                                                      |
| `crates/app`           | Composition root (`rappel` binary): wires the native shell, UI, tray, settings paths, and diagnostics                                                 |

## Guidelines

- Keep decision-bearing logic in `crates/core` and have adapters and widgets translate events instead of owning policy.
- Keep UI state handling in `crates/ui-shell` pure with respect to operating system APIs; native integration belongs in the platform shell crates.
- Add or update focused tests alongside behavior changes. Core logic should stay testable without a real window, clipboard, or hotkey.
- Run formatting and Clippy before committing; warnings are denied in CI.
- Keep clipboard-related diagnostics free of clipboard content.
- Keep commits focused and write commit messages in the style already used by the repository.
- Keep changes scoped: avoid mixing unrelated refactors with behavior changes.
