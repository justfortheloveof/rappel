<p align="center"><img src="crates/ui-shell/assets/logo.svg" alt="Rappel" width="340"></p>

<p align="center">A fast, keyboard-driven clipboard manager for Windows.</p>
<p align="center">Rappel is a productivity tool, meant to be a replacement for the Windows clipboard (<code>win+v</code>).</p>
<p align="center">It provides a <strong>searchable</strong> history of your clipboard and many configurable convenience features.</p>

## Features

- **Clipboard history** - control the total size, count and/or age of historical entries
- **Instant filtering** - fuzzy and substring mode. Matches are highlighted in both panes as you type
- **Details pane** - show the full entry with optional line numbers, white-space hints and metadata
- **Keyboard first** - open, search, navigate, restore, and hide without touching the mouse. Mouse interactions also work
- **Image previews** - images are shown inline in the details pane
- **Files** - when you copy one or more files, Rappel stores and displays the list of file paths
- **Every clipboard format** - stores text, images, file lists, HTML/RTF, and custom formats together as one entry, and restores the retained formats faithfully
- **Private and local** - history lives only in memory and starts empty on each launch. Only your settings (and errors, if any) are written to disk. No analytics, no telemetry, no network usage at all

## Usage

### Normal View

Rappel opens centered on the monitor that has the cursor. The filter field is always focused, you can type/filter at any time. The left pane lists matches: with no query, results are newest first. Substring keeps that order, while Fuzzy ranks the best matches first. The right pane shows the details of the highlighted entry in full.

![Rappel normal view showing the filter, entry list, and details pane](docs/assets/screenshots/normal-view.png)

| Shortcut                              | Action                                              |
| ------------------------------------- | --------------------------------------------------- |
| Global keybind (`ctrl+alt+h` default) | Show or hide Rappel                                 |
| `Up` / `Down` / `Single Click`        | Move cursor through the list of entries             |
| `Enter` / `Double Click`              | Restore the highlighted entry and hide Rappel       |
| `Escape` / focus loss                 | Hide Rappel                                         |
| `Ctrl+F`                              | Toggle Fuzzy / Substring matching                   |
| `Tab` / `Shift+Tab`                   | Move focus between the filter and the settings gear |

> [!WARNING]
> Entries with no restorable content are marked **view only**: you can search and inspect them, but selecting one does nothing.

Rappel hides when it loses focus and stays in the notification area. Choose **Quit** from the tray menu to exit.

### Tray Icon

Rappel lives in the notification area. Left-click the tray icon to show and focus Rappel. Right-click it to open a menu with a single **Quit** option.

### Settings

Open settings with the gear button. When you later return to the main screen, your query and highlight are preserved.

![Rappel settings screen showing keybind, display, filtering, and history options](docs/assets/screenshots/settings.png)

Hover over the information icons (ⓘ) to view tooltips describing the settings.

> [!NOTE]
> **Global Keybind** - click the field and press a key combination. If the combination is already taken, the field is marked as required so you can pick another one.

Changes take effect immediately and are saved to disk when Rappel hides or exits.
A missing, corrupt, or out-of-range value in the settings file falls back to the default for that setting.

### Other Keyboard Shortcuts

| Shortcut                       | Action                                    |
| ------------------------------ | ----------------------------------------- |
| `PageUp` / `PageDown`          | Move the highlight by one page            |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | Scale interface in / out / reset          |
| `Ctrl+C` / `Ctrl+X` / `Ctrl+V` | Native copy, cut, and paste in the filter |
| `Ctrl+Z` / `Ctrl+Y`            | Undo / redo filter edits                  |

## Configuration and Data

| File          | Location                                    |
| ------------- | ------------------------------------------- |
| Settings      | `%LOCALAPPDATA%\rappel\settings.toml`       |
| Logs          | `%LOCALAPPDATA%\rappel\rappel.log`          |
| Previous logs | `%LOCALAPPDATA%\rappel\rappel.previous.log` |

At startup, a non-empty diagnostics log becomes the previous log, replacing any older one, and Rappel starts a new log. The diagnostics logs record errors only and never contain clipboard content.

## Getting Started

Rappel is a single self-contained executable. Build the release executable from source:

```bash
mise run build-windows-release
```

The result is `target/x86_64-pc-windows-gnu/release/rappel.exe`. See [`docs/CONTRIBUTING.md`](docs/CONTRIBUTING.md) for toolchain setup and development builds.

Launch the executable and copy something. Rappel shows a brief splash on launch, then lives in the notification area and creates no taskbar button. Press `ctrl+alt+h` (its default global shortcut) to open Rappel from any application.

> [!TIP]
> Add Rappel to your Windows Startup apps if you want it available automatically after sign-in

## Troubleshooting

- **Rappel shows an error or does not start.** Check both `rappel.log` and `rappel.previous.log`, in the location given under [Configuration and Data](#configuration-and-data).
- **The shortcut does nothing.** Another application may already have claimed the combination. Open Rappel from the tray icon, click the settings gear, and bind a different combination.
- **An entry says view only.** The copy offered no content Rappel can write back, for example a format owned by another process that only exposes a live handle. You can still read it, but it cannot be restored.
- **History is empty after restarting.** History is intentionally in memory only. Only settings persist.
- **A copied item is missing or incomplete.** Some applications delay or restrict clipboard formats so the data cannot be read at capture time. We read what comes in and try to handle it.

## Limitations

- History is in memory only and is cleared when Rappel exits.
- Only copies made while Rappel is running are captured, the existing clipboard is not imported at startup.
- One entry can exceed the total size budget, Rappel keeps the most recent copy as a one-entry floor rather than discarding it.
- Restore is best effort per format: if one retained format cannot be written, the remaining formats are still attempted.
- Running a second instance creates a second tray icon and is not prevented.

## License

Rappel is released under the MIT License. See [`LICENSE`](LICENSE).
