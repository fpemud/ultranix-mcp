# AGENTS.md

## Platform support

- **Wayland only.** This project targets pure Wayland sessions (wlroots-family
  compositors: Hyprland, sway, Wayfire, river, niri, labwc, plus KDE/GNOME
  Wayland where a backend exists). X11 / XWayland is **not** a supported
  target and must not be added: no X11-only backends, no X11 fallbacks, no
  `DISPLAY`-dependent code paths.
- A usable session is gated on `WAYLAND_DISPLAY` being set; without it every
  backend ladder is honest-empty and the server has nothing to automate.

## Transport

- **stdio JSON-RPC only** (MCP over stdin/stdout). The HTTP/SSE transports
  were deliberately removed and must not return: the server is an
  `ultranix-mcp` stdio subprocess, and `stdout` is the JSON-RPC channel
  (all diagnostics go to `stderr`).

## Engineering rules

- One flag per upstream cargo feature; backends are always compiled in
  (no per-backend cargo features). Runtime deps (`libxkbcommon`,
  `at-spi2-core`, `dbus`, `onnxruntime`) are unconditional.
- The `CRATES` list in the Gentoo ebuild must match `Cargo.lock` exactly
  (cargo.eclass per-crate `SRC_URI` for offline builds); refresh it on any
  lock change.
- Tools, categories and the tool surface are part of the stable public
  contract (`docs/TOOLS.md`); do not rename or remove without a spec change.
- Clipboard is in-process `wl-clipboard-rs` (no `wl-copy`/`wl-paste`
  subprocesses, no `PATH` pinning).
- Input injection is wlr virtual-keyboard/virtual-pointer only; `/dev/uinput`
  is **never** used. The wlr virtual protocols are
  rootless and compositor-scoped; uinput instead needs a udev rule or root
  and is a kernel-visible injection surface. Do not add an uinput/XTEST
  fallback.
- **Zero-interaction only.** The server must never prompt a human and never
  wait on a desktop consent dialog. This bans the XDG Desktop Portal
  (`org.freedesktop.portal.Screenshot` / `RemoteDesktop`) capture and input
  backends - both raise a per-session consent dialog - and any other
  per-call consent surface. Every backend must proceed unattended: no
  dialogs, no toasts to click, no user-visible prompts. The only
  "consent-equivalent" boundary is the runtime access-control policy
  (`--readonly`/`--allow-tools`/`--deny-tools`). Do not re-add a portal
  rung to any backend ladder.
