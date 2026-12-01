# Architecture Overview

> **Status:**Implemented (v1.4.0) - all six phases of the plan in
> [Implementation Phases](#implementation-phases) have shipped, the
> v1.1.0 wave landed the layer-shell `OverlayProvider`/`screen_highlight`,
> PipeWire
> stream consumption on the portal RemoteDesktop path, the OCR result
> cache - and the v1.2.0 breadth wave added the `ClipboardProvider` +
> clipboard
> tool category, plugin tool-macros (`plugin_list`/`plugin_run`/
> `plugin_reload`), bounded `screen_record`, compositor-breadth session
> detection (sway/Wayfire/river/KDE/GNOME) with the `sway-ipc` window
> provider, the per-backend cargo-feature split, the framed v2 action-
> history format, and the AT-SPI element-scan cache. The v1.3.0
> policy-and-governance wave then added the fail-closed TOML runtime
> access-control policy (`--policy`, default
> `~/.config/ultranix-mcp/policy.toml`; `default_role`/`roles`),
> the `--readonly`/`--allow-tools`/
> `--deny-tools` CLI overrides scoped to `default_role`, the `-32018
> ReadOnlyMode`/`-32019 NotInToolList` policy-denial codes, `denied` in
> the tool-call outcome vocabulary, the `ultranix_mcp_backend_calls_total`
> and `ultranix_mcp_build_info` series (10 shipped in §7), and optional
> per-line HMAC-SHA256 signing of `audit.jsonl` via
> `ULTRANIX_MCP_AUDIT_SECRET` (ADR 0010). The v1.4.0 reach wave (ADR 0011)
> closed the remaining compositor window rungs - `wayfire-ipc`
> (`$WAYFIRE_SOCKET`, `ipc`/`ipc-rules` plugins), `riverctl` (river,
> focused-view-only rung: no window-list IPC exists, so
> `get_windows`/`get_active_window` return `isError` results while
> `window_control` drives the focused view), and
> `gnome-shell`
> (the Window Calls Shell extension on session D-Bus) - shipped
> `screen_stream` (rolling-window live capture under `stream-<ulid>`,
> 40 tools total), added dynamic plugin tool registration (manifest
> `tool` sections -> first-class `tools/list` entries routed through
> secured `plugin_run` dispatch), and landed the distribution artifacts
> (root `Dockerfile` + `oci.yml` publishing `ghcr.io/jxoesneon/
> ultranix-mcp` on tags, `packaging/ultranix-mcp-bin/`, `.SRCINFO`
> files, docs/HEADLESS.md).
> Items that remain unimplemented are marked inline as **planned /
> post-v1**.

ultranix-mcp is a Model Context Protocol (MCP) server providing complete Linux
desktop-automation capabilities through AI-accessible tools. It is the Linux sibling
of **ultramac-mcp**(macOS, TypeScript/Bun + FastMCP) and **ultrawin-mcp**(Windows,
Rust), and inherits ultrawin's trait-provider architecture while upgrading the MCP
substrate to the official `rmcp` Rust SDK.

- **Language / runtime:**Rust 2024 edition on tokio (verified toolchain: Rust 1.98.1)
- **MCP SDK:**`rmcp` (official `modelcontextprotocol/rust-sdk`)
- **Transport:**stdio only (the MCP client spawns and owns the process)
- **Primary target:**Hyprland on Wayland (verified on CachyOS + PipeWire +
  xdg-desktop-portal-hyprland + AT-SPI2), with graceful degradation to generic
  wlroots and XDG Desktop Portal paths.

## System Design

```mermaid
graph TB
    subgraph "Client Layer"
        AI[AI Assistant/Agent]
        MCP[MCP Client]
    end

    subgraph "Transport Layer"
        STDIO[STDIO]
    end

    subgraph "Security Layer"
        SANITIZE[Input Sanitization]
        ARGC[Arg-Constrained Exec<br/>grim - slurp - hyprctl*]
        PATHS[Path Whitelist<br/>$XDG_RUNTIME_DIR - /tmp - ~/.ultranix-mcp/**]
        CONSENT[Consent Gate<br/>destructive tools - -32015<br/>token bound to session + args_hash]
    end

    subgraph "Core Server (rmcp)"
        RMCP[rmcp ServerHandler]
        TOOLS[40 Automation Tools<br/>6 categories - --category filter<br/>+ plugin-exposed dynamic tools]
    end

    subgraph "Tool Categories"
        MOUSE[mouse - 7 tools]
        KB[keyboard - 2 tools]
        VISION[vision - 14 tools]
        AUTO[automation - 4 tools]
        ADMIN[admin - 10 tools]
        CLIP[clipboard - 3 tools]
    end

    subgraph "Provider Traits - Option<Arc<dyn Trait>> DI"
        PCAP[CaptureProvider]
        PIN[InputProvider]
        PUIA[UIAutomationProvider]
        PWIN[WindowProvider]
        PVIS[VisionProvider]
        POVL[OverlayProvider]
        PCLIP[ClipboardProvider]
    end

    subgraph "Backend Implementations"
        WLR[wlroots-native<br/>wlr-screencopy - virtual-pointer<br/>virtual-keyboard - layer-shell<br/>foreign-toplevel]
        PORTAL[XDG Desktop Portal<br/>Screenshot - RemoteDesktop+PipeWire via zbus]
        HYPR[hyprctl IPC<br/>$XDG_RUNTIME_DIR/hypr/$HYPRLAND_INSTANCE_SIGNATURE/.socket.sock]
        SWAY[sway IPC<br/>$SWAYSOCK - i3-flavoured wire protocol]
        ATSPI[AT-SPI2<br/>atspi crate]
        ORT[ort / ONNX Runtime<br/>CPU -> OpenVINO -> CUDA -> ROCm]
        WLC[Clipboard helpers<br/>wl-copy/wl-paste]
    end

    subgraph "Desktop Environment"
        COMPOSITOR[Compositor Session<br/>Hyprland - sway - Wayfire - river<br/>KDE - GNOME - Other]
        WAYLAND[Wayland Protocol Layer]
        DBUS[Session D-Bus<br/>AT-SPI2 - Portals]
        PIPEWIRE[PipeWire]
    end

    subgraph "Observability"
        AUDIT[JSONL Audit Log]
        HISTORY[AES-256-GCM<br/>Action History]
    end

    AI --> MCP
    MCP --> STDIO
    STDIO --> SANITIZE
    SANITIZE --> ARGC
    ARGC --> PATHS
    PATHS --> CONSENT
    CONSENT --> RMCP
    RMCP --> TOOLS
    TOOLS --> MOUSE
    TOOLS --> KB
    TOOLS --> VISION
    TOOLS --> AUTO
    TOOLS --> ADMIN
    TOOLS --> CLIP
    MOUSE --> PIN
    KB --> PIN
    VISION --> PCAP
    VISION --> PUIA
    VISION --> PVIS
    AUTO --> PIN
    AUTO --> PBRW
    ADMIN --> PWIN
    CLIP --> PCLIP
    PCAP --> WLR
    PCAP --> PORTAL
    PIN --> WLR
    PIN --> UIN
    PIN --> PORTAL
    PUIA --> ATSPI
    PWIN --> HYPR
    PWIN --> SWAY
    PVIS --> ORT
    VISION --> POVL
    POVL --> WLR
    PCLIP --> WLC
    WLR --> WAYLAND
    PORTAL --> DBUS
    PORTAL --> PIPEWIRE
    ATSPI --> DBUS
    HYPR --> COMPOSITOR
    SWAY --> COMPOSITOR
    WAYLAND --> COMPOSITOR
    COMPOSITOR --> PIPEWIRE
    WLC --> WAYLAND
    RMCP --> AUDIT
    RMCP --> HISTORY
```

## Component Architecture

### 1. Transport Layer (rmcp)

ultranix-mcp uses **`rmcp`**, the official Model Context Protocol Rust SDK
(`modelcontextprotocol/rust-sdk`) - an upgrade over ultrawin's `mcp-sdk-rs` plus
hand-rolled `lsp_transport.rs`. rmcp provides first-class transports, generated
JSON-RPC framing, and upstream tracking of the MCP specification.

| Transport | Endpoint | Auth | Use case |
| --------- | -------- | ---- | -------- |
| **stdio**| stdin/stdout JSON-RPC | Not applicable (inherits the spawning client's trust boundary) | Claude Desktop / Claude Code / local agent launchers |

There is no HTTP listener, no bind address, and no health endpoints: the MCP
client spawns the binary and drives it over stdin/stdout.

### 2. Security Layer

```mermaid
graph LR
    REQ[stdio Request] --> SAN[Input Sanitization]
    SAN --> WL{Arg constraints /<br/>Path whitelist}
    WL -->|Rejected| DENY[JSON-RPC error<br/>-32003/-32004 + audit event]
    WL -->|Allowed| CONS{Destructive tool?<br/>consent token valid?}
    CONS -->|No token| CHAL[-32015 ConsentRequired<br/>challenge token]
    CONS -->|Allowed / not gated| EXEC[Execute Tool]
    EXEC --> AUDIT[JSONL audit +<br/>AES-256-GCM history]
```

**Components (all under `src/security/`):**

- **Input sanitization**- shell-metacharacter stripping, control-character removal,
  length caps on all string arguments before they reach a tool handler.
- **Arg-constrained exec**- `system_command` may only invoke
  `grim`, `slurp`, `hyprctl`, each restricted to
  a per-binary set of sanctioned subcommands/flags (e.g. `hyprctl` is limited
  to `clients`, `activewindow`, `monitors`, `workspaces`, and
  `dispatch focuswindow|movewindow|resizewindow|workspace|movetoworkspace`;
  `dispatch exec`/`exec-once` are denied). `wl-copy`, `wl-paste`, `kdotool`,
  and `riverctl` sit in the startup pin set as provider-internal helpers
  (clipboard providers + the shipped `KdotoolWindow` KDE rung + the river
  window rung) but have **no**`validate_command` arm - `system_command`
  cannot invoke them.
  Binaries are pinned to absolute paths
  resolved once at startup. `busctl`/`gdbus` are not permitted - D-Bus work
  is in-process via `zbus`.
- **Path whitelist**- file paths must resolve beneath `$XDG_RUNTIME_DIR`,
  `/tmp`, or `~/.ultranix-mcp/**` after symlink/canonicalization checks.
  `$HOME` at large is *not* an allowed root.
- **Consent gate**- destructive tools (`system_command`, `replay_action`,
  `clear_action_history`, `window_control{action:"close"}`,
  `clipboard_set`, `clipboard_clear`) return `-32015
  ConsentRequired` with a single-use, 60-second, CSPRNG-generated challenge
  token bound to the caller (stdio session id), the tool
  name, and `args_hash`; the retried call must carry `consent_token`, and a
  `replay_action` never inherits the original call's consent. Plugin steps
  re-enter the gate - consent for `plugin_run` itself does not authorize a
  destructive step.
  `--allow-destructive` bypasses the gate (operator opt-out; still audited).
- **Audit & history**- every tool call emits a JSONL audit record to
  `~/.ultranix-mcp/logs/audit.jsonl` (fields: timestamp, caller, tool,
  `args_hash` - never raw arguments - `prev_hash` chain for tamper evidence,
  outcome, duration; 30-day rotation by default) and an AES-256-GCM-encrypted
  entry to `~/.ultranix-mcp/history.json` (key material from
  `ULTRANIX_MCP_HISTORY_SECRET` or a generated per-install secret; the dev
  fallback warns loudly).

### 3. Tool Execution Layer

**40 snake_case tools in 6 categories**(plus plugin-exposed dynamic tools
advertised at runtime), gated by `--category=` at startup to
control token cost of `tools/list` for context-sensitive agents
([TOOLS.md](TOOLS.md) is the canonical tool catalog):

| Category | Tools | Primary providers |
| -------- | ----- | ----------------- |
| **mouse**(7) | `mouse_click`, `mouse_double_click`, `mouse_move`, `mouse_get_position`, `mouse_scroll`, `mouse_drag`, `mouse_button_control` | `InputProvider` |
| **keyboard**(2) | `type_text`, `key_control` | `InputProvider` |
| **vision**(14) | `screenshot`, `screen_info`, `screen_highlight`, `color_at`, `set_spatial_focus`, `get_ui_tree`, `get_focused_element`, `find_element`, `invoke_element`, `find_text_on_screen`, `find_icon`, `wait_for_ui_element`, `screen_record`, `screen_stream` | `CaptureProvider`, `UIAutomationProvider`, `VisionProvider` |
| **automation**(3) | `sleep`, `mouse_move_path`, `system_command` | `InputProvider`, security layer |
| **admin**(9) | `window_control`, `get_windows`, `get_active_window`, `get_action_history`, `replay_action`, `clear_action_history`, `plugin_list`, `plugin_run`, `plugin_reload` | `WindowProvider`, plugin manifest store |
| **clipboard**(3) | `clipboard_get`, `clipboard_set`, `clipboard_clear` | `ClipboardProvider` | Every tool handler follows the same pipeline: schema validation -> sanitization ->
provider dispatch -> structured `CallToolResult` -> audit/history emission.
A tool whose required provider is `None` returns a structured *capability
unavailable* error - never a panic and never an opaque transport failure.

Since v1.4.0 the catalog is not the whole listing: plugin manifests with a
`tool` section register **plugin-exposed dynamic tools**- first-class
`tools/list` entries with generated `inputSchema`s that dispatch through
`plugin_run`'s secured pipeline (dual policy: the tool's own name *and*
`plugin_run` must be allowed; `admin` category; per-step consent/audit/
history). The registry rescans the manifest dir per request, so no
`tools/list_changed` notification exists - clients re-list after
`plugin_reload` (see TOOLS.md §Plugin-exposed tools).

### 4. Provider Abstraction Layer

The core design inheritance from ultrawin: **all OS coupling lives behind seven
async traits**, injected as `Option<Arc<dyn Trait>>` at server construction.

| Trait | Responsibility | Implementations (priority order - summary; the canonical fallback-chain table is in §5) |
| ----- | -------------- | -------------------------------- |
| `CaptureProvider` | Frame capture, region capture, output geometry, bounded frame sequences (`screen_record`) | `WlrCapture` -> `GrimCapture` -> `PortalCapture` |
| `InputProvider` | Pointer motion/buttons/scroll, keyboard text & key events | `WlrInput` -> `PortalInput` |
| `UIAutomationProvider` | UI tree, focused element, element lookup (multi-match via `find_elements`), AT-SPI action invocation (`invoke_element`); element queries reuse a 300 ms `TreeScan` cache (§6) | `AtspiUi` -> `None` (vision-only fallback) |
| `WindowProvider` | Window list/focus/move/resize, active window | `HyprctlWindow` (Hyprland), `SwayWindow` (`sway-ipc`, sway), `WayfireWindow` (`wayfire-ipc`, Wayfire), `RiverWindow` (`riverctl` + foreign-toplevel composite, river), `WlrToplevelWindow` (`zwlr_foreign_toplevel_manager_v1` - shared wlroots fallback rung behind every compositor-specific provider, and the sole rung on unknown wlroots sessions), `GnomeShellWindow` (`gnome-shell`, GNOME Window Calls extension); `KdotoolWindow` (`kdotool`, KDE) |
| `VisionProvider` | OCR (`recognize_text`), zero-shot icon finding (`locate_icon`) | `OnnxVision` (ort: CPU EP; OpenVINO/CUDA/ROCm behind `vision-openvino`/`vision-cuda`/`vision-rocm` cargo features) |
| `OverlayProvider` | Translucent highlight overlay (`screen_highlight`) | `Overlay` (`zwlr_layer_shell_v1`, Wayland-only) -> `None` on headless |
| `ClipboardProvider` | Text-first clipboard get/set/clear, MIME enumeration | `WlClipboard` (`wl-copy`/`wl-paste`, Wayland) -> `None` | **Dependency injection**mirrors ultrawin's `build_server` signature: `main.rs`
probes each backend, wraps successes in `Some(Arc::new(..) as Arc<dyn Trait>)`,
logs failures, and passes `None` through - so the server boots on *any* Linux
session and degrades per-capability rather than failing to start. All traits are
`Send + Sync`, object-safe, and mockable for hermetic unit tests.

### 5. Backend Detection & Fallback

Backend selection happens **once at startup**in `src/backend/detect.rs`, driven
by environment probing - `XDG_CURRENT_DESKTOP` plus compositor-specific variables
(`HYPRLAND_INSTANCE_SIGNATURE`, `SWAYSOCK`, `WAYFIRE_SOCKET`,
`KDE_SESSION_VERSION`, `WAYLAND_DISPLAY`, `DISPLAY`, `XDG_SESSION_TYPE`)
- and protocol-availability checks on the live Wayland connection.
`SessionKind` resolves to `Hyprland`, `Sway`, `Wayfire`, `River`, `Kde`,
`Gnome`, or `Other` (signature-first detection), and `SessionType` to
`Wayland`, or `Headless` (tty/ssh/container - no display vars; all
provider ladders resolve to `None`, fail-closed - see
[HEADLESS.md](HEADLESS.md)); the wlroots family
(Hyprland/sway/Wayfire/river) shares the `wlr-*` rungs, while KDE and GNOME
Wayland sessions route capture/input through the portal backends they
actually implement (wlr probing can never succeed there) and keep honest
empty window/overlay ladders where no IPC exists.

```mermaid
flowchart TD
    START[Startup probe] --> ENV{Read env:<br/>XDG_CURRENT_DESKTOP<br/>HYPRLAND_INSTANCE_SIGNATURE<br/>SWAYSOCK - WAYFIRE_SOCKET<br/>KDE_SESSION_VERSION - XDG_SESSION_TYPE}
    ENV -->|wlroots family<br/>Hyprland/sway/Wayfire/river| WLR{wlroots protocols<br/>available?}
    ENV -->|KDE / GNOME / Other Wayland| PORTAL_Q{Portal backend<br/>responding on D-Bus?}
    WLR -->|wlr-screencopy| CAP_OK[CaptureProvider = WlrCapture]
    WLR -->|virtual-pointer +<br/>virtual-keyboard| IN_OK[InputProvider = WlrInput]
    WLR -->|protocol missing| PORTAL_Q
    PORTAL_Q -->|Screenshot iface| CAP_P[CaptureProvider = PortalCapture<br/>Screenshot path]
    PORTAL_Q -->|RemoteDesktop only| CAP_PW[PortalCapture PipeWire path<br/>OpenPipeWireRemote -> pw stream]
    PORTAL_Q -->|RemoteDesktop iface| IN_P[InputProvider = PortalInput]
    PORTAL_Q -->|no response| CAP_X[CaptureProvider = None]
    HYPR_Q{hyprctl socket<br/>exists?} -->|yes| WIN_OK[WindowProvider = HyprctlWindow]
    HYPR_Q -->|no| WIN_NONE[WindowProvider = None<br/>no window IPC fallback on Hyprland]
    LYRS_Q{zwlr_layer_shell_v1<br/>advertised?} -->|yes| OVL_OK[OverlayProvider = Overlay]
    LYRS_Q -->|no| OVL_NONE[None - screen_highlight<br/>returns ProviderUnavailable]
    ATSPI_Q{AT-SPI2 bus<br/>live?} -->|yes| UIA_OK[UIAutomationProvider = AtspiUi]
    ATSPI_Q -->|no| UIA_NONE[None - vision-only<br/>element finding]
    ENV --> HYPR_Q
    HYPR_Q --> ATSPI_Q
    ATSPI_Q --> LYRS_Q
    LYRS_Q --> DONE[Registry:<br/>Option<Arc<dyn Trait>> per provider]
    CAP_OK --> DONE
    CAP_P --> DONE
    CAP_PW --> DONE
    CAP_X --> DONE
    IN_OK --> DONE
    IN_P --> DONE
    WIN_OK --> DONE
    WIN_NONE --> DONE
    OVL_OK --> DONE
    OVL_NONE --> DONE
    UIA_NONE --> DONE
```

**Per-provider fallback chains**(evaluated in order; first success wins).
*This table is the canonical normative source for fallback ordering* - other
documents (including §4 above and TOOLS.md) summarize or reference it rather
than restating it:

| Provider | Chain (as shipped at v1.4.0; `WlrToplevel` rung added after) |
| -------- | ----- |
| Capture | Wayland: `wlr-screencopy-unstable-v1` (in-process) -> `grim`/`slurp` -> XDG Portal `Screenshot` (zbus; `RemoteDesktop`+PipeWire stream when only `RemoteDesktop` is advertised and the `pipewire` feature is enabled) -> `None` |
| Input | Wayland: `zwlr_virtual_pointer_v1` + `virtual-keyboard-unstable-v1` (no root on Hyprland) -> Portal `RemoteDesktop` -> `None` |
| Window | Hyprland: `hyprctl` IPC socket -> `wlr-toplevel` (`WlrToplevelWindow`, shared wlroots rung) -> `None`. Sway: `sway-ipc` on `$SWAYSOCK` (`SwayWindow`) -> `wlr-toplevel` -> `None`. Wayfire: `wayfire-ipc` on `$WAYFIRE_SOCKET` (`WayfireWindow`, `ipc`/`ipc-rules` plugins) -> `wlr-toplevel` -> `None`. river: `riverctl` (`RiverWindow` composite - enumeration and per-window `focus`/`close`/`min`/`max`/`fullscreen` delegate to foreign-toplevel internally; `riverctl` keeps focused-view `close` and relative `dx,dy`/`dw,dh` geometry) -> `wlr-toplevel` -> `None`. Other Wayland (niri, labwc, ...): `wlr-toplevel` -> `None`. KDE-Wayland: `kdotool` (`KdotoolWindow`, gated on the KDE session marker + pinned binary) -> `None`. GNOME-Wayland: `gnome-shell` (`GnomeShellWindow`, Window Calls extension on session D-Bus - drops out without it) -> `None` |
| Overlay | `zwlr_layer_shell_v1` (`Overlay`, Wayland-only) -> `None` |
| UI Automation | AT-SPI2 via `atspi` crate -> `None` |
| Vision | `ort` ONNX: CPU EP -> OpenVINO/CUDA/ROCm EPs behind `vision-openvino`/`vision-cuda`/`vision-rocm` features (`ort/load-dynamic` + `ORT_DYLIB_PATH`) -> `None` |
| Clipboard | Wayland: `wl-copy`/`wl-paste` (`WlClipboard`, needs `WAYLAND_DISPLAY` + pinned helpers) -> `None` | The PipeWire path is also live: when a portal
backend advertises `RemoteDesktop` but not `Screenshot`, `PortalCapture`
opens the granted PipeWire fd (`OpenPipeWireRemote`) and pulls one video
buffer (BGRx/BGRA/RGBx/RGBA, 5 s bounded grab, session always closed).

**hyprctl IPC:**`WindowProvider` speaks JSON over the Unix socket at
`$XDG_RUNTIME_DIR/hypr/$HYPRLAND_INSTANCE_SIGNATURE/.socket.sock` (the same wire
protocol as `hyprctl -j`), avoiding process spawn on the hot path; the
arg-constrained `hyprctl` binary remains the fallback for
`system_command`-driven window ops.

**sway IPC (shipped at v1.2.0):**`SwayWindow` speaks sway's i3-flavoured
binary wire protocol over `$SWAYSOCK` - `GET_TREE` for
list/active/geometry, `RUN_COMMAND` scoped to `[con_id=N]` criteria with a
closed command set (`focus`, `kill`, `move scratchpad`,
`move absolute position`, `resize set|grow|shrink`; `exec` is unreachable).
`minimize` honestly maps to the scratchpad and move/resize are
floating-window ops (no-op on tiled nodes). Backend name `"sway-ipc"`.

**Wayfire IPC (shipped at v1.4.0):**`WayfireWindow` speaks Wayfire's
`ipc`/`ipc-rules` plugin protocol over `$WAYFIRE_SOCKET` - length-prefixed
JSON (4-byte LE length + UTF-8 payload): `window-rules/list-views` for
list/geometry, `window-rules/get-focused-view` for the active window,
`view-info`/`focus-view`/`close-view`/`configure-view` for dispatch, and
`wm-actions/set-minimized` for minimize (honest `error` reply on builds
without `wm-actions`). Short-lived connection per request, bounded read -
the `sway_window.rs` shape. Only `toplevel` views are listed; `floating`
reports `None` (Wayfire has no floating class - `tiled-edges` is a snap
bitmask). Backend name `"wayfire-ipc"`.

**riverctl + foreign-toplevel (river composite):**`RiverWindow` pairs
the pinned `riverctl` subprocess with `zwlr_foreign_toplevel_manager_v1`
- river exposes **no window-list IPC**, but as a wlroots compositor it
advertises the toplevel protocol. Enumeration (`list_windows`,
`active_window`) and per-window verbs (`focus`, `close` on
`wlr-toplevel-N` ids, `minimize`/`maximize`/`fullscreen` and the un-
variants) delegate to the shared `WlrToplevelWindow` machinery when the
protocol probes; `riverctl` keeps the geometry rung - `close` on the
focused view, relative `move <dir> <delta>` and `resize <axis> <delta>`
(deltas clamped ±8192, floating-view ops - no-op on tiled focus).
Absolute `x,y`/`w,h` still have no riverctl form and error honestly, as
does every verb when the protocol is absent. At the tool surface,
`window_control` reaches the focused view through `window:"focused"` or
an omitted selector (`RiverWindow::focused_view_selector()`), indexed
windows through their `wlr-toplevel-N` id - with the expected
title/app-id re-checked against a fresh enumeration before dispatch so
index drift cannot retarget - and `move`/`resize` accept relative
`dx,dy`/`dw,dh` params. `riverctl` is a provider-internal pin with no
`validate_command` arm - `system_command` cannot invoke it. Backend name
`"riverctl"`.

**GNOME Window Calls (shipped at v1.4.0):**`GnomeShellWindow` talks to
the community "Window Calls" GNOME Shell extension over session D-Bus
(`zbus`) - `org.gnome.Shell` `/org/gnome/Shell/Extensions/Windows`
(`List`, `Activate`, `Close`, `Minimize`, `Move`, `Resize`,
`MoveResize`, `MoveToWorkspace`). Requires the extension installed and
enabled (EGO 4724); without it the rung fails detection and GNOME keeps
`ProviderUnavailable`. `org.gnome.Shell.Eval` is deliberately unused -
it is an arbitrary-JS primitive and a security hazard.
`floating`/`fullscreen` report `None` (not in the `List()` payload).
Backend name `"gnome-shell"`.

**Clipboard helpers (shipped at v1.2.0):**`WlClipboard` spawns the pinned
`wl-copy`/`wl-paste` binaries (payload over stdin, never argv; bounded
execution, scrubbed environment). Reads are text-first - binary MIME
payloads never cross the provider boundary.

### 6. Caching & History

```mermaid
graph LR
    TOOL[Tool Execution] --> CACHE{Cacheable?}
    CACHE -->|OCR/icon results| OCRCACHE[OCR Cache<br/>10s TTL, in-memory]
    CACHE -->|All calls| HISTORY[Action History]
    OCRCACHE --> MEM[DashMap<br/>blake3-keyed: ocr/frame - icon/frame/desc]
    HISTORY --> ENC[AES-256-GCM UNXHIST2 frames<br/>~/.ultranix-mcp/history.json]
    HISTORY --> AUDITL[JSONL audit<br/>~/.ultranix-mcp/logs/audit.jsonl]
    MODELS[ONNX models<br/>~/.ultranix-mcp/models/] -.->|lazy load<br/>once per session| PVIS2[VisionProvider]
```

**Components:**

- **OCR cache**- shipped at v1.1.0 (`onnx_vision.rs`): a `DashMap` of
  detection results keyed by blake3 hash - `ocr:{frame_hash}` for
  `find_text_on_screen` (the region is folded into the captured frame bytes)
  and `icon:{frame_hash}:{description}` for `find_icon`. Entries live 10 s,
  the map is capped at 64 entries with oldest-first eviction.
- **Action history**- every tool call appended to
  `~/.ultranix-mcp/history.json`, AES-256-GCM encrypted at rest (key material from
  `ULTRANIX_MCP_HISTORY_SECRET` or a generated per-install secret under
  `~/.ultranix-mcp/`, mode 0700); powers `get_action_history` and `replay_action`.
  v1.2.0 replaced the whole-file format with the **v2 framed append log**:
  an 8-byte `UNXHIST2` magic header plus one AES-256-GCM-sealed frame per
  record, so `record()` appends in O(1) instead of re-encrypting and
  rewriting the entire blob. Full rewrites now happen only for FIFO-cap
  eviction and the automatic v1->v2 migration (a v1 file is detected by the
  absent magic, read normally, and rewritten on the next append).
  Encryption, redaction, and cap semantics are unchanged.
  Blocking store work (history appends/`clear()` and audit appends) runs on
  `spawn_blocking`, off the async executor.
- **AT-SPI element-scan cache**- shipped at v1.2.0 (`atspi.rs`):
  `find_element`/`find_elements`/`invoke_element`/`wait_for_ui_element`
  evaluate their query against a cached whole-desktop `TreeScan` with a
  300 ms TTL (measured from scan completion) instead of re-walking the
  D-Bus tree per call - `wait_for_ui_element`'s 250 ms polls now share one
  scan per TTL window rather than rescanning every poll. Staleness is
  bounded by TTL + one poll interval + scan time (~550 ms + scan);
  `path:/i/j` index queries bypass the cache since direct navigation is
  cheaper and stays exact.
- **Model cache**- ONNX weights (OCR + OWL-ViT) under
  `~/.ultranix-mcp/models/`, downloaded on first vision call, pinned by SHA-256.
- **Spatial-focus state**- `set_spatial_focus` stores a process-global
  `RwLock<Option<Rect>>` (no session handle exists in the dispatch layer, so
  the rect is shared process-wide) that scopes `screenshot`,
  `find_text_on_screen`, and `find_icon`; it is never persisted.

### 7. Observability

```mermaid
graph TB
    EXEC[Tool Execution] --> LOG[Audit Logger]
    EXEC --> HISTORY[Action History]
    EXEC --> ERR[Error Pipeline]

    LOG --> TRACING[tracing +<br/>tracing-subscriber]
    HISTORY --> JSON[~/.ultranix-mcp/<br/>history.json - AES-256-GCM]

    TRACING --> DISK[~/.ultranix-mcp/logs/*.jsonl]
```

## Data Flow

### Typical Request Flow (`find_element` -> click)

```mermaid
sequenceDiagram
    participant AI as AI Agent
    participant MCP as MCP Client
    participant T as stdio Transport
    participant SEC as Security Layer
    participant RM as rmcp Server
    participant P as Provider (dyn Trait)
    participant OS as Hyprland / AT-SPI2 / Portal

    AI->>MCP: "Click the Save button"
    MCP->>T: tools/call find_element {query: "Save"}
    T->>SEC: sanitize -> arg/path whitelist -> consent
    SEC-->>T:  admitted
    T->>RM: CallToolRequest
    RM->>P: UIAutomationProvider::find_element("Save")
    P->>OS: AT-SPI2 tree query (D-Bus)
    OS-->>P: matches {name, role, states, bounds}
    P-->>RM: Vec<ElementMatch>
    RM->>SEC: audit + AES-256-GCM history
    RM-->>T: CallToolResult {found, count, matches[]}
    T-->>MCP: MCP response
    MCP-->>AI: coordinates
    AI->>MCP: tools/call mouse_click {x, y, button: "left"}
    MCP->>T: request -> security pipeline -> rmcp
    T->>RM: CallToolRequest
    RM->>P: InputProvider::mouse_click(x, y, "left")
    P->>OS: zwlr_virtual_pointer_v1 button event
    OS-->>P: dispatched (<10ms)
    P-->>RM: Ok(())
    RM->>SEC: audit + history
    RM-->>MCP: CallToolResult -> AI
```

### Degraded-path flow (non-wlroots session)

```mermaid
sequenceDiagram
    participant RM as rmcp Server
    participant P as Provider registry
    participant PO as Portal (zbus)

    RM->>P: InputProvider request
    Note over P: WlrInput = None<br/>(protocols absent)
    P->>PO: org.freedesktop.portal.RemoteDesktop
    PO-->>P: Ok - dispatched
    P-->>RM: result
    RM->>P: CaptureProvider request
    P->>PO: org.freedesktop.portal.Screenshot
    PO-->>P: PNG via F-D return
    P-->>RM: frame (slower path, ~300-800ms)
```

## Technology Stack

| Layer | Technology | Version / Notes |
| ----- | ---------- | --------------- |
| **Language**| Rust | 2024 edition, toolchain 1.98.1 (verified) |
| **Runtime**| tokio | 1.x, `full` features |
| **MCP SDK**| `rmcp` (`modelcontextprotocol/rust-sdk`) | official; stdio transport |
| **Wayland protocols**| `wayland-client` + `wayland-protocols-wlr` | wlr-screencopy-unstable-v1, zwlr_virtual_pointer_v1, virtual-keyboard-unstable-v1 |
| **D-Bus**| `zbus` | XDG Desktop Portal (Screenshot, RemoteDesktop) |
| **Accessibility**| `atspi` | AT-SPI2 client |
| **Compositor IPC**| Unix socket JSON (hyprctl wire protocol); sway i3-flavoured binary IPC | `$XDG_RUNTIME_DIR/hypr/$HYPRLAND_INSTANCE_SIGNATURE/.socket.sock`; `$SWAYSOCK` |
| **Clipboard helpers**| `wl-copy`/`wl-paste` (wl-clipboard) | pinned at startup; stdin payload, scrubbed env, bounded exec |
| **ML inference**| `ort` (ONNX Runtime) | EPs: CPU -> OpenVINO -> CUDA -> ROCm; OCR + OWL-ViT |
| **Crypto**| `aes-gcm` | AES-256-GCM history encryption |
| **Serialization**| `serde` / `serde_json` | schemas, history, audit |
| **Logging**| `tracing` + `tracing-subscriber` | JSONL to `~/.ultranix-mcp/logs/` |
| **Errors**| `anyhow` + `thiserror` | provider internals / tool surfaces |
| **Testing**| `cargo test` + `tokio::test` + golden MCP fixtures | see TESTING_STRATEGY.md | ## Security Architecture

### Defense in Depth

```mermaid
graph TD
    INPUT[stdio Request] --> L1[Layer 1: Input Sanitization]
    L1 --> L2[Layer 2: Arg-Constrained Exec<br/>grim - slurp - hyprctl*]
    L2 --> L3[Layer 3: Path Whitelist<br/>$XDG_RUNTIME_DIR - /tmp - ~/.ultranix-mcp/**]
    L3 --> L4[Layer 4: Consent Gate<br/>destructive tools - -32015 challenge<br/>session-bound token]
    L4 --> EXEC[Safe Execution<br/>via provider traits]
    EXEC --> L5[Layer 5: AES-256-GCM<br/>History Encryption]
    L5 --> L6[Layer 6: JSONL Audit Log<br/>caller - args_hash - prev_hash]
```

**Layer notes:**

1. **Sanitization**- applied to every tool call because arguments still reach
   `system_command` and filesystem paths.
2. **Arg-constrained exec**- six binaries, each restricted to a per-binary set
   of sanctioned subcommands/flags; exec-capable `hyprctl` dispatchers
   (`exec`, `exec-once`) denied; absolute binary paths pinned at startup; no
   shell interpolation (`Command::new` + arg vector, never `sh -c`).
3. **Path whitelist**- canonicalization before comparison; symlink escapes
   rejected; roots limited to `$XDG_RUNTIME_DIR`, `/tmp`, `~/.ultranix-mcp/**`.
4. **Consent gate**- destructive tools require a single-use, 60-second,
   CSPRNG-generated `consent_token` bound to `{session id, tool, args_hash}`;
   `--allow-destructive` is the operator bypass.
5. **History encryption**- AES-256-GCM; key material derived per-install under
   `~/.ultranix-mcp/` (mode 0700).
6. **Audit**- append-only JSONL with timestamp, caller, tool, `args_hash`
   (never raw arguments), `prev_hash` chain, outcome, duration; 30-day
   rotation by default.

### Threat Model

| Threat | Mitigation |
| ------ | ---------- |
| Command injection via `system_command` | 6-binary arg-constrained set (exec-capable subcommands denied), arg-vector exec (no shell), absolute-path pinning, sanitization, consent gate |
| Directory traversal | Path whitelist (`$XDG_RUNTIME_DIR`, `/tmp`, `~/.ultranix-mcp/**`) + canonicalize-then-compare + symlink rejection |
| Destructive-action abuse | Consent gate (`-32015` challenge, single-use 60s CSPRNG tokens bound to session + `args_hash`; replay never inherits consent) + tamper-evident audit (`prev_hash` chain) |
| Plugin macro abuse | Manifests are declarative JSON (no code exec); strict name/version/param/step validation; steps limited to real catalog tools with `plugin_*` rejected (no recursion); every step re-enters the secured dispatch - per-step consent challenge, audit, history |
| Clipboard data abuse | Text-first contract (binary MIME never crosses the provider); 1 MiB write cap; payload over stdin not argv; `clipboard_set`/`clipboard_clear` consent-gated; helpers pinned + env-scrubbed |
| History disclosure at rest | AES-256-GCM on `history.json` (UNXHIST2 framed records), dir mode 0700 |
| Data exfiltration | JSONL audit trail of every call |
| Resource exhaustion (OCR/vision) | Spatial-focus caps + model load once |
| Session hijack of portal prompts | Portal calls carry `org.freedesktop.portal` session tokens; failures degrade to `None`, never escalate privileges |
| Malicious schema payloads | rmcp-generated schema validation; fuzzing of `tools/call` params (see TESTING_STRATEGY.md) | ## Deployment Architecture

### Primary: client-spawned stdio process

Desktop automation requires a **seat**- a live Wayland session, a D-Bus session
bus, `$XDG_RUNTIME_DIR`, and access to the compositor socket. There is no
daemon: the MCP client spawns `ultranix-mcp` and inherits that session
environment. Configure the client with the binary path (and optional
`--category` flags); diagnostics go to stderr, JSON-RPC to stdout.

Secrets are supplied through the client's environment, e.g.
`ULTRANIX_MCP_HISTORY_SECRET` and `ULTRANIX_MCP_AUDIT_SECRET`.

### Container deployment (limited, documented)

```mermaid
graph TB
    subgraph "Container - degraded mode"
        APP[ultranix-mcp]
        NOTE["No seat: CaptureProvider = portal-or-None<br/>InputProvider = portal-or-None<br/>WindowProvider = None"]
    end
    subgraph "Host bindings required"
        RUNTIME[$XDG_RUNTIME_DIR bind-mount]
        DBUSSOCK[session D-Bus socket]
    end
    RUNTIME --> APP
    DBUSSOCK --> APP
```

Container operation is supported for **headless tooling and CI smoke tests only**;
it requires bind-mounting `$XDG_RUNTIME_DIR` (compositor socket) and the session
bus, plus matching UID. Even then, wlroots-native paths are
unavailable - expect portal/`None` providers and reduced tool coverage. This is a
documented limitation, not a supported production topology: desktop automation is
inherently single-seat. Since v1.4.0 the root `Dockerfile` +
`.github/workflows/oci.yml` publish `ghcr.io/jxoesneon/ultranix-mcp` on `v*`
tags for this topology, and [HEADLESS.md](HEADLESS.md) documents the
`SessionType::Headless` fail-closed behaviour versus running against a
headless compositor (cage/weston) where the full ladders resolve.

## Scalability Considerations

### Hard limits

- **Single GUI session.**The server automates one compositor session; there is no
  horizontal scaling dimension. One process = one seat = one set of providers.
- **Stateful.**Action history, the process-global spatial-focus rect, and
  the OCR result cache are per-instance.
- **Vision throughput.**ONNX inference is CPU-bound by default; concurrent
  `find_icon` calls are serialized on the `ort` session.

### Sensible scaling patterns

| Pattern | Description |
| ------- | ----------- |
| **Vertical**| More cores -> faster OWL-ViT/OCR; RAM for model cache (~600MB resident) |
| **Multi-seat hosts**| One ultranix-mcp per logged-in user session, isolated by `$XDG_RUNTIME_DIR` |
| **Federation**| Fleet of Linux desktops, each running the server; an orchestrating agent routes `tools/call` by host |
| **Nested compositor dev**| cage/weston headless instances give parallel, disposable sessions for CI (see TESTING_STRATEGY.md) | ## Performance Characteristics

Targets for the verified environment (CachyOS, Hyprland, PipeWire,
xdg-desktop-portal-hyprland, AT-SPI2 live, Rust 1.98.1):

| Operation | Target | Backend | Notes |
| --------- | ------ | ------- | ----- |
| `mouse_click` dispatch | **<10ms**| zwlr_virtual_pointer_v1 | protocol round-trip only |
| `type_text` (100 chars) | <50ms | virtual-keyboard-unstable-v1 | batched key events |
| `screenshot` (full output) | **<50ms**| wlr-screencopy-unstable-v1 | in-process shm copy |
| `screenshot` (portal path) | <800ms | XDG Portal Screenshot | includes portal round-trip |
| `color_at` | <60ms | 1×1 screencopy + PNG decode | one capture, centre-pixel sample |
| `get_ui_tree` | **<500ms**| AT-SPI2 | full recursive snapshot; child proxies built in parallel (`join_all`) |
| `get_focused_element` | <100ms | AT-SPI2 | per-app active-window scan, parallel across apps (`join_all`) |
| `find_element` | <500ms | AT-SPI2 | cached `TreeScan` (300 ms TTL) + match; returns up to 10 matches (`find_elements`) |
| `wait_for_ui_element` | poll-bounded | AT-SPI2 | 250 ms polls share the cached scan per TTL window - no per-poll tree walk |
| `screen_record` | duration-bounded | active `CaptureProvider` | ≤600 frames / ≤512 MiB; `rec-<ulid>` dir + `manifest.json` |
| `screen_stream` | rolling-window | active `CaptureProvider` | `fps` 1-10; ≤1800 frames / ≤512 MiB rolling (oldest evicted); `stream-<ulid>` dir + `manifest.json`; one active stream server-wide |
| `find_text_on_screen` (cached) | <1ms | OCR cache (10s TTL, blake3-keyed) | memoized `Detection`s; hit requires identical frame bytes |
| `find_text_on_screen` (uncached) | **<2s**| ort CPU EP | OpenVINO/CUDA reduce further |
| `find_icon` (OWL-ViT) | <2s | ort, EP-dependent | zero-shot, no retraining |
| `get_windows` | <30ms | hyprctl IPC socket | JSON parse of `clients` |

## Extension Points

### Adding a new tool

```rust
// In the rmcp tool router - schema, dispatch, and audit are automatic.
#[tool(description = "Describe for the AI agent")]
async fn my_custom_tool(&self, args: MyCustomArgs) -> Result<CallToolResult, ErrorData> {
    // 1. args arrive schema-validated (serde + rmcp macro)
    // 2. sanitize string fields via security::sanitize
    // 3. dispatch to a provider: self.providers.input.mouse_move(..)
    // 4. history + audit emitted by the shared post-dispatch hook
}
```

### Adding a new backend

Implement the trait, probe it in `src/backend/detect.rs`, and insert it into the
provider's fallback chain - no tool code changes:

```rust
struct MyWindowBackend; // e.g., a hypothetical new compositor IPC

#[async_trait]
impl WindowProvider for MyWindowBackend {
    async fn list_windows(&self) -> Result<Vec<WindowInfo>> { /* ... */ }
    async fn active_window(&self) -> Result<Option<WindowInfo>> { /* ... */ }
    // ...
}

// detect.rs - insert into the window ladder's candidate list.
// `KdotoolWindow` at src/providers/kdotool_window.rs (wired on the
// `WindowBackend::Kdotool` rung for KDE sessions) and `SwayWindow` at
// src/providers/sway_window.rs are the shipped examples of this
// pattern.
```

## Implementation Phases

| Phase | Scope | Exit criteria |
| ----- | ----- | ------------- |
| **0 - Scaffold + mocks**| Cargo workspace, rmcp stdio server skeleton, provider traits + mock providers (7 traits since the v1.2.0 `ClipboardProvider`), `tools/list`/`tools/call` golden | Server lists all tools with mocks (32 at v1.0.0; 39 at v1.2.0; 38 since v1.4.0); CI green |
| **1 - Hyprland I/O + security scaffolding**| wlr-screencopy capture, virtual-pointer/keyboard input, hyprctl WindowProvider; input sanitization, arg-constrained exec, path whitelist, audit skeleton, consent gate | Screenshot <50ms, click <10ms on real Hyprland; consent challenge on `system_command` |
| **2 - AT-SPI2**| `AtspiUi` provider: tree, focus, multi-match `find_element`, AT-SPI action invocation (`invoke_element`); `set_spatial_focus` shipped process-scoped; `screen_highlight` draws a real `zwlr_layer_shell_v1` overlay (the layer-shell `Overlay` backend landed at v1.1.0) | `get_ui_tree` <500ms on live session |
| **3 - Vision**| ort OCR + OWL-ViT, model cache, blake3-keyed OCR/icon result cache (v1.1.0) | `find_text_on_screen` <2s |
| **4 - Enterprise**| AES-256-GCM history, JSONL audit rotation, fail-closed TOML policy | Threat-model table fully enforced |
| **5 - Portability + packaging**| portal fallback chains (session-agnostic), PipeWire RemoteDesktop stream consumption (v1.1.0), packaging, `server.json` registry manifest | Boots and degrades cleanly on non-Hyprland Wayland | ## References

- [Model Context Protocol spec](https://modelcontextprotocol.io)
- [rmcp - official Rust SDK](https://github.com/modelcontextprotocol/rust-sdk)
- ultramac-mcp `docs/ARCHITECTURE.md` (sibling, macOS) and ultrawin-mcp `src/traits.rs` / `src/server.rs` / `EVOLUTION_PLAN.md` (sibling, Windows) - trait-provider lineage
- [wlr-screencopy-unstable-v1](https://wayland.app/protocols/wlr-screencopy-unstable-v1), [virtual-keyboard-unstable-v1](https://wayland.app/protocols/virtual-keyboard-unstable-v1), [wlr-virtual-pointer-unstable-v1](https://wayland.app/protocols/wlr-virtual-pointer-unstable-v1)
- [XDG Desktop Portal](https://flatpak.github.io/xdg-desktop-portal/) - Screenshot & RemoteDesktop
- [AT-SPI2 / atspi crate](https://docs.rs/atspi)
- [hyprctl IPC](https://wiki.hyprland.org/IPC/)
- [ort - ONNX Runtime for Rust](https://docs.rs/ort)
- ADRs: [0001](adr/0001-rust-and-rmcp.md) - [0002](adr/0002-wlr-native-input.md) - [0003](adr/0003-atspi2-accessibility.md) - [0004](adr/0004-backend-fallback-chain.md) - [0005](adr/0005-onnx-vision.md) - [0006](adr/0006-tool-naming-and-categories.md) - [0007](adr/0007-clipboard-and-compositor-breadth.md) - [0008](adr/0008-history-v2-framed-append.md) - [0009](adr/0009-plugin-tools.md) - [0010](adr/0010-policy-controls.md) - [0011](adr/0011-reach-wave.md) - [0012](adr/0012-shared-wlroots-toplevel-rung.md) - [0013](adr/0013-damage-driven-capture-sessions.md)
