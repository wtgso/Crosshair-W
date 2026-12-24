# Crosshair W `v1.0`

<p align="left">
  <img src="../.assets/crosshair-w-logo.svg" alt="Crosshair W Logo" width="360">
</p>

A native Wayland crosshair overlay for Linux gaming, written in **Rust**, with a custom-chrome GTK 4 graphical Designer and live overlay daemon.

The overlay daemon (`crosshaird`) speaks the Wayland `wlr-layer-shell` (`zwlr_layer_shell_v1`) and `wl_shm` protocols directly in pure Rust — no `libgtk4-layer-shell` runtime or `LD_PRELOAD` wrappers required — staying completely click-through, never stealing keyboard focus, and updating live over a zero-flicker IPC channel.

Built and tested on KDE Plasma (Wayland) and Hyprland. Works on any Wayland compositor supporting `zwlr_layer_shell_v1`.

## Features

- **Pure Rust Wayland Overlay** — direct `zwlr_layer_shell_v1` + `wl_shm` overlay surface with zero focus stealing, empty input region (100% click-through), and instant flicker-free live updates
- **Explore Library** — 30+ built-in crosshair presets with category filters (`Cross`, `Dot`, `T-Shape`, `Diagonal`, `Chevron`, `Outlined`, `Bloom`) and live search
- **Designer** — independent Center Dot, Lines, Outline, and Firing bloom/shape controls with an interactive live preview banner (multiple backdrops, up to 8x zoom, and click-to-test firing animation)
- **Saved Presets & Sharing** — searchable local preset gallery, undo/redo history, drag-and-drop import, self-contained `.toml` bundles (including embedded custom images), and PNG/SVG export
- **Position / Toggle** — per-pixel X/Y offset nudging, quick re-centering, instant show/hide toggle, XDG Global Shortcuts portal integration, and optional right-click crosshair hiding
- **App & System Options** — live UI translation across 8 languages (`English`, `Español`, `Français`, `Deutsch`, `Português`, `Русский`, `中文`, `日本語`), *Minimize on Boot*, *Start on Boot* (XDG autostart), *Close to System Tray* (StatusNotifierItem / DBusMenu), *Hardware Acceleration* toggle, *Zoom Level* (`50%`–`200%`), and *Full Quit*

## Build Dependencies

Requires Rust (`cargo` / `rustc`), `pkg-config`, GTK 4.12+, Cairo, GdkPixbuf, and Wayland client headers (plus `librsvg` for SVG icon/image decoding).

**Arch Linux / CachyOS / EndeavourOS:**
```sh
sudo pacman -S rust pkgconf gtk4 cairo gdk-pixbuf2 librsvg wayland
```

**Ubuntu (24.04+) / Debian:**
```sh
sudo apt install cargo rustc pkg-config libgtk-4-dev libcairo2-dev libgdk-pixbuf-2.0-dev librsvg2-common libwayland-dev
```

**Fedora:**
```sh
sudo dnf install cargo rust pkgconf-pkg-config gtk4-devel cairo-devel gdk-pixbuf2-devel librsvg2 wayland-devel
```

**openSUSE:**
```sh
sudo zypper install cargo rust pkg-config gtk4-devel cairo-devel gdk-pixbuf-devel librsvg-2-2 wayland-devel
```

## Quick Start (No Install Needed)

Clone the repository and run `./run.sh` directly:

```sh
./run.sh
```

Useful flags:
- `./run.sh --page designer` — open directly on a specific tab (`explore`, `saved`, `designer`, `position`, `options`)
- `./run.sh --minimized` — launch with the editor window minimized
- `./run.sh --no-overlay` — edit designs without starting or connecting to `crosshaird`
- `./run.sh --version` — print version (`Crosshair W 1.0`)

## Installation, Updating & Uninstalling

### Install

Build release binaries (`crosshair-w`, `crosshair-gui`, `crosshaird`, `crosshairctl`) and install them along with the **Crosshair W** desktop launcher and icon under `~/.local`:

```sh
./install.sh
```

Options:
- `./install.sh --install-deps` — automatically install missing system packages via `sudo`
- `sudo ./install.sh --system` — install system-wide under `/usr/local`

### Update

Pull the latest changes from Git, rebuild, and update your installation (if installed):

```sh
./update.sh
```

Options:
- `./update.sh --check` — check if updates are available without modifying files
- `./update.sh --install` — pull updates and also install to `~/.local`
- `./update.sh --no-install` — only update and rebuild the local folder

### Uninstall

Remove installed files (keeping your saved designs and settings in `~/.config/crosshair-w`):

```sh
./uninstall.sh
```

Options:
- `./uninstall.sh --purge` — also remove `~/.config/crosshair-w`
- `sudo ./uninstall.sh --system` — uninstall a system-wide `/usr/local` installation

## Usage

Launch **Crosshair W** (`./run.sh` or `crosshair-w` if installed). Opening the app starts the background overlay daemon (`crosshaird`) automatically if it isn't already running.

Select **SHOW** under **Position / Toggle** to display the crosshair on screen, customize your reticle under **Explore** or **Designer**, and manage startup, tray, language, and UI zoom under **Options**.

| Shortcut | Action |
| --- | --- |
| `Ctrl+O` | Import a `.toml` design or image |
| `Ctrl+P` | Open the large live preview window |
| `Ctrl+S` | Save current design to local presets |
| `Ctrl+Z` / `Ctrl+Shift+Z` | Undo / redo a design edit |
| `Ctrl+Home` | Center the crosshair |
| `Ctrl++` / `Ctrl+-` / `Ctrl+0` | Zoom UI in / out / reset to `100%` |
| `Alt+Shift+Arrows` | Nudge crosshair position by 1 px |

### CLI Control (`crosshairctl`)

Control the running overlay from scripts or compositor keybindings (`crosshairctl` when installed):

```sh
crosshairctl toggle      # show / hide
crosshairctl show
crosshairctl hide
crosshairctl move-left   # also move-right, move-up, move-down
crosshairctl status      # JSON status output
crosshairctl reload      # reload config.toml
crosshairctl quit        # stop the daemon
```

- **KDE Plasma:** System Settings -> Shortcuts -> Add New -> Command -> `crosshairctl toggle`
- **Hyprland:** `bind = $mainMod, X, exec, crosshairctl toggle`

## Configuration

Settings are stored at `$XDG_CONFIG_HOME/crosshair-w/config.toml` (default `~/.config/crosshair-w/config.toml`). The app manages this file automatically; see [`.assets/config.example.toml`](../.assets/config.example.toml) for all available options.

## Running Tests

```sh
xvfb-run -a env GDK_BACKEND=x11 GSK_RENDERER=cairo GTK_A11Y=none cargo test --manifest-path .assets/Cargo.toml -- --test-threads=1
```

## License

MIT. See [LICENSE](LICENSE).
