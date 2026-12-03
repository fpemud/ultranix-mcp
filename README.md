# ultranix-mcp

[![Version](https://img.shields.io/badge/version-1.4.0-blue.svg)](Cargo.toml)
[![License: ISC](https://img.shields.io/badge/License-ISC-yellow.svg)](LICENSE)
[![Platform](https://img.shields.io/badge/platform-Linux%20%28Wayland%20%2B%20Hyprland%29-lightgrey.svg)](https://hyprland.org/)
[![Rust](https://img.shields.io/badge/rust-2024-orange.svg)](https://www.rust-lang.org/)
[![MCP SDK](https://img.shields.io/badge/MCP%20SDK-rmcp-purple.svg)](https://github.com/modelcontextprotocol/rust-sdk)
[![Status](https://img.shields.io/badge/status-1.4.0%20implemented-brightgreen.svg)](ROADMAP.md)

**ultranix-mcp is the enterprise-grade, secure Linux desktop-automation layer
for AI agents.**It gives Model Context Protocol (MCP) clients - Claude
Desktop, Claude Code, Cursor, Windsurf, and any MCP-enabled assistant - the
ability to see, click, type, and drive a Wayland desktop: mouse, keyboard,
screenshots, OCR, icon finding, window management, and accessibility-tree
inspection.

ultranix-mcp is **Wayland-native by design**: compositor protocols first,
behind the same trust surface as its siblings (ultramac on
macOS, ultrawin on Windows): input sanitization and a runtime
access-control policy. It is the first Linux desktop MCP to
combine a cross-compositor fallback ladder, a full access-control surface, and a
tri-OS sibling contract - organisations can let agents control a Linux
desktop without giving up control themselves.

> **Status:**v1.4.0 implemented. Phases 0-5 of
> [ROADMAP.md](ROADMAP.md) have shipped, plus the v1.1.0 wave (layer-shell
> overlay, OCR cache),
> the v1.2.0 breadth wave (clipboard
> tools, sway/Wayfire/river/KDE/GNOME
> session detection, per-backend cargo features), the
> v1.3.0 policy wave (runtime access-control policy,
> `--readonly`/`--allow-tools`/`--deny-tools`), and the v1.4.0
> reach wave (Wayfire/river/GNOME window rungs,
> OCI image + `-bin` package) - see
> [CHANGELOG.md](CHANGELOG.md) for per-release notes. The verified target
> environment is **CachyOS (Arch) + Hyprland on Wayland** with a live
> AT-SPI2 bus, on Rust 1.98.1.

---

## Features

- **Precision Mouse Control**- click, double-click, drag, scroll,
  button-state control, position queries, and smooth path movement via the
  `zwlr_virtual_pointer_v1` protocol. No root, no helper daemons.
- **Advanced Keyboard Input**- type text and drive key states through
  `virtual-keyboard-unstable-v1`, with full modifier and keymap handling.
- **Intelligent Vision**- in-process `wlr-screencopy-unstable-v1` capture,
  ONNX Runtime OCR (`ort` crate), and OWL-ViT icon finding. Region
  screenshots, color sampling (`color_at`), and session spatial focus
  (`set_spatial_focus` scopes `screenshot`/`find_text_on_screen`/`find_icon`),
  and real `screen_highlight` overlays via `zwlr_layer_shell_v1`
  (translucent, click-through; `-32010 ProviderUnavailable` on
  compositors/sessions without layer-shell - see
  [docs/TOOLS.md](docs/TOOLS.md)).
- **Window Management**- list, focus, move, resize, close, and inspect
  windows through Hyprland's IPC socket (`j/clients`, `j/activewindow`,
  `dispatch ...`), sway's own IPC protocol on `$SWAYSOCK`, Wayfire's
  `ipc`/`ipc-rules` plugins on `$WAYFIRE_SOCKET`, or `wlr-toplevel` as the
  shared wlroots fallback rung and the sole rung on river and other
  unknown wlroots sessions (river focused-view `close`/`move`/`resize`
  are unavailable without `riverctl`), the `kdotool` library on Plasma 6
  (active-window query only - no enumeration or dispatch), or the
  "Window Calls" Shell extension on GNOME (when installed).
  Workspaces are a first-class sibling concept: `get_workspaces` /
  `switch_workspace` enumerate and switch workspaces over the same
  compositor IPC (Hyprland `j/workspaces` + `dispatch workspace`, sway
  `GET_WORKSPACES`, Wayfire `window-rules/list-wsets` +
  `wsets/set-output-wset`), and `window_control`'s `move_to_workspace`
  action moves a window between them.
  **No external binary is spawned by any provider.**
- **UI Inspection**- full accessibility-tree access over AT-SPI2
  (`atspi` crate): UI-tree dumps, focused-element queries, element search,
  and wait-for-element synchronization.
- **Clipboard**- `clipboard_get`/`clipboard_set`/`clipboard_clear` over
  in-process `wl-clipboard-rs` (Wayland).
- **Runtime Access Control**- input sanitization and a runtime
  access-control policy (`--readonly`/`--allow-tools`/`--deny-tools`). See
  [SECURITY.md](SECURITY.md).
- **Human Stop / Kill Switch**- `control` arms an on-screen STOP banner
  while the AI is acting; a human clicks STOP to refuse every
  input-injection tool (`-32020 StoppedByUser`) until `control resume` or
  the banner's RESUME button. Read tools stay available while stopped so a
  human can always see what happened. See [docs/TOOLS.md](docs/TOOLS.md).

---

## Architecture

ultranix-mcp is a single Rust 2024 binary on the `tokio` runtime, built on
[`rmcp`](https://github.com/modelcontextprotocol/rust-sdk) - the official
Model Context Protocol Rust SDK - with a native **stdio** transport.

The desktop-automation layer is organised as **provider traits behind
dependency injection**(the pattern proven in ultrawin's `src/traits.rs`):
every capability is an `Option<Arc<dyn Trait>>`, so missing compositor
features or headless CI degrade gracefully instead of failing hard. Mock providers implement the same traits, which keeps the full
tool surface testable without a Wayland session.

| Provider trait | Responsibility | Primary backend |
| --- | --- | --- |
| `CaptureProvider` | Screenshots, region capture, screen info | `wlr-screencopy-unstable-v1` (in-process) |
| `InputProvider` | Pointer, scroll, keyboard events | `zwlr_virtual_pointer_v1` + `virtual-keyboard-unstable-v1` |
| `UIAutomationProvider` | UI tree, focused element, element search | AT-SPI2 via `atspi` |
| `WindowProvider` | Window list/focus/move/close | `hyprctl` IPC socket (new vs. ultrawin) |
| `VisionProvider` | OCR, icon finding | `ort` (ONNX Runtime; CPU, OpenVINO, CUDA, ROCm EPs) |
| `OverlayProvider` | `screen_highlight` overlay | `zwlr_layer_shell_v1` (Wayland-only) |
| `ClipboardProvider` | Clipboard read/write | `wl-clipboard-rs` (in-process Wayland data-control) |

**Backend priority ladder.**At startup the server detects the session via
`XDG_CURRENT_DESKTOP` plus compositor signatures
(`HYPRLAND_INSTANCE_SIGNATURE`, `SWAYSOCK`, `WAYFIRE_SOCKET`,
`KDE_SESSION_VERSION`, ...) resolving Hyprland, sway, Wayfire, river, KDE,
GNOME, or Other - then binds each provider to the best available backend:

1. **wlroots-native**- in-process Wayland protocols (Hyprland, sway,
   Wayfire, river, and most unknown wlroots compositors; no root)
2. Capture is part of the same in-process rung (`wlr-screencopy`);
   no capture helper binary is spawned.

KDE/GNOME Wayland sessions keep their native window IPC rungs but implement
neither wlr-screencopy nor the wlr virtual-input protocols, so their capture
and input slots stay empty (`ProviderUnavailable`).

> **Compositor scope - direction under review.** The hard constraints in
> [`AGENTS.md`](AGENTS.md) (Wayland-only; wlr virtual-pointer/keyboard input
> only - `/dev/uinput` never used; zero-interaction, so no XDG Desktop Portal
> consent backends) mean **non-wlroots Wayland sessions are missing the basic
> automation primitives**: no input injection at all, and no full-screen
> capture outside wlr-screencopy. On KDE/GNOME/COSMIC/Weston the mouse,
> keyboard and screenshot slots answer `ProviderUnavailable`; only the
> wlroots family (Hyprland, sway, Wayfire, river, niri, labwc) gets a complete
> surface.
>
> Two honest directions are on the table:
>
> 1. **Refocus as `wlroots-mcp`** - support only wlroots-based compositor
>    sessions, where every tool works end to end, and drop the partial
>    KDE/GNOME/COSMIC rungs. This matches the constraint reality: the wlroots
>    family is the only session family with a complete surface.
> 2. **Keep the compositor-agnostic parts** - the project already integrates
>    genuinely wlroots-independent features: AT-SPI2 UI inspection, local
>    ONNX vision/OCR, application launching, and the cross-compositor Wayland
>    protocols it already speaks (`ext_foreign_toplevel_list_v1`,
>    `ext_image_copy_capture_v1`, `zwlr_layer_shell_v1` where the compositor
>    implements it, `wlr-data-control`). Non-wlroots sessions would then be
>    documented as *read/window-only* - no input injection.
>
> **The development direction is currently ambiguous**: the project may become
> a wlroots-only server (`wlroots-mcp`) or keep its compositor-agnostic
> read/window surface and document non-wlroots as partial. Both are
> defensible; this README and [`docs/TOOLS.md`](docs/TOOLS.md) describe the
> current wlroots-first position until that scope decision is made.

Window management rides compositor IPC where it exists: Hyprland's IPC
socket, sway's i3-flavoured IPC (`$SWAYSOCK`, shipped at v1.2.0) on
sway, Wayfire's `ipc`/`ipc-rules` plugins (`$WAYFIRE_SOCKET`, v1.4.0) on
Wayfire, `zwlr_foreign_toplevel_manager_v1` as the shared wlroots rung -
the sole window rung on river and unknown wlroots sessions (niri,
labwc, ...; river focused-view `close`/`move`/`resize` are intentionally
unavailable without `riverctl`), the `kdotool` library (active-window
query only) on Plasma 6, and the "Window Calls" Shell extension over
D-Bus on GNOME (v1.4.0, extension required - `org.gnome.Shell.Eval` is
deliberately unused).

```mermaid
graph TB
    subgraph "Client Layer"
        AI[AI Assistant / Agent]
        MCP[MCP Client]
    end

    subgraph "Transport Layer"
        STDIO[STDIO<br/>never requires auth]
    end

    subgraph "Security Layer"
        SAN[Input Sanitization<br/>runtime access-control policy]
    end

    subgraph "Core (rmcp + tokio)"
        SERVER[ultranix-mcp server]
        TOOLS[35 tools - 7 categories]
    end

    subgraph "Providers - Option&lt;Arc&lt;dyn Trait&gt;&gt;"
        CAP[CaptureProvider]
        INP[InputProvider]
        UIA[UIAutomationProvider]
        WIN[WindowProvider]
        VIS[VisionProvider]
        CLIP[ClipboardProvider]
    end

    subgraph "Backends - priority order"
        WLR[wlroots-native<br/>screencopy - virtual-pointer - virtual-keyboard]
        HYPR[Hyprland IPC socket]
        SWAY[sway IPC - SWAYSOCK]
        WF[Wayfire IPC - WAYFIRE_SOCKET]
        WTOP[wlr-foreign-toplevel - shared wlroots rung]
        GS[gnome-shell - Window Calls ext]
        KDOT[kdotool library - KDE active window]
        ATSPI[AT-SPI2 bus]
        ORT[ONNX Runtime - ort]
        WLC[wl-clipboard]
    end

    AI --> MCP
    MCP --> STDIO
    STDIO --> SAN --> SERVER
    SERVER --> TOOLS
    TOOLS --> CAP
    TOOLS --> INP
    TOOLS --> UIA
    TOOLS --> WIN
    TOOLS --> VIS
    TOOLS --> CLIP
    CAP --> WLR
    INP --> WLR
    WIN --> HYPR
    WIN --> SWAY
    WIN --> WF
    WIN --> WTOP
    WIN --> GS
    WIN --> KDOT
    UIA --> ATSPI
    VIS --> ORT
    CLIP --> WLC
```

**Token efficiency.**Tool definitions cost context window. ultranix-mcp
supports `--category=` filtering so you expose only the tools you need:

```bash
# Serve only mouse + keyboard tools
ultranix-mcp --category=mouse,keyboard
```

Categories: `mouse`, `keyboard`, `vision` (capture/OCR/UI-tree),
`automation` (misc), `admin` (window), `clipboard`.
Default: all.

---

## Why ultranix-mcp?

| Capability | **ultranix-mcp**| hypruse | Peekaboo | xdotool-based MCP servers | DE-specific approaches (GNOME/KDE) |
| --- | :---: | :---: | :---: | :---: | :---: |
| **Linux-native automation**(mouse/keyboard/windows) | Wayland-only | (Hyprland only) | - (macOS only) | X11 only | single-DE |
| **Compositor-protocol input**(no root) | wlr virtual-pointer + virtual-keyboard | wlr protocols | n/a | - | - |
| **Graceful backend fallback**(wlr only) | | - (Hyprland-only) | - | - | - |
| **Window management via compositor IPC**| Hyprland IPC - sway IPC - Wayfire IPC - wlr-toplevel - GNOME Window Calls - `kdotool` library | `hyprctl` | | partial (`wmctrl`) | partial (KWin scripts / Shell) |
| **Accessibility tree**| AT-SPI2 | AT-SPI via `busctl` (incl. `click_ui`) | macOS AX | - | partial |
| **OCR + vision / icon finding**(local ONNX) | | partial | partial | - | - |
| **Input sanitization**| | - | - | - | - |
| **Single static binary**| | - (Python/`uvx`) | - | - | - |
| **Open source**| (ISC) | | | varies | varies | **The takeaway:**ultranix-mcp is the first Linux desktop MCP combining a
*cross-compositor fallback ladder, a full access-control surface, and a tri-OS
sibling contract*. **hypruse**is the closest incumbent - Wayland-native
Hyprland control via the same compositor protocols - but ships no
access-control surface, no fallback ladder, and no sibling contract. Choose
ultranix-mcp when access control, trust, and session portability matter.

---

## Installation

### Option 1: AUR (packaging shipped, submission pending)

Arch-family PKGBUILDs (`ultranix-mcp`, `ultranix-mcp-git`, and the
prebuilt-binary `ultranix-mcp-bin`) ship in
[`packaging/`](packaging/) - AUR submission is tracked on
[ROADMAP.md](ROADMAP.md#phase-5--portability--packaging). A
`cargo install ultranix-mcp` path is supported once the crate is
published; see [docs/PACKAGING.md](docs/PACKAGING.md) §2 for the
build-time `ort` network-fetch caveat.

### Option 1b: OCI image (v1.4.0)

`ghcr.io/jxoesneon/ultranix-mcp` is published on every `v*` tag by
`.github/workflows/oci.yml` - intended for headless/CI use (bind-mount
`$XDG_RUNTIME_DIR` and the session bus to reach real
providers; see [docs/HEADLESS.md](docs/HEADLESS.md)).

### Option 2: Build from source

**Prerequisites:**

- Linux with a Wayland session - verified on **CachyOS (Arch) + Hyprland**
- [Rust](https://rustup.rs/) 1.98+ (2024 edition; verified on 1.98.1)
- No external desktop helper binaries required at runtime.
- Optional: an AT-SPI2 accessibility bus (UI inspection), Wayland
  data-control support (clipboard tools via in-process `wl-clipboard-rs`),
  a Plasma 6 session (active-window query via the `kdotool` library), the
  GNOME "Window Calls" Shell extension (window tools on GNOME)

**Steps:**

1.  **Clone the repository:**

    ```bash
    git clone https://github.com/jxoesneon/ultranix-mcp.git
    cd ultranix-mcp
    ```

2.  **Build the project:**

    ```bash
    cargo build --release
    ```

3.  **Start the server:**

    ```bash
    # Stdio transport - the MCP client spawns the binary
    ./target/release/ultranix-mcp

    # Filter to a subset of tool categories (reduce context overhead)
    ./target/release/ultranix-mcp --category=mouse,keyboard
    ```

4.  **Run tests**(mock providers - no Wayland session required):

    ```bash
    cargo test
    ```

**Cargo features.** The Wayland, AT-SPI2, and ONNX vision backends are
always compiled in - there is no per-backend feature switch. The only
remaining features are the optional ONNX Runtime execution providers:

| Feature | Default | Effect |
| --- | --- | --- |
| `vision-cuda` | off | CUDA execution provider (implies `ort/load-dynamic`; point `ORT_DYLIB_PATH` at a matching ONNX Runtime build) |
| `vision-openvino` | off | OpenVINO execution provider (same `load-dynamic` caveat) |
| `vision-rocm` | off | ROCm execution provider (same `load-dynamic` caveat) |

Backends that are unavailable at runtime simply don't register - the
tools then answer `ProviderUnavailable` honestly. Full flag semantics
live in [docs/PACKAGING.md](docs/PACKAGING.md) §2.

### Option 3: Nix flake (unverified)

A `flake.nix` ships at the repo root: `nix build` produces the package,
`nix develop` enters a devShell with the Rust toolchain and native deps
(libxkbcommon, libclang for bindgen, session helper binaries),
and `nix run` launches the server. **Note:**the flake was written by
review and has not been evaluated in our toolchain - treat it as
unverified; fixes and confirmations welcome.

### MCP client configuration

Point your MCP client at the binary over stdio. Example for Claude
Desktop / Cursor (`claude_desktop_config.json` / `mcp.json`):

```json
{
  "mcpServers": {
    "ultranix": {
      "command": "ultranix-mcp",
      "args": []
    }
  }
}
```

Token-efficient variant - expose only the mouse, keyboard, and vision
categories:

```json
{
  "mcpServers": {
    "ultranix": {
      "command": "ultranix-mcp",
      "args": ["--category=mouse,keyboard,vision"]
    }
  }
}
```

---

## Configuration

ultranix-mcp is a stdio-only server (no listener, no client authentication -
the client spawns the process and owns its pipes). The following variables are
supported:

| Variable | Purpose | Default | Required |
| :--- | :--- | :--- | :--- |
| `ULTRANIX_MCP_LOG_LEVEL` | `tracing` verbosity (`error`, `warn`, `info`, `debug`, `trace`). | `info` | No |

**Data directory.**The runtime state root `~/.ultranix-mcp/` is reserved for
per-user runtime data (mode `0700`). ONNX vision models ship in
`/usr/share/` via the system package and are not stored here, and the
plugin tool-macro store was removed when that surface moved to a dedicated
orchestration MCP.

## Session Requirements & Security

Wayland automation replaces macOS-style permission prompts with compositor
capabilities. ultranix-mcp selects the least-privileged backend that works:

1.  **wlroots-native (Hyprland)**- `zwlr_virtual_pointer_v1`,
    `virtual-keyboard-unstable-v1`, and `wlr-screencopy-unstable-v1` are
    exposed to regular clients. **No root, no udev rules.**

KDE/GNOME Wayland sessions keep their native window IPC rungs but expose no
capture/input backend here - those tools answer `ProviderUnavailable` rather
than escalating privileges.

> **Security Note:**ultranix-mcp ships with built-in safeguards against
> injection attacks - strict input sanitization and a runtime
> access-control policy (`--readonly`/`--allow-tools`/`--deny-tools`).
> Read the full [SECURITY.md](SECURITY.md) and threat model.

---

## Tool Reference

*Summary mirror - [docs/TOOLS.md](docs/TOOLS.md) is the canonical tool
catalog (full schemas, per-tool errors).*

### Mouse (`--category=mouse`)

`mouse_click`, `mouse_double_click`, `mouse_move`, `mouse_get_position`,
`mouse_scroll`, `mouse_drag`, `mouse_button_control`

### Keyboard (`--category=keyboard`)

`type_text`, `key_control`

### Vision (`--category=vision`)

`screenshot`, `screen_info`, `screen_highlight`, `color_at`,
`set_spatial_focus`, `get_ui_tree`, `get_focused_element`, `find_element`,
`find_text_on_screen`, `find_icon`, `wait_for_ui_element`, `invoke_element`

### Automation (`--category=automation`)

`sleep`, `mouse_move_path`

### Admin (`--category=admin`)

`window_control`, `focus_window`, `get_windows`, `get_active_window`,
`get_workspaces`, `switch_workspace`

### Clipboard (`--category=clipboard`)

`clipboard_get`, `clipboard_set`, `clipboard_clear`

---

## Roadmap

See [ROADMAP.md](ROADMAP.md) for the delivery plan - all of Phases 0-5
(scaffold -> Hyprland I/O -> AT-SPI2 -> vision ->
portability/packaging) shipped as of v1.0.0, the v1.1.0 wave added the
layer-shell `screen_highlight` overlay and the OCR result cache, and the
v1.2.0 wave added
clipboard tools,
sway/Wayfire/river/KDE/GNOME session
detection with a sway window provider, per-backend cargo features, and the
v1.3.0 wave added the runtime
policy layer (`--readonly` and tool
allow/deny flags), and the
v1.4.0 wave closed the window-provider
coverage (Wayfire IPC, river `riverctl`, GNOME Window Calls),
and added the OCI image and `ultranix-mcp-bin` distribution artifacts -
see [CHANGELOG.md](CHANGELOG.md) for release
notes.

## Documentation

Design and security documents live in [`docs/`](docs/), including
architecture decision records under [`docs/adr/`](docs/adr/). Start with
[CONTRIBUTING.md](CONTRIBUTING.md) for the development workflow.

## Contributing

Contributions are welcome! Please read [CONTRIBUTING.md](CONTRIBUTING.md)
for the mock-provider testing pattern, the ADR process, and pull-request
conventions, and [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) for community
expectations.

## License

This project is licensed under the [ISC License](LICENSE).

---

<p align="center">
  <small>© 2026 ultranix-mcp authors.</small>
</p>
