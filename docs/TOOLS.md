# ultranix-mcp - Tool API Reference

Complete API specification for every tool exposed by **ultranix-mcp**, the
Rust MCP server for Linux desktop automation. This document describes the
shipped **v1.4.0 tool surface - 37 tools in 7 categories**: v1.2.0 grew the
catalog to 39, v1.3.0 left it unchanged while adding runtime controls
around it (the `--readonly`/`--allow-tools`/`--deny-tools` flags and the
`-32018`/`-32019` policy denials - see [Maturity Phases](#maturity-phases) and
[ADR 0010](adr/0010-policy-controls.md)), and v1.4.0 narrowed it as the
plugin tool-macro surface moved to a dedicated orchestration MCP. The
working tree adds five tools (`banner`, `mouse_glide`, `app_list`,
`app_launch`, `focus_window`) ported from the `steel-hand` reference
implementation, plus the `control` kill-switch tool; they are part of the
surface but not yet released.

- **Server**: `ultranix-mcp` (Rust 2024, tokio, `rmcp` SDK)
- **Transport**: stdio only - the MCP client spawns the process and owns its
  stdin/stdout. There is no listener or client credential.
- **Naming**: all tools are `snake_case`; category prefixes (`mouse_*`,
  `key_*`, `screen_*`, `get_*`) are part of the stable public contract
- **State directory**: `~/.ultranix-mcp/` - reserved for per-user runtime
  data (no models or plugin manifests are stored here; ONNX models ship in
  `/usr/share/` via the system package).

---

## Table of Contents

- [Provider Backends](#provider-backends)
- [Tool Summary](#tool-summary)
- [Conventions](#conventions)
  - [Request / Response Envelope](#request--response-envelope)
  - [Content Types](#content-types)
  - [Coordinate System](#coordinate-system)
  - [Spatial Focus](#spatial-focus)
  - [Focus Safety](#focus-safety)
  - [Capture Output Writes](#capture-output-writes)
  - [Error Model](#error-model)
- [Mouse Tools](#mouse-tools)
- [Keyboard Tools](#keyboard-tools)
- [Vision & Screen Tools](#vision--screen-tools)
- [Automation Tools](#automation-tools)
- [Apps Tools](#apps-tools)
- [Admin & Observability Tools](#admin--observability-tools)
- [Clipboard Tools](#clipboard-tools)
- [Maturity Phases](#maturity-phases)

---

## Provider Backends

Each tool is implemented by exactly one primary provider. Providers are
pluggable backends selected at startup; each lists its Wayland-first mechanism
and its fallback chain. The fallback chains below are a summary - the
canonical normative fallback-chain table lives in
[ARCHITECTURE.md 鎼?](ARCHITECTURE.md#5-backend-detection--fallback).

| Provider | Responsibility | Primary mechanism | Fallback chain |
| --- | --- | --- | --- |
| `CaptureProvider` | Screenshots, pixel reads | `wlr-screencopy` | `None` |
| `OverlayProvider` | Highlight overlays | `wlr-layer-shell` (`zwlr_layer_shell_v1`, `overlay` layer) | - (returns `ProviderUnavailable` when the compositor lacks layer-shell) |
| `InputProvider` | Pointer and keyboard injection | `wlr-virtual-pointer` + `virtual-keyboard` (zwlr_virtual_pointer_manager_v1 / virtual-keyboard-unstable-v1) | `None` |
| `UIAutomationProvider` | Accessibility tree, element search, AT-SPI action invocation | AT-SPI2 via the `atspi` crate over D-Bus | - (returns `ProviderUnavailable` when the AT-SPI bus is absent) |
| `WindowProvider` | Window enumeration and control | Hyprland IPC socket over `$XDG_RUNTIME_DIR/hypr/` | sway IPC over `$SWAYSOCK` (`SwayWindow`, `"sway-ipc"`); Wayfire `ipc`/`ipc-rules` over `$WAYFIRE_SOCKET` (`WayfireWindow`, `"wayfire-ipc"`); shared `zwlr_foreign_toplevel_manager_v1` (`WlrToplevelWindow`, `"wlr-toplevel"`) behind every wlroots rung and the sole rung on river and unknown wlroots sessions - river focused-view `close`/`move`/`resize` are intentionally unavailable without `riverctl`; GNOME "Window Calls" over D-Bus (`GnomeShellWindow`, `"gnome-shell"`, extension required); `kdotool` **library** (`KdotoolWindow`, `"kdotool"`) on Plasma 6 - active-window query only, no enumeration or dispatch; `None` elsewhere. No provider spawns a binary. |
| `VisionProvider` | OCR and open-vocabulary detection | ONNX Runtime (`ort`): text OCR model + OWL-ViT | - (tools fail closed with `ProviderUnavailable`) |
| `ClipboardProvider` | Clipboard read/write | `wl-clipboard-rs` in-process data-control (`ext-data-control-v1`/`wlr-data-control`, backend name `"wl-clipboard-rs"`) on Wayland | - |
| Server core | Timing, session state | tokio timers | - |

## Tool Summary

| Tool | Category | Backend | Phase |
| --- | --- | --- | --- |
| `mouse_click` | mouse | InputProvider | 1 |
| `mouse_double_click` | mouse | InputProvider | 1 |
| `mouse_move` | mouse | InputProvider | 1 |
| `mouse_get_position` | mouse | InputProvider + Hyprland IPC (`j/cursorpos`) | 1 |
| `mouse_scroll` | mouse | InputProvider | 1 |
| `mouse_drag` | mouse | InputProvider | 1 |
| `mouse_button_control` | mouse | InputProvider | 1 |
| `type_text` | keyboard | InputProvider | 1 |
| `key_control` | keyboard | InputProvider | 1 |
| `screenshot` | vision | CaptureProvider | 1 |
| `screen_info` | vision | CaptureProvider + WindowProvider | 1 |
| `screen_highlight` | vision | OverlayProvider | 2 |
| `banner` | vision | OverlayProvider | 2 |
| `color_at` | vision | CaptureProvider | 1 |
| `set_spatial_focus` | vision | Server core (session state) | 2 |
| `get_ui_tree` | vision | UIAutomationProvider | 2 |
| `get_focused_element` | vision | UIAutomationProvider | 2 |
| `find_element` | vision | UIAutomationProvider | 2 |
| `invoke_element` | vision | UIAutomationProvider | 2 |
| `find_text_on_screen` | vision | VisionProvider + CaptureProvider | 3 |
| `find_icon` | vision | VisionProvider + CaptureProvider | 3 |
| `wait_for_ui_element` | vision | UIAutomationProvider | 2 |
| `sleep` | automation | Server core | 1 |
| `mouse_move_path` | automation | InputProvider | 1 |
| `mouse_glide` | automation | InputProvider | 2 |
| `app_list` | apps | AppProvider | 2 |
| `app_launch` | apps | AppProvider | 2 |
| `control` | admin | Server core (shared control state) | 2 |
| `window_control` | admin | WindowProvider | 1 |
| `focus_window` | admin | WindowProvider | 2 |
| `get_windows` | admin | WindowProvider | 1 |
| `get_active_window` | admin | WindowProvider | 1 |
| `get_workspaces` | admin | WorkspaceProvider | 9 |
| `switch_workspace` | admin | WorkspaceProvider | 9 |
| `clipboard_get` | clipboard | ClipboardProvider | 6 |
| `clipboard_set` | clipboard | ClipboardProvider | 6 |
| `clipboard_clear` | clipboard | ClipboardProvider | 6 | **Total: 37 tools**(mouse 7 - keyboard 2 - vision 13 - automation 3 -
apps 2 - admin 7 - clipboard 3).

---

## Conventions

### Request / Response Envelope

Tools are invoked via the standard MCP `tools/call` JSON-RPC method:

```json
{
  "jsonrpc": "2.0",
  "id": 7,
  "method": "tools/call",
  "params": {
    "name": "<tool_name>",
    "arguments": { }
  }
}
```

A successful call returns a `result` object containing a `content` array:

```json
{
  "jsonrpc": "2.0",
  "id": 7,
  "result": {
    "content": [
      { "type": "text", "text": "..." }
    ],
    "isError": false
  }
}
```

Two failure modes are distinguished:

1. **Protocol / validation failures**- malformed params, unknown tool,
   and security rejections are returned as JSON-RPC **error
   objects** (no `result`). See [Error Model](#error-model).
2. **Execution failures**- the call was valid but the backend could not
   complete the action (e.g. capture failed mid-flight) - are returned as a
   normal `result` with `"isError": true` and a single `text` content item
   describing the failure. Callers MUST check `isError`.

"Not found" conditions (`find_element`, `find_text_on_screen`, `find_icon`,
`wait_for_ui_element` timeouts) are **successful results**carrying a
structured `found: false` payload, never errors - absence of an element is
data, not a fault. `invoke_element` is the exception: because it acts on the
match rather than reporting it, a query with no AT-SPI match is an error
(`-32016 ElementNotFound`).

### Content Types

| Content type | Shape | Used by |
| --- | --- | --- |
| `text` | `{ "type": "text", "text": "<string>" }` - either a human-readable sentence or a JSON document (documented per tool; JSON payloads are always parseable with `JSON.parse`/`serde_json`) | all tools |
| `image` | `{ "type": "image", "data": "<base64>", "mimeType": "image/png" }` | `screenshot` | Tools that return JSON text content always place it in a **single**`text`
item; clients should parse `content[0].text` as JSON when the tool's "Returns"
section specifies a JSON payload.

### Coordinate System

- All coordinates are **Hyprland logical coordinates**: compositor layout
  space in logical (post-scale) pixels, origin at the top-left of the
  workspace layout.
- **Multi-monitor**: `x`/`y` address the *global* layout, not a per-output
  frame. A monitor placed to the left of or above another contributes
  **negative**coordinate ranges; all tools that take `x`, `y` accept negative
  integers. Use `screen_info` to enumerate outputs and their layout rects.
- **Scale**: logical coordinates divide by each output's scale factor. A
  `1920x1080@1.5` output occupies `1280x720` logical units. `screenshot`
  returns *physical* pixels (PNG at native resolution); multiply logical
  regions by the target output's `scale` when cropping pixel data yourself.
- Bounds returned by AT-SPI tools (`get_ui_tree`, `find_element`, ...) are
  already in the same logical space and can be fed directly to mouse tools.

### Spatial Focus

`set_spatial_focus` installs a process-scoped rectangular region of
interest:

- `screenshot` with **no explicit `region`**captures the focus rect instead
  of the full layout (an explicit `region` argument always wins).
- `find_text_on_screen` and `find_icon` restrict capture and search to the
  focus rect (an explicit `region` argument on `find_text_on_screen` wins).
- `find_element` / `wait_for_ui_element` / `get_ui_tree` are **not**affected -
  they operate on the AT-SPI2 tree, not pixels.
- The focus rect is process-scoped (the dispatch layer carries no session
  handle yet, so it is shared by every caller), never persisted to
  `~/.ultranix-mcp/`, and is cleared by `set_spatial_focus { "clear": true }`
  or process end.

### Focus Safety

`type_text` and `key_control` snapshot the active window (via
`WindowProvider`) before injecting input. If the active window changes
mid-sequence, the remaining injection is aborted and the tool returns
`isError: true` with a `FocusChanged` explanation instead of typing into the
wrong window. Single-shot actions (`mouse_click`, ...) do not re-check focus.

The mid-sequence re-check is **throttled**, not per-character: on the
`delay_ms > 0` path, `type_text` re-reads focus at the first inter-key gap
(so short sequences still abort mid-way), then at most every 16th character
or when 閳?00 ms have elapsed since the last check, plus a final post-loop
check. Focus changes between checks are caught at the next checkpoint, not
at the exact keystroke.

### Capture Output Writes

Capture tools never write to a caller-chosen path. Frames are copied into
an anonymous, unlinked temp file used as a `wl_shm` pool backing store and
decoded in memory; no helper binary is spawned and no capture directory
exists. systemd `PrivateTmp=yes` is still recommended as defense in depth
(see [THREAT_MODEL.md 鎼?.6](THREAT_MODEL.md)).


### Destructive-Action Consent

There is **no consent gate** in the current surface: every tool the runtime
access-control policy allows executes directly, subject to
`--readonly`/`--allow-tools`/`--deny-tools` (see
[ADR 0010](adr/0010-policy-controls.md)).

### Error Model

Standard JSON-RPC 2.0 codes plus server-defined codes in the
`-32000...-32099` range. Every error object carries a machine-readable
`data.kind` discriminator alongside the human message.

| Code | `data.kind` | Meaning | Typical trigger |
| --- | --- | --- | --- |
| `-32700` | `ParseError` | Request is not valid JSON | corrupt frame |
| `-32600` | `InvalidRequest` | Not a well-formed JSON-RPC request | missing `jsonrpc`/`method` |
| `-32601` | `MethodNotFound` | Unknown method or tool name | typo'd tool; tool hidden by `--category` filter |
| `-32602` | `InvalidParams` | Schema validation failed | missing required param, wrong type, enum violation, out-of-range |
| `-32603` | `InternalError` | Unclassified server fault | panic-free unexpected failure |
| `-32002` | `Forbidden` | Authenticated but not permitted | reserved - category filtering surfaces as `-32601` + `kind:"CategoryDisabled"` |
| `-32006` | `SanitizationRejected` | Argument failed input sanitization | shell metacharacters, oversized strings (>64 KiB), control bytes |
| `-32010` | `ProviderUnavailable` | Backend not reachable | AT-SPI bus absent, no screencopy support |
| `-32011` | `CaptureFailed` | Frame capture/encode failed | reserved - backend failures surface as `isError:true` results, not JSON-RPC codes |
| `-32012` | `InputInjectionFailed` | Virtual input device failed | reserved - backend failures surface as `isError:true` results |
| `-32013` | `FocusChanged` | Active window changed mid-action | delivered as `isError:true` result text (`FocusChanged: ...`), not a JSON-RPC code |
| `-32016` | `ElementNotFound` | Action-targeted element query matched nothing | `invoke_element` query with no AT-SPI match |
| `-32018` | `ReadOnlyMode` | Tool denied by a readonly role - the `--readonly` flag | a tool outside the readonly preset (and not opted back in via `allow_tools`) called under a readonly role |
| `-32019` | `NotInToolList` | Tool denied by the runtime policy allowlist/denylist | a tool not in `allow_tools`, or present in `deny_tools` |
| `-32020` | `StoppedByUser` | Input-injection tool refused because a human pressed STOP | an input tool called after `control stop` was engaged by the STOP button (`control resume` clears it) |

---

## Mouse Tools

All mouse tools are implemented by `InputProvider`
(wlr-virtual-pointer) and shipped in **Phase 1**.
Coordinates are logical layout-space integers (see
[Coordinate System](#coordinate-system)).

### `mouse_click`

Move the pointer to `(x, y)` and click a button.

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "x": { "type": "integer", "description": "Horizontal coordinate in logical layout space" },
    "y": { "type": "integer", "description": "Vertical coordinate in logical layout space" },
    "button": {
      "type": "string",
      "enum": ["left", "right", "middle"],
      "default": "left",
      "description": "Button to click"
    }
  },
  "required": ["x", "y"],
  "additionalProperties": false
}
```

**Returns**: `text` - `"Clicked <button> at (<x>, <y>)"`.

**Errors**

| Condition | Code / result |
| --- | --- |
| Missing/invalid `x`, `y`, bad enum | `-32602 InvalidParams` |
| Input device unavailable | `-32012 InputInjectionFailed` | **Example**

```json
// request
{ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
  "params": { "name": "mouse_click", "arguments": { "x": 640, "y": 420, "button": "left" } } }
// response
{ "jsonrpc": "2.0", "id": 1, "result": {
    "content": [{ "type": "text", "text": "Clicked left at (640, 420)" }],
    "isError": false } }
```

### `mouse_double_click`

Move to `(x, y)` and double-click within the compositor's click-interval.

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "x": { "type": "integer" },
    "y": { "type": "integer" },
    "button": { "type": "string", "enum": ["left", "right", "middle"], "default": "left" }
  },
  "required": ["x", "y"],
  "additionalProperties": false
}
```

**Returns**: `text` - `"Double-clicked <button> at (<x>, <y>)"`.

**Errors**: same as `mouse_click`.

**Example**

```json
{ "jsonrpc": "2.0", "id": 2, "method": "tools/call",
  "params": { "name": "mouse_double_click", "arguments": { "x": 512, "y": 300 } } }
// -> "Double-clicked left at (512, 300)"
```

### `mouse_move`

Move the pointer without pressing buttons (hover).

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "x": { "type": "integer" },
    "y": { "type": "integer" }
  },
  "required": ["x", "y"],
  "additionalProperties": false
}
```

**Returns**: `text` - `"Pointer moved to (<x>, <y>)"`.

**Errors**: `InvalidParams`, `InputInjectionFailed`.

### `mouse_get_position`

Report the current pointer position in logical layout coordinates.

Reading the pointer position is a **compositor query, not an input
injection**: on Hyprland the position is read over compositor IPC
(`j/cursorpos`, served from the same
`$XDG_RUNTIME_DIR/hypr/$HYPRLAND_INSTANCE_SIGNATURE/` socket used by
`WindowProvider`). Without a compositor query channel or a live wlr input
backend, this tool answers `ProviderUnavailable`.

**inputSchema**

```json
{ "type": "object", "properties": {}, "additionalProperties": false }
```

**Returns**: `text` containing JSON - `{"x": 812, "y": 344, "display": "DP-1"}`
(`display` is the output under the pointer, or `null` between outputs).

**Errors**

| Condition | Code |
| --- | --- |
| No pointer-position read channel on the active backend | `-32010 ProviderUnavailable` |
| Compositor IPC socket absent / query failed | `-32010 ProviderUnavailable` | **Example**

```json
{ "jsonrpc": "2.0", "id": 3, "method": "tools/call",
  "params": { "name": "mouse_get_position", "arguments": {} } }
// -> {"x": 812, "y": 344, "display": "DP-1"}
```

### `mouse_scroll`

Emit scroll-wheel deltas at the current pointer position.

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "dx": {
      "type": "integer", "default": 0,
      "description": "Horizontal wheel steps; positive scrolls right, negative left"
    },
    "dy": {
      "type": "integer", "default": 0,
      "description": "Vertical wheel steps; positive scrolls down, negative up"
    }
  },
  "additionalProperties": false
}
```

At least one of `dx`, `dy` must be non-zero. One step = one discrete
`wl_pointer.axis` detent (~15鎺?wheel notch).

**Returns**: `text` - `"Scrolled dx=<n> dy=<n>"`.

**Errors**: `InvalidParams` (both zero), `InputInjectionFailed`.

### `mouse_drag`

Press a button at `(from_x, from_y)`, move to `(to_x, to_y)` over
`duration_ms`, then release.

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "from_x": { "type": "integer" },
    "from_y": { "type": "integer" },
    "to_x": { "type": "integer" },
    "to_y": { "type": "integer" },
    "button": { "type": "string", "enum": ["left", "right", "middle"], "default": "left" },
    "duration_ms": {
      "type": "integer", "default": 250, "minimum": 0, "maximum": 10000,
      "description": "Interpolation time; 0 performs an instant drag"
    }
  },
  "required": ["from_x", "from_y", "to_x", "to_y"],
  "additionalProperties": false
}
```

**Returns**: `text` - `"Dragged <button> from (x1, y1) to (x2, y2) in <ms>ms"`.

**Errors**: `InvalidParams`, `InputInjectionFailed`.

### `mouse_button_control`

Hold or release a button without moving - building block for custom gestures.

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "button": { "type": "string", "enum": ["left", "right", "middle"] },
    "action": { "type": "string", "enum": ["down", "up"] }
  },
  "required": ["button", "action"],
  "additionalProperties": false
}
```

`down` presses and holds; `up` releases. The server tracks button state per
session; releasing an unpressed button is a no-op success.

**Returns**: `text` - `"<button> button down"` / `"<button> button up"`.

**Errors**: `InvalidParams`, `InputInjectionFailed`.

---

## Keyboard Tools

Both tools use `InputProvider` (virtual-keyboard), Phase 1, and honour
[Focus Safety](#focus-safety).

Key names follow **XKB keysym**spelling, case-insensitive: letters (`"a"`...),
digits, `Return`, `Escape`, `Tab`, `space`, `BackSpace`, `Delete`,
`Home`/`End`/`Page_Up`/`Page_Down`, arrows (`Left`, `Right`, `Up`, `Down`),
function keys `F1`-`F24`, and common symbols (`minus`, `equal`, `comma`, ...).

### `type_text`

Type a literal UTF-8 string into the focused element, with optional
inter-key delay. Newlines (`\n`) produce `Return` presses; characters with no
direct keysym are injected via the virtual keyboard's Unicode code-point path
on the wlr backend; non-ASCII input without a keysym mapping is rejected
with `isError` (no Unicode fallback).

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "text": {
      "type": "string", "minLength": 1, "maxLength": 65536,
      "description": "Literal text to type"
    },
    "delay_ms": {
      "type": "integer", "default": 0, "minimum": 0, "maximum": 1000,
      "description": "Delay between key events in milliseconds"
    }
  },
  "required": ["text"],
  "additionalProperties": false
}
```

**Returns**: `text` - `"Typed <n> characters"`. The typed text is **not**
echoed back (it may contain secrets); the count is the UTF-8 `chars()` count.

**Errors**

| Condition | Code |
| --- | --- |
| Empty/oversized `text`, `delay_ms` out of range | `-32602 InvalidParams` |
| Text failed sanitization (NUL/control bytes other than `\n`, `\t`) | `-32006 SanitizationRejected` |
| Active window changed while typing | `-32013 FocusChanged` (as `isError: true` result) |
| Keyboard injection failed | `-32012 InputInjectionFailed` | **Example**

```json
{ "jsonrpc": "2.0", "id": 4, "method": "tools/call",
  "params": { "name": "type_text", "arguments": { "text": "ls -la\n", "delay_ms": 12 } } }
// -> "Typed 7 characters"
```

### `key_control`

Press (`down`+`up`), hold (`down`), or release (`up`) a single key, optionally
chorded with modifiers. `press` = a full tap; `down`/`up` enable custom
multi-key sequences across calls.

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "key": {
      "type": "string",
      "description": "XKB keysym name, e.g. \"c\", \"Return\", \"F5\", \"Left\""
    },
    "action": { "type": "string", "enum": ["press", "down", "up"] },
    "modifiers": {
      "type": "array",
      "items": { "type": "string", "enum": ["ctrl", "shift", "alt", "super"] },
      "maxItems": 4,
      "description": "Modifiers held for the duration of the action"
    }
  },
  "required": ["key", "action"],
  "additionalProperties": false
}
```

**Returns**: `text` - `"Pressed ctrl+shift+t"` (modifier order normalised to
`ctrl+shift+alt+super`).

**Errors**: `InvalidParams` (unknown key name), `SanitizationRejected`,
`FocusChanged`, `InputInjectionFailed`.

**Example**

```json
{ "jsonrpc": "2.0", "id": 5, "method": "tools/call",
  "params": { "name": "key_control",
    "arguments": { "key": "t", "action": "press", "modifiers": ["ctrl", "shift"] } } }
// -> "Pressed ctrl+shift+t"
```

---

## Vision & Screen Tools

Capture-side tools use `CaptureProvider`; tree-side tools use
`UIAutomationProvider`; model-side tools use `VisionProvider`. All honour
[Spatial Focus](#spatial-focus) where noted.

### `screenshot`

Capture the screen as PNG. Without arguments it captures the whole layout (or
the spatial-focus rect when set); `region` crops to a rect and `display`
limits capture to one output. `window` captures a single toplevel window
instead - it is its own scope and cannot be combined with `region` or
`display`.

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "region": {
      "type": "object",
      "properties": {
        "x": { "type": "integer" },
        "y": { "type": "integer" },
        "w": { "type": "integer", "minimum": 1 },
        "h": { "type": "integer", "minimum": 1 }
      },
      "required": ["x", "y", "w", "h"],
      "additionalProperties": false,
      "description": "Crop rect in logical coordinates"
    },
    "display": {
      "type": "string",
      "description": "Output name from screen_info (e.g. \"eDP-1\", \"DP-2\"); omit for all outputs"
    },
    "window": {
      "type": "string",
      "description": "Toplevel window selector: a `get_windows` id, a `wlr-toplevel-<id>` stable identifier, or an exact unique window title"
    }
  },
  "additionalProperties": false
}
```

**`window` scope** (wlroots with `ext-image-copy-capture` +
`ext-foreign-toplevel-image-capture-source` - Hyprland >= 0.54 / wlroots
>= 0.20): captures just that window's buffer. The selector resolves in
order - a `wlr-toplevel-` stable identifier passes through verbatim, an id
from `get_windows` resolves to the window's title (compositor ids like
Hyprland's `0x...` addresses are not capture identifiers), anything else
is matched as an ext identifier first then as an exact window title.
Unknown and ambiguous selectors fail - there is deliberately no
full-screen fallback. On backends without the ext source the call errors
honestly (`"backend does not support per-window capture"`).

**Returns**: two content items - `text` (`"Captured <w>x<h> PNG of <scope>"`)
then `image` (`image/png`, base64, physical pixels).

**Errors**

| Condition | Code |
| --- | --- |
| Bad region / unknown `display` / `window` combined with `region` or `display` | `-32602 InvalidParams` |
| No capture backend (e.g. KDE/GNOME Wayland) | `-32010 ProviderUnavailable` |
| Screencopy denied or encode failed | `-32011 CaptureFailed` | **Example**

```json
{ "jsonrpc": "2.0", "id": 6, "method": "tools/call",
  "params": { "name": "screenshot",
    "arguments": { "region": { "x": 0, "y": 0, "w": 400, "h": 300 } } } }
// -> content: [
//     {"type":"text","text":"Captured 400x300 PNG of region (0,0,400,300)"},
//     {"type":"image","data":"iVBORw0KGgoAAA...","mimeType":"image/png"} ]
```

### `screen_info`

Enumerate outputs, layout bounds, and the focused output.

**inputSchema**

```json
{ "type": "object", "properties": {}, "additionalProperties": false }
```

**Returns**: `text` containing JSON:

```json
{
  "monitors": [
    {
      "name": "eDP-1",
      "x": 0, "y": 0,
      "width": 1280, "height": 720,
      "physical_width": 1920, "physical_height": 1080,
      "scale": 1.5,
      "refresh_hz": 60,
      "focused": true
    }
  ],
  "layout": { "x": 0, "y": 0, "width": 1280, "height": 720 }
}
```

Backend: `WindowProvider` (Hyprland IPC `j/monitors`) cross-checked against
`CaptureProvider` output enumeration.

**Errors**: `ProviderUnavailable` when neither the Hyprland IPC socket nor
the wlr output manager responds.

### `screen_highlight`

Draw a translucent rectangle overlay at `(x, y, w, h)` for `duration_ms` -
a `zwlr_layer_shell_v1` surface on the `overlay` layer with an empty input
region, so clicks pass straight through. Purely visual feedback; it does
not affect capture or input. On multi-monitor layouts the overlay is
anchored to the output containing the rect's centre.

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "x": { "type": "integer" },
    "y": { "type": "integer" },
    "w": { "type": "integer", "minimum": 1, "maximum": 16384 },
    "h": { "type": "integer", "minimum": 1, "maximum": 16384 },
    "duration_ms": {
      "type": "integer", "default": 1500, "minimum": 100, "maximum": 30000
    }
  },
  "required": ["x", "y", "w", "h"],
  "additionalProperties": false
}
```

**Returns**: `text` - `"Highlighted (x, y, w, h) for <ms>ms"`.

**Errors**: `InvalidParams`, `ProviderUnavailable` (the `OverlayProvider`
slot is `None` - compositor lacks `zwlr_layer_shell_v1`, the session is
or it is headless; `-32010` carries `data.provider = "OverlayProvider"`;
a no-op success is NOT returned, the call fails loudly).

### `banner`

Show a short-lived on-screen text banner - a `zwlr_layer_shell_v1` surface
on the `overlay` layer with an empty input region, so clicks pass straight
through. Purely visual feedback; it does not affect capture or input. The
text is rendered with a built-in 5×7 bitmap font (lowercase renders as
uppercase; characters without a glyph render as a hollow box, never
dropped). `x`/`y` set the top-left corner in logical layout space;
omitting both centres the banner near the top of the first output.

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "text": { "type": "string", "minLength": 1, "maxLength": 512 },
    "x": { "type": "integer" },
    "y": { "type": "integer" },
    "duration_ms": {
      "type": "integer", "default": 1500, "minimum": 100, "maximum": 30000
    },
    "scale": { "type": "integer", "default": 1, "minimum": 1, "maximum": 8 },
    "bg": { "type": "string", "default": "1A1A22CC" },
    "fg": { "type": "string", "default": "EEF2FFFF" }
  },
  "required": ["text"],
  "additionalProperties": false
}
```

**Returns**: `text` - `"Banner shown for <ms>ms"`.

**Errors**: `InvalidParams` (empty text, `duration_ms` out of range, or a
malformed `bg`/`fg` - must be `RRGGBB` or `RRGGBBAA` hex),
`ProviderUnavailable` (same as `screen_highlight`).

### `color_at`

Sample the colour of the logical-space pixel at `(x, y)` via a 1鑴?
screencopy. The captured frame is decoded and the pixel's real RGBA is
returned (on HiDPI outputs the 1鑴? logical region may capture larger - the
centre pixel is sampled).

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "x": { "type": "integer" },
    "y": { "type": "integer" }
  },
  "required": ["x", "y"],
  "additionalProperties": false
}
```

**Returns**: `text` containing JSON -
`{"x":640,"y":420,"hex":"#3B82F6","r":59,"g":130,"b":246,"a":255}`.

**Errors**: `InvalidParams` (point outside layout bounds), `CaptureFailed`.

### `set_spatial_focus`

Set or clear the process-scoped region of interest (see
[Spatial Focus](#spatial-focus)). Two call shapes:

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "x": { "type": "integer" },
    "y": { "type": "integer" },
    "w": { "type": "integer", "minimum": 1 },
    "h": { "type": "integer", "minimum": 1 },
    "clear": { "type": "boolean" }
  },
  "anyOf": [
    { "required": ["x", "y", "w", "h"] },
    { "required": ["clear"], "properties": { "clear": { "const": true } } }
  ],
  "additionalProperties": false
}
```

**Returns**: `text` - `"Spatial focus set to (x, y, w, h)"` or
`"Spatial focus cleared"`.

**Errors**: `InvalidParams` when neither a full rect nor `clear: true` is
given.

### `get_ui_tree`

Return the AT-SPI2 accessibility tree rooted at the desktop (the
registry root whose children are the running applications) as nested
JSON, pruned to `depth` levels.

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "depth": {
      "type": "integer", "default": 3, "minimum": 1, "maximum": 16,
      "description": "Maximum tree depth below the focused application root"
    }
  },
  "additionalProperties": false
}
```

**Returns**: `text` containing JSON:

```json
{
  "name": "Firefox",
  "role": "application",
  "bounds": { "x": 0, "y": 0, "w": 1280, "h": 720 },
  "children": [
    {
      "name": "New Tab", "role": "frame",
      "bounds": { "x": 0, "y": 0, "w": 1280, "h": 720 },
      "children": []
    }
  ]
}
```

Node fields: `name`, `role`, `states` (when non-default), `bounds` (logical
coords), `children`. Trees are capped at 5 000 nodes; deeper content sets
`"truncated": true` on the root.

**Errors**: `ProviderUnavailable` (no AT-SPI bus / assistive tech not
enabled), `InternalError` (D-Bus fault).

### `get_focused_element`

Return properties of the element that currently owns keyboard focus.

**inputSchema**

```json
{ "type": "object", "properties": {}, "additionalProperties": false }
```

**Returns**: `text` containing JSON:

```json
{
  "found": true,
  "name": "Search",
  "role": "entry",
  "states": ["focused", "editable"],
  "bounds": { "x": 412, "y": 118, "w": 480, "h": 32 },
  "center": { "x": 652, "y": 134 },
  "application": "Firefox",
  "pid": 2314
}
```

When nothing reports focus: `{"found": false}`.

**Errors**: `ProviderUnavailable`.

### `find_element`

Search the focused application's AT-SPI2 tree by case-insensitive substring
against `name`, `description`, and `role`.

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "query": {
      "type": "string", "minLength": 1, "maxLength": 256,
      "description": "Substring matched against accessible name, description, or role"
    }
  },
  "required": ["query"],
  "additionalProperties": false
}
```

**Returns**: `text` containing JSON - up to 10 matches in tree order,
each with its bounds, centre point, and whatever accessibility metadata
the backend reports:

```json
{
  "found": true,
  "count": 2,
  "matches": [
    {
      "name": "Reload",
      "role": "push-button",
      "states": ["focusable", "sensitive"],
      "bounds": { "x": 980, "y": 64, "w": 96, "h": 36 },
      "center": { "x": 1028, "y": 82 }
    },
    {
      "name": "",
      "role": "",
      "states": [],
      "bounds": { "x": 1090, "y": 64, "w": 96, "h": 36 },
      "center": { "x": 1138, "y": 82 }
    }
  ]
}
```

Backends that expose only geometry report `"name"`/`"role"` as `""` and
`"states"` as `[]`.

Not found: `{"found": false, "count": 0, "matches": []}` (a **success**
result - see [Conventions](#request--response-envelope)).

**Errors**: `InvalidParams` (empty query), `ProviderUnavailable`.

### `invoke_element`

Find an element in the focused application's AT-SPI2 tree (same matching
rules as `find_element`) and invoke an action on it **directly through the
AT-SPI Action interface**- no synthesized pointer event. This is the
preferred way to act on controls that expose accessible actions: it is
unaffected by occlusion, pointer position, or focus races, and reduces
reliance on coordinate-based `mouse_click` calls. UI-interaction class:
physical-input-equivalent; can reach privileged
dialogs - see THREAT_MODEL.md residual R-13.

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "query": {
      "type": "string", "minLength": 1, "maxLength": 256,
      "description": "Substring matched against accessible name, description, or role (same semantics as find_element)"
    },
    "action": {
      "type": "string",
      "enum": ["press", "focus", "expand", "collapse"],
      "default": "press",
      "description": "AT-SPI Action to invoke on the matched element"
    }
  },
  "required": ["query"],
  "additionalProperties": false
}
```

`press`/`focus`/`expand`/`collapse` map onto the AT-SPI Action interface's
named actions; when the matched element does not implement the requested
action, the tool reports it in `action_result` rather than falling back to
coordinates.

**Returns**: `text` containing JSON - the invoked element's bounding rect
plus the action result:

```json
{
  "found": true,
  "action": "press",
  "action_result": "ok",
  "element": {
    "bounds": { "x": 980, "y": 64, "w": 96, "h": 36 },
    "center": { "x": 1028, "y": 82 }
  }
}
```

`action_result` is `"ok"` on success or `"action_not_supported"` when the
element lacks the requested AT-SPI action (the `found`/`element` payload is
still returned so the caller can fall back to `mouse_click` on `center`).

**Errors**

| Condition | Code |
| --- | --- |
| Empty/oversized `query`, bad `action` enum | `-32602 InvalidParams` |
| Query matched no element | `-32016 ElementNotFound` |
| No AT-SPI bus / assistive tech not enabled | `-32010 ProviderUnavailable` | ### `find_text_on_screen`

OCR the screen (or a region) with the `VisionProvider` text model and return
bounding boxes for occurrences of `text`.

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "text": {
      "type": "string", "minLength": 1, "maxLength": 256,
      "description": "Text to locate (case-insensitive)"
    },
    "region": {
      "type": "object",
      "properties": {
        "x": { "type": "integer" }, "y": { "type": "integer" },
        "w": { "type": "integer", "minimum": 1 }, "h": { "type": "integer", "minimum": 1 }
      },
      "required": ["x", "y", "w", "h"],
      "additionalProperties": false,
      "description": "Overrides the spatial-focus rect for this call"
    }
  },
  "required": ["text"],
  "additionalProperties": false
}
```

**Returns**: `text` containing JSON:

```json
{
  "found": true,
  "count": 1,
  "matches": [
    {
      "text": "Sign in",
      "confidence": 0.97,
      "bounds": { "x": 980, "y": 64, "w": 96, "h": 36 },
      "center": { "x": 1028, "y": 82 }
    }
  ]
}
```

**Errors**: `InvalidParams`, `ProviderUnavailable` (ONNX model not loaded),
`CaptureFailed`.

### `find_icon`

Locate an icon or visual element from a natural-language description using
OWL-ViT open-vocabulary detection on the captured frame.

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "description": {
      "type": "string", "minLength": 1, "maxLength": 256,
      "description": "Natural-language visual query, e.g. \"hamburger menu icon\", \"blue submit button\""
    }
  },
  "required": ["description"],
  "additionalProperties": false
}
```

**Returns**: `text` containing JSON - up to 32 detections over the 0.10
confidence floor, score-descending:

```json
{
  "found": true,
  "count": 1,
  "detections": [
    {
      "label": "hamburger menu icon",
      "score": 0.83,
      "bounds": { "x": 24, "y": 16, "w": 28, "h": 28 },
      "center": { "x": 38, "y": 30 }
    }
  ]
}
```

**Errors**: `InvalidParams`, `ProviderUnavailable`, `CaptureFailed`.

### `wait_for_ui_element`

Poll `find_element` every 250 ms until the query matches or `timeout_ms`
elapses. Use after actions that trigger UI transitions.

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "query": { "type": "string", "minLength": 1, "maxLength": 256 },
    "timeout_ms": {
      "type": "integer", "default": 10000, "minimum": 250, "maximum": 120000
    }
  },
  "required": ["query"],
  "additionalProperties": false
}
```

**Returns**: `text` containing JSON - on success
`{"found": true, "count": 1, "matches": [<match>], "elapsed_ms": <n>}` where
the match entry is the same shape as `find_element`'s
(`{"name","role","states","bounds","center"}` - backends that expose only
geometry report `""`/`[]` for the metadata fields); on timeout
`{"found": false, "timed_out": true, "elapsed_ms": <n>}` (a success result,
not an error).

**Errors**: `InvalidParams`, `ProviderUnavailable`.

---

## Automation Tools

### `sleep`

Block the call for `ms` milliseconds (tokio timer; other sessions are not
blocked).

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "ms": { "type": "integer", "minimum": 0, "maximum": 60000 }
  },
  "required": ["ms"],
  "additionalProperties": false
}
```

**Returns**: `text` - `"Slept <ms> ms"`.

**Errors**: `InvalidParams` (`ms` > 60 000 - chain calls for longer waits).

### `mouse_move_path`

Move the pointer through a polyline of points over `duration_ms`
(evenly-timed interpolation; a hover, not a drag - no button is pressed).

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "points": {
      "type": "array",
      "items": {
        "type": "object",
        "properties": {
          "x": { "type": "integer" },
          "y": { "type": "integer" }
        },
        "required": ["x", "y"],
        "additionalProperties": false
      },
      "minItems": 2,
      "maxItems": 256
    },
    "duration_ms": {
      "type": "integer", "default": 500, "minimum": 0, "maximum": 30000
    }
  },
  "required": ["points"],
  "additionalProperties": false
}
```

**Returns**: `text` - `"Moved along <n>-point path in <ms>ms"`.

**Errors**: `InvalidParams` (<2 points), `InputInjectionFailed`.

### `mouse_glide`

Smoothly glide the pointer to a target with minimum-jerk easing (zero
velocity and acceleration at both ends), optionally routing around window
rectangles so the cursor never crosses them. A human-like sideways arc is
added by default (`arc`, in px). A hover, not a drag - no button is
pressed. `obstacles` are `[x, y, w, h]` logical rects; the path detours via
their grown corners and falls back to the eased straight line when no
clear detour exists (including when an endpoint sits inside an obstacle).

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "to": { "$ref": "#/definitions/point" },
    "from": { "$ref": "#/definitions/point" },
    "obstacles": {
      "type": "array",
      "items": {
        "type": "object",
        "properties": {
          "x": { "type": "integer" },
          "y": { "type": "integer" },
          "w": { "type": "integer" },
          "h": { "type": "integer" }
        },
        "required": ["x", "y", "w", "h"],
        "additionalProperties": false
      },
      "maxItems": 64
    },
    "duration_ms": {
      "type": "integer", "minimum": 0, "maximum": 30000
    },
    "arc": { "type": "number", "minimum": 0, "maximum": 200 }
  },
  "required": ["to"],
  "additionalProperties": false
}
```

**Returns**: `text` - `"Glided to (x, y) over <ms>ms across <n> step(s)"`.

**Errors**: `InvalidParams`, `InputInjectionFailed`.

## Apps Tools

Applications are launched from the `.desktop` catalog (XDG data dirs:
`~/.local/share`, `/usr/share`, flatpak/snap/nix exports). The `Exec`
line is parsed strictly per the freedesktop spec - quoting honoured, field
codes (`%f %F %u %U %i %c %k %v %m`) stripped, `%%` unescaped - and the
result is executed **directly, with no shell** in a new session with a
sanitised environment. This is the single deliberate exception to the
"server spawns no external helpers" rule: the spawned process is the
user-visible action, not an internal helper.

### `app_list`

List every visible desktop application (`Type=Application`, not `Hidden`
or `NoDisplay`, `TryExec` satisfied).

**inputSchema**: `{ "type": "object", "properties": {}, "required": [], "additionalProperties": false }`

**Returns**: `text` - a JSON array of `{ id, name, exec, icon, comment,
generic_name, keywords, terminal, dbus_activatable }`.

**Errors**: `ProviderUnavailable` (the `AppProvider` slot is `None`).

### `app_launch`

Launch an application by id, exact name, or a unique part of either.
Resolution follows steel-hand's specificity tiers: exact id (with/without
`.desktop`) > case-insensitive id / exact name > exact normalized
name/id (shortest name wins) > exact executable or last reverse-DNS
component (unique) > unique word-prefix > unique substring. Anything
ambiguous is rejected with the candidate list; near-misses are suggested
but never launched.

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "query": { "type": "string", "minLength": 1 }
  },
  "required": ["query"],
  "additionalProperties": false
}
```

**Returns**: `text` - `"Launched <name> (<id>)"`. No pid is returned -
the app is launched through GIO and forgotten, never referenced by pid
(GIO may D-Bus-activate a `DBusActivatable` app, so a pid would be
meaningless anyway).

**Errors**: `InvalidParams` (no match or ambiguous query - the message
carries the candidates/suggestions), and a text error (not a JSON-RPC
fault) when GIO fails to launch the app (e.g. it is not in the desktop
database).

## Admin Tools

Window tools use `WindowProvider` - Hyprland IPC socket on Hyprland,
`sway-ipc` on sway, `wayfire-ipc` on Wayfire, `wlr-toplevel` as the shared
wlroots fallback rung behind every compositor-specific provider and the
sole rung on river and unknown wlroots sessions (river focused-view
`close`/`move`/`resize` are intentionally unavailable without
`riverctl`), the `kdotool` **library** on Plasma 6 (active-window query
only - no enumeration or dispatch), and `gnome-shell` on GNOME (**requires
the "Window Calls" Shell extension** - `org.gnome.Shell.Extensions.Windows`;
without it the rung drops out and GNOME reports `ProviderUnavailable`).
No provider spawns a binary.

### `control`

Arm, stop, or report AI control and the human-visible STOP banner. This is
the **kill switch**: while a human has pressed STOP on the banner, every
input-injection and state-changing tool is refused with
`-32020 StoppedByUser` (see [Error Model](#error-model)) until `control
resume` (or the banner's RESUME button) clears it.

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "action": {
      "type": "string",
      "enum": ["start", "stop", "status", "resume"]
    },
    "grab": {
      "type": "boolean",
      "description": "start only: freeze mode - the banner swallows pointer input across the whole output (human AND AI pointer; see the wlroots note below)"
    },
    "idle_ms": {
      "type": "integer",
      "minimum": 1000,
      "maximum": 60000,
      "description": "start only: idle window before an unattended banner fades (default 8000)"
    }
  },
  "required": ["action"],
  "additionalProperties": false
}
```

| `action` | Effect |
| --- | --- |
| `start` | Clear any STOP, set `active`, show the STOP banner (unless already running). `grab: true` is freeze mode. |
| `stop` | End the control session cleanly: clear `active`; the banner exits (if not stopped). |
| `status` | Report `{"active", "stopped", "grab", "idle_ms"}`. |
| `resume` | Clear a human STOP and resume control (pulses the indicator). |

**Kill-switch semantics**: the STOP banner is shown whenever control is
`active` - set by `control start` and auto-pulsed by every gated input tool
(so a human always sees when the AI is acting). After `idle_ms` with no
input action the banner fades out; the next input action re-arms it.
`control stop`/`resume` do **not** engage the kill switch themselves - only
a human STOP does.

**Which tools are gated**: `mouse_click`, `mouse_double_click`, `mouse_move`,
`mouse_scroll`, `mouse_drag`, `mouse_button_control`, `type_text`,
`key_control`, `mouse_move_path`, `mouse_glide`, `app_launch`,
`window_control`, `focus_window`, `clipboard_set`, `clipboard_clear`. Read
tools (`screenshot`, `screen_info`, `get_windows`, `get_active_window`,
`mouse_get_position`, `clipboard_get`, and the vision queries) stay
available while stopped - a human must always be able to see what happened.

**wlroots limitation (honest)**: on wlroots compositors a real and an
AI-virtual pointer/keyboard share the same seat routing, so a full-screen
grabbing layer-shell surface would also swallow the AI's virtual input.
Full human isolation while preserving AI input is therefore **not
achievable** via layer-shell. `control start {grab: true}` enables a
freeze mode that swallows pointer input across the whole output - but that
blocks the AI's virtual pointer too. The default (`grab: false`) swallows
pointer input only over the banner strip itself, so the human cannot click
**through** the banner, but can still use the rest of the desktop. Keyboard
is never grabbed (a grab would swallow the AI's virtual-keyboard events).

### `window_control`

Focus, move, resize, minimise, close, or move-to-workspace a window via
the resolved window backend (Hyprland IPC dispatchers; the per-session
rungs listed in [Provider Backends](#provider-backends) elsewhere).

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "action": {
      "type": "string",
      "enum": ["focus", "move", "resize", "minimize", "close", "move_to_workspace"]
    },
    "window": {
      "type": "string",
      "description": "Backend window id (Hyprland \"0x...\" address, sway con_id, Wayfire view id, wlr-toplevel-N, GNOME window id) or unique title/class substring; omit for the active/focused window"
    },
    "x": { "type": "integer", "description": "Target x (move only)" },
    "y": { "type": "integer", "description": "Target y (move only)" },
    "w": { "type": "integer", "minimum": 1, "description": "Target width (resize only)" },
    "h": { "type": "integer", "minimum": 1, "description": "Target height (resize only)" },
    "dx": { "type": "integer", "description": "Relative x delta (kept for schema compatibility; no current backend accepts it)" },
    "dy": { "type": "integer", "description": "Relative y delta (kept for schema compatibility; no current backend accepts it)" },
    "dw": { "type": "integer", "description": "Relative width delta (kept for schema compatibility; no current backend accepts it)" },
    "dh": { "type": "integer", "description": "Relative height delta (kept for schema compatibility; no current backend accepts it)" },
    "workspace": { "type": "string", "description": "Target workspace id or name (move_to_workspace only), from get_workspaces" }
  },
  "required": ["action"],
  "additionalProperties": false
}
```

Per-action parameter rules (violations -> `InvalidParams`):

| `action` | Requires | Ignores |
| --- | --- | --- |
| `focus` | - | `x`, `y`, `w`, `h` |
| `move` | `x`, `y` *or* `dx`, `dy` | `w`, `h`, `dw`, `dh` |
| `resize` | `w`, `h` *or* `dw`, `dh` | `x`, `y`, `dx`, `dy` |
| `minimize`, `close` | - | all geometry |
| `move_to_workspace` | `workspace` | all geometry | `dx`/`dy`/`dw`/`dh` are retained for schema compatibility only: they are rejected with `InvalidParams` by every current backend, as is mixing absolute and relative pairs or using deltas on non-geometry actions. River's focused-view geometry rung was removed with `riverctl`.

`minimize` maps to Hyprland `movetoworkspacesilent special:...`; `close` maps
to `closewindow`. Other backends map honestly: sway `minimize` -> scratchpad,
Wayfire `minimize` -> `wm-actions/set-minimized`. On river only the shared
`wlr-toplevel` rung remains: `wlr-toplevel-N` ids from `get_windows` address
any window for `focus`/`close`/`minimize`/`maximize`/`fullscreen` (and the
un- variants where the protocol defines them); the expected title/class are
re-verified against a fresh enumeration before dispatch so a stale index
fails closed. Focused-view `close`/`move`/`resize` without a foreign-toplevel
id are intentionally unavailable.
`move_to_workspace` routes through the workspace IPC slot, not the window
dispatcher: Hyprland `dispatch movetoworkspace <ws>,address:<id>`, sway
`[con_id=...] move container to workspace <ws>`, Wayfire
`wsets/send-view-to-wset`. The window is resolved to a live id first, so a
stale `get_windows` address fails closed.
Ambiguous `window` substrings (>1 match) fail with
`InvalidParams` listing the candidate addresses.

**Returns**: `text` - `"<action> applied to <address> (\"<title>\")"`; for
`move_to_workspace`, `"move_to_workspace: <address> moved to workspace \"<ws>\""`.

**Errors**: `InvalidParams`, `ProviderUnavailable` (no window backend resolved for the
session - e.g. GNOME without the Window Calls extension; for
`move_to_workspace`, no workspace backend),
`InternalError` (dispatcher rejected).

### `focus_window`

Focus the window matching a title or app-id query, resolved through the
same specificity tiers as `window_control`'s substring selector but with
an explicit tier order: exact id > exact title/class (case-insensitive) >
prefix > unique substring. An ambiguous query is rejected with the
candidate list rather than picking one. On `wlr-toplevel` backends the
resolved title/class is re-verified against a fresh enumeration before
dispatch (same fail-closed guarantee as `window_control`).

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "query": { "type": "string", "minLength": 1 }
  },
  "required": ["query"],
  "additionalProperties": false
}
```

**Returns**: `text` - `"Focused <id> (\"<title>\")"`.

**Errors**: `InvalidParams` (no match or ambiguous - the message carries
the candidates), `ProviderUnavailable`, `InternalError`.

### `get_windows`

List all managed windows.

**inputSchema**

```json
{ "type": "object", "properties": {}, "additionalProperties": false }
```

**Returns**: `text` containing JSON array:

```json
[
  {
    "address": "0x5f3a21c0",
    "class": "firefox",
    "title": "ultranix-mcp - Mozilla Firefox",
    "workspace": { "id": 1, "name": "1" },
    "at": { "x": 0, "y": 0 },
    "size": { "w": 1280, "h": 720 },
    "focused": true,
    "floating": false,
    "fullscreen": false,
    "pid": 2314,
    "monitor": "eDP-1"
  }
]
```

**Errors**: `ProviderUnavailable`.

### `get_active_window`

Return the focused window (single object in `get_windows` shape) or
`{"focused": null}` when nothing is focused.

**inputSchema**

```json
{ "type": "object", "properties": {}, "additionalProperties": false }
```

**Returns**: `text` containing JSON (see above) or `{"focused": null}`.

**Errors**: `ProviderUnavailable`.

### `get_workspaces`

List every workspace the compositor knows, each with its id, name, index,
`active` flag, monitor and window count. The `id` is the selector a client
feeds back to `switch_workspace` and `window_control`'s `move_to_workspace`.

Backends report their native model: Hyprland `j/workspaces` (id/name,
`monitorID`, `windows`, active via `j/activeworkspace`), sway
`GET_WORKSPACES` (num/name, `focused`, window counts from `GET_TREE`),
Wayfire `window-rules/list-wsets` (a workspace-set per index; active when
shown on some output, `wset-index`-counted windows). On Wayfire the grid
cells within a set are not enumerated - the set is the switchable unit, the
same `wset-index` the window list reports.

**inputSchema**

```json
{ "type": "object", "properties": {}, "additionalProperties": false }
```

**Returns**: `text` containing a JSON array of
`{"id", "name", "index", "active", "monitor", "windows"}` records.

**Errors**: `ProviderUnavailable` (no workspace backend resolved for the
session - river, KDE and GNOME do not register one; GNOME's Window Calls
extension is window-only).

### `switch_workspace`

Switch the active/visible workspace to the one addressed by a workspace
`id` or name from `get_workspaces`.

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "workspace": {
      "type": "string",
      "description": "Workspace id or name, from get_workspaces"
    }
  },
  "required": ["workspace"],
  "additionalProperties": false
}
```

Backend mapping: Hyprland `dispatch workspace <ws>`, sway
`workspace number <n>` (or `workspace "<name>"`), Wayfire
`wsets/set-output-wset` on the set's attached output (the `wsets` plugin).
Wayfire sets not attached to any output are refused.

**Returns**: `text` - `"Switched to workspace \"<ws>\""`.

**Errors**: `InvalidParams` (missing workspace), `ProviderUnavailable`,
`InternalError` (backend rejected the switch or no such workspace).


---

## Clipboard Tools

Clipboard tools read and write the desktop clipboard through
`ClipboardProvider` (shipped at v1.2.0, in-process since the clipboard
migration). The backend is `wl-clipboard-rs` speaking
`ext-data-control-v1`/`wlr-data-control-unstable-v1` directly on Wayland -
no helper binary. Reads, MIME enumeration and clearing run on a
`spawn_blocking` thread bounded by the subprocess budget. The selection is
served by a background thread in the MCP process and is lost when it exits;
no clipboard manager is required or probed.

Reads are **text-first by design**: `clipboard_get` surfaces UTF-8 text
only - binary MIME payloads never cross the provider boundary. A
non-text or empty clipboard reads as `text: null`.

When no clipboard backend resolved (headless session, or no data-control
support) all three tools return `-32010 ProviderUnavailable` with
`data.provider = "ClipboardProvider"`.

### `clipboard_get`

Read the clipboard's text, or enumerate the MIME types the clipboard owner
currently offers.

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "mime": {
      "type": "string", "default": "text/plain", "minLength": 1, "maxLength": 256,
      "description": "MIME type to read - \"text/plain\" (default), another text/* type, or \"list\" to enumerate offered types"
    }
  },
  "additionalProperties": false
}
```

`mime` is a selection/validation surface, not a decoder: the provider
contract is text-first, so every accepted text type reads the same text
channel. Non-`text/*` values (e.g. `image/png`) are rejected -
use `"list"` to see what is offered.

**Returns**: `text` containing JSON - `{"mime": "text/plain", "text": "..."}`
(`"text": null` when the clipboard is empty or holds no text), or
`{"mimes": ["text/plain", "UTF8_STRING", ...]}` for `mime: "list"`.

**Errors**: `InvalidParams` (empty/unsupported `mime`, unknown fields),
`ProviderUnavailable`.

### `clipboard_set`

Overwrite the clipboard with the given text (max **1 MiB**of UTF-8).

**inputSchema**

```json
{
  "type": "object",
  "properties": {
    "text": {
      "type": "string", "maxLength": 1048576,
      "description": "Text to place on the clipboard (max 1 MiB)"
    }
  },
  "required": ["text"],
  "additionalProperties": false
}
```

**Returns**: `text` - `"Copied <n> bytes to clipboard"`.

**Errors**: `InvalidParams` (missing `text`, payload over 1 MiB),
`ProviderUnavailable`.

### `clipboard_clear`

Clear the clipboard entirely (drop the selection so subsequent reads
report empty).

**inputSchema**

```json
{ "type": "object", "properties": {}, "additionalProperties": false }
```

**Returns**: `text` - `"Clipboard cleared"`.

**Errors**: `ProviderUnavailable`. The Wayland clear
primitive is `wl-clipboard-rs` `copy::clear` (drops the selection so the
compositor reports no owner); without data-control the tool reports
`ProviderUnavailable`.

---

## Maturity Phases

| Phase | Scope | Tools landed |
| --- | --- | --- |
| 0 - Scaffold | stdio transport, mock providers, `tools/list` + `tools/call` dispatch | none (initialize only) |
| 1 - Hyprland I/O + security scaffolding | wlr capture+input, Hyprland IPC windowing; input sanitization | all mouse & keyboard tools; `screenshot`, `screen_info`, `color_at`; `sleep`, `mouse_move_path`; `window_control`, `get_windows`, `get_active_window` |
| 2 - AT-SPI2 | Accessibility tree + action invocation | `set_spatial_focus`, `get_ui_tree`, `get_focused_element`, `find_element`, `invoke_element`, `wait_for_ui_element`, `screen_highlight` |
| 3 - Vision | ONNX models | `find_text_on_screen`, `find_icon` |
| 5 - Portability | Non-Hyprland wlroots backends (sway/Wayfire/river; in-process protocol capture) | no new tools - widens where existing ones work |
| 6 - v1.2.0 breadth wave | Clipboard providers (wl-clipboard-rs), compositor breadth (sway IPC window provider; `kdotool` library on KDE), per-backend cargo features | `clipboard_get`, `clipboard_set`, `clipboard_clear` |
| 7 - v1.4.0 reach wave | Wayfire (`wayfire-ipc`), river (historical `riverctl` focused-view rung, since removed), and GNOME Window Calls (`gnome-shell`) window providers; OCI/-bin distribution | `window_control` gains `dx,dy`/`dw,dh` delta params |
| 8 - unreleased wlroots-breadth wave | Shared `wlr-toplevel` rung (`zwlr_foreign_toplevel_manager_v1`) behind every wlroots window provider and as the sole rung on unknown wlroots sessions; stable `ext_foreign_toplevel_list_v1` identifiers where advertised; river uses the shared foreign-toplevel rung only (`riverctl` geometry removed); per-window capture via `ext-foreign-toplevel-image-capture-source` | `window_control` accepts `wlr-toplevel-<id>` selectors; `screenshot` gains `window` |

Tools advertised in `tools/list` always reflect the *currently available*
providers: a Phase-2 tool on a system without an AT-SPI bus is still listed
(it is part of the stable surface) but returns `ProviderUnavailable` when
called. Deployment-time `--category` filters (see
[API_VERSIONING.md](API_VERSIONING.md#category-filters)) remove tools from the
listing entirely.

A second, finer-grained filter was added at v1.3.0: the runtime
access-control policy (`docs/adr/0010-policy-controls.md`). The server can
be started with `--readonly` (advertises only the non-mutating catalog),
`--allow-tools=tool1,tool2`, or `--deny-tools=tool3`. Policy-hidden tools
are removed from `tools/list` *and* rejected in `tools/call` - a caller
cannot guess a hidden tool into existence. Denied calls return
`-32018 ReadOnlyMode` or `-32019 NotInToolList` with an explicit
`denial_reason` field.
