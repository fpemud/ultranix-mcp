# ADR 0011: Reach Wave - Compositor Coverage, Live Streaming, Dynamic Tools

- **Status:**Accepted
- **Date:**v1.4.0 wave
- **Deciders:**ultranix-mcp maintainers
- **Related:**ADR 0004 (backend ladder), ADR 0007 (compositor breadth),
  ADR 0010 (policy controls)
- **Later change:**the `riverctl` rung described below was removed; river
  now uses the shared `wlr-toplevel` rung only.

## Context

The post-v1.3 backlog held four gaps the earlier waves deferred as "no
IPC exists" or "bounded version shipped":

1. **GNOME window management**- Mutter/gnome-shell exposes no public
   client-window IPC.
2. **Wayfire / river window management**- Wayfire's IPC was assessed as
   plugin-scoped; river's `riverctl` manages layout, not windows.
3. **Live streaming (superseded)**- `screen_stream` shipped at v1.4.0 as
   a caller-driven start/stop feed and was later **removed**; no
   live-capture tool remains.
4. **Dynamic third-party tool registration (superseded)**- plugins shipped
   as macros over the fixed catalog and the manifest `tool` section later
   registered exposed `tools/list` entries; the whole plugin surface has
   since been **removed** - declarative orchestration belongs in a
   dedicated cross-MCP orchestrator.

Each item was re-examined for a *real* implementation path rather than a
continued deferral.

## Decision

### Window backends - every compositor gets its honest rung

- **Wayfire**(`WindowBackend::WayfireIpc`, `providers/wayfire_window.rs`):
  the `ipc` plugin (enabled by default in wayfire sessions that ship it)
  listens on `$WAYFIRE_SOCKET` with a length-prefixed JSON protocol.
  `list-views` enumerates windows; ipc-rules view methods (`view/*`)
  cover focus/close/move/resize. Short-lived connection per request,
  2 s bound, capped reply read - the `sway_window.rs` shape.
- **river**(`WindowBackend::Riverctl`, `providers/river_window.rs`):
  river genuinely has no window-list IPC. `riverctl` operates on the
  *focused* view: `close`, `move`, `resize`, `send-to-output`, float
  toggles. The provider maps `dispatch` ops for `window_id="focused"`
  and returns honest errors for `list_windows`/`active_window` (the tool
  layer surfaces `ProviderUnavailable`). To make the rung reachable the
  trait gains `focused_view_selector()` (default `None`; river returns
  `Some("focused")`): `window_control` skips list/active resolution for
  the `"focused"` selector - and for an omitted selector on such a
  backend, where the focused view is the only addressable target - and
  accepts relative `dx,dy`/`dw,dh` params for `move`/`resize` (rejected
  on list-capable backends). `riverctl` joins the pin set -
  provider-internal only.
- **GNOME**(`WindowBackend::GnomeShell`, `providers/gnome_window.rs`):
  the community-standard **Window Calls**Shell extension exposes
  `org.gnome.Shell.Extensions.Windows` on the session bus - `List`,
  `Activate`, `Close`, `Move`, `Resize`, `Minimize`, `Maximize` over
  window ids. `org.gnome.Shell.Eval` is deliberately *not* used: it is
  disabled in most builds and is an arbitrary-JS hazard. When the
  extension is absent the rung fails detection and the ladder reports
  `ProviderUnavailable` - same posture as every optional rung.

Ladder rows: Wayfire `[WayfireIpc]`, river `[Riverctl]`, GNOME Wayland
`[GnomeShell]`.

### Live streaming - `screen_stream` (superseded)

`screen_stream{action}` = `start|status|latest|stop` shipped at v1.4.0:
`start` spawned a background task capturing at `fps` (1-10) into a
server-owned `stream-<ulid>` `0700` dir under the captures root; the
rolling window evicted oldest frames at `max_frames`/`max_bytes`;
`latest` returned the newest frame in the same image shape `screenshot`
uses; `stop` joined the task and wrote the manifest. The tool - and the
live-capture category of features it carried (damage-driven sessions,
`notify` per-frame notifications, `window` scoping) - was later
**removed**; no live-capture tool remains. See
[CHANGELOG.md](../CHANGELOG.md) (Unreleased).

### Dynamic tool registration - manifests can expose tools (superseded)

Plugin manifests gained an optional `tool` section (`name`, `description`,
typed `params` with `required`/`description`). A manifest with a `tool`
section registered that name in `tools/list` with a generated JSON
`inputSchema`; calling it routed through the same secured dispatch as
`plugin_run` - policy applied to the tool's own name, and every step
re-entered the policy check. Names were
`[a-z][a-z0-9_]{0,63}` and could not collide with the static catalog or
sibling plugin tools - collisions skipped the manifest with a `plugin_reload`
diagnostic. `listChanged` notification was not emitted (documented
limitation). The whole plugin surface - including this mechanism - was
later **removed**; see [CHANGELOG.md](../CHANGELOG.md) (Unreleased).

## Consequences

- The backend ladder now has a real implementation at every compositor
  rung; "no IPC exists" survives only where it is *literally* true
  (river list, GNOME without the extension) and the error path says so.
- `screen_stream` (now removed) added one tool to the catalog (39 -> 40)
  at v1.4.0 and introduced server-owned background task state, bounded by
  the same captures discipline as `screen_record`; its removal returns the
  catalog to 32 tools, and the later plugin-surface removal returns it to
  29.
- Dynamic tools (now removed) kept the security invariants: no code
  execution, policy enforcement per tool name, per-step policy re-check,
  collision-safe - moot since the plugin surface no longer ships.
- Distribution: `Dockerfile` + `oci.yml` publish
  `ghcr.io/jxoesneon/ultranix-mcp` on tags; `.SRCINFO` files keep the AUR
  PKGBUILDs submission-ready.

## Alternatives considered

- **GNOME `Eval` / `gdbus` scripting**: rejected - `Eval` is disabled by
  default for exactly the reasons we would use it (arbitrary JS in the
  compositor), and `gdbus` is never used - D-Bus work is in-process via
  `zbus`.
- **Unbounded stream until client disconnects**: rejected - a dropped
  MCP connection must not leak a writer; the rolling cap plus explicit
  `stop` keeps disk use provable.
- **WASM plugin runtime for dynamic tools**: rejected at the time; the
  entire plugin surface has since been **removed** - declarative
  orchestration belongs in a dedicated cross-MCP orchestrator, not the
  automation server.
