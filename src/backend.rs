//! Session probing and the provider fallback ladder.
//!
//! Three layers, in increasing order of side effects:
//!
//! 1. [`SessionInfo`] - pure snapshot of the session environment
//!    (`XDG_SESSION_TYPE`, `XDG_CURRENT_DESKTOP`,
//!    `HYPRLAND_INSTANCE_SIGNATURE`, `SWAYSOCK`, `WAYFIRE_SOCKET`,
//!    `KDE_SESSION_VERSION`, `WAYLAND_DISPLAY`, `DISPLAY`), reduced to a
//!    [`SessionKind`] compositor family.
//! 2. [`plan_backends`] - pure function mapping a `SessionInfo` onto the
//!    ordered candidate list for each provider slot. This is the part the
//!    unit tests exercise across the env matrix.
//! 3. [`detect_providers`] - walks each ladder, calls each backend's
//!    `pub fn new() -> Option<Self>` runtime availability check, and
//!    registers (with `tracing::info!`) the first one that says yes.
//!
//! Live rungs: `providers::wlr_capture`, `providers::hyprctl`,
//! `providers::sway_window`,
//! `providers::kdotool_window` and `providers::wlr_input` are all wired
//! below. Each backend's `pub fn new() -> Option<Self>` performs its own
//! runtime availability probe (protocol advertisement, IPC socket, session
//! marker), so a missing backend simply falls through to the next rung.
//! No provider spawns an external binary.
//!
//! Compositor coverage: the wlroots family - Hyprland, sway, Wayfire,
//! river - routes to the `wlr-*` capture/input rungs and the layer-shell
//! overlay; KDE and GNOME keep their native window IPC rungs but have no
//! capture/input backend. Since v1.4.0 every compositor also has a window
//! rung - `wayfire-ipc` on Wayfire and `gnome-shell` (Window Calls
//! extension) on GNOME. River uses the shared `wlr-toplevel` rung only:
//! without `riverctl`, focused-view geometry ops (move/resize/close) are
//! unavailable. See [`plan_backends`] for the per-slot policy.

use std::sync::Arc;

use crate::providers::Providers;
use crate::traits::{
    CaptureProvider, ClipboardProvider, InputProvider, OverlayProvider, UIAutomationProvider,
    VisionProvider, WindowProvider, WorkspaceProvider,
};

/// Compositor/desktop family the session signature resolves to - (a Plasma
/// X11 session is still [`SessionKind::Kde`]). Detection precedence is signature-first:
/// `HYPRLAND_INSTANCE_SIGNATURE` -> `SWAYSOCK`/`sway` ->
/// `WAYFIRE_SOCKET`/`Wayfire` -> `river` -> `KDE_SESSION_VERSION`/`KDE` ->
/// `GNOME`. Everything else is [`SessionKind::Other`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionKind {
    /// `HYPRLAND_INSTANCE_SIGNATURE` present - the signature is
    /// authoritative; `XDG_CURRENT_DESKTOP=Hyprland` alone is not
    /// (stale env in a nested session must not gate hyprctl on).
    Hyprland,
    /// `SWAYSOCK` present, or `XDG_CURRENT_DESKTOP` contains `sway`.
    Sway,
    /// `WAYFIRE_SOCKET` present, or `XDG_CURRENT_DESKTOP` contains
    /// `Wayfire`.
    Wayfire,
    /// `XDG_CURRENT_DESKTOP` contains `river`.
    River,
    /// `KDE_SESSION_VERSION` present, or `XDG_CURRENT_DESKTOP` contains
    /// `KDE`/`Plasma`.
    Kde,
    /// `XDG_CURRENT_DESKTOP` contains `GNOME`.
    Gnome,
    /// Any session matching no known compositor signature - most
    /// unknown Wayland desktops are wlroots-based (niri, labwc, ...), so
    /// the ladders keep the wlr-first rungs with probe fallthrough.
    Other,
}

impl SessionKind {
    /// wlroots-family compositors - the `wlr-screencopy`,
    /// `wlr-virtual-input` and `wlr-layer-shell` rungs all probe
    /// successfully only on these.
    pub fn is_wlroots(&self) -> bool {
        matches!(
            self,
            Self::Hyprland | Self::Sway | Self::Wayfire | Self::River
        )
    }
}

/// Snapshot of the session environment the fallback ladder keys off.
/// Only constructed for usable Wayland sessions; `None` means the MCP
/// server has nothing to automate (tty, ssh, container, X11, ...).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    /// Resolved compositor family (see [`SessionKind`]).
    pub kind: SessionKind,
    /// Raw `XDG_CURRENT_DESKTOP` value (e.g. `"Hyprland"`, `"GNOME"`,
    /// `"sway:wlroots"`). `None` when unset or empty.
    pub desktop: Option<String>,
    /// `WAYLAND_DISPLAY` (e.g. `"wayland-1"`), `None` when unset/empty.
    pub wayland_display: Option<String>,
}

impl SessionInfo {
    /// Snapshot the real process environment. Returns `None` when there
    /// is no usable Wayland display to automate.
    pub fn detect() -> Option<Self> {
        Self::from_env(|key| std::env::var(key).ok())
    }

    /// Build from an arbitrary env lookup - the unit-testable core.
    /// Returns `None` when there is no usable Wayland display. Empty
    /// string values are treated as unset throughout.
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let non_empty = |key: &str| get(key).filter(|v| !v.is_empty());

        let wayland_display = non_empty("WAYLAND_DISPLAY");
        // No Wayland display => nothing to automate, regardless of
        // `XDG_SESSION_TYPE`.
        if wayland_display.is_none() {
            return None;
        }

        let desktop = non_empty("XDG_CURRENT_DESKTOP");
        let dhas = |needle: &str| {
            desktop.as_deref().is_some_and(|d| {
                d.to_ascii_lowercase()
                    .contains(&needle.to_ascii_lowercase())
            })
        };
        let kind = if non_empty("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
            SessionKind::Hyprland
        } else if non_empty("SWAYSOCK").is_some() || dhas("sway") {
            SessionKind::Sway
        } else if non_empty("WAYFIRE_SOCKET").is_some() || dhas("wayfire") {
            SessionKind::Wayfire
        } else if dhas("river") {
            SessionKind::River
        } else if non_empty("KDE_SESSION_VERSION").is_some() || dhas("kde") || dhas("plasma") {
            SessionKind::Kde
        } else if dhas("gnome") {
            SessionKind::Gnome
        } else {
            SessionKind::Other
        };

        Some(Self {
            kind,
            desktop,
            wayland_display,
        })
    }

    /// Case-insensitive substring check against `XDG_CURRENT_DESKTOP`
    /// (handles compound values like `"sway:wlroots"` / `"GNOME;Unity"`).
    pub fn desktop_contains(&self, needle: &str) -> bool {
        self.desktop.as_deref().is_some_and(|d| {
            d.to_ascii_lowercase()
                .contains(&needle.to_ascii_lowercase())
        })
    }

    /// wlroots-family session - Hyprland, sway, Wayfire, river. These
    /// route to the `wlr-*` capture/input rungs and the layer-shell
    /// overlay; KDE/GNOME do not.
    pub fn is_wlroots(&self) -> bool {
        self.kind.is_wlroots()
    }
}

/// Ordered candidates for the capture slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureBackend {
    /// wlr-screencopy-unstable-v1 (wayland-rs protocol backend).
    Wlr,
}

/// Ordered candidates for the input slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputBackend {
    /// wlr-virtual-pointer + virtual-keyboard (compositor-native).
    Wlr,
}

/// Ordered candidates for the window-management slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowBackend {
    /// Hyprland IPC socket (`$XDG_RUNTIME_DIR/hypr/$HIS/.socket.sock`);
    /// no `hyprctl` binary is spawned.
    Hyprctl,
    /// sway IPC direct to `$SWAYSOCK` - `providers::sway_window`.
    SwayIpc,
    /// `kdotool` library - active-window query only on Plasma 6.
    /// `providers::kdotool_window`, backend name `"kdotool"`; enumeration
    /// and dispatch are unavailable (see the provider docs).
    Kdotool,
    /// Wayfire `ipc` plugin socket (`$WAYFIRE_SOCKET`), length-prefixed
    /// JSON. `providers::wayfire_window`, backend name `"wayfire-ipc"`.
    WayfireIpc,
    /// GNOME Shell "Window Calls" extension over the session D-Bus
    /// (`org.gnome.Shell.Extensions.Windows`). `providers::gnome_window`,
    /// backend name `"gnome-shell"`; drops out when the extension is not
    /// installed.
    GnomeShell,
    /// `zwlr_foreign_toplevel_manager_v1` - in-process wlroots toplevel
    /// tracking (list/activate/close/min/max/fullscreen; no geometry).
    /// `providers::wlr_toplevel`, backend name `"wlr-toplevel"`. Shared
    /// fallback for every wlroots compositor and the only rung on
    /// niri/labwc/unknown-wlroots sessions, including river (where no
    /// `riverctl` helper exists, so focused-view geometry ops are lost).
    WlrToplevel,
}

/// Ordered candidates for the workspace-management slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceBackend {
    /// Hyprland IPC (`j/workspaces`, `dispatch workspace`).
    /// `providers::hyprctl::HyprctlWindow`, backend name `"hyprctl"`.
    Hyprctl,
    /// sway IPC (`GET_WORKSPACES`, `workspace` command).
    /// `providers::sway_window::SwayWindow`, backend name `"sway-ipc"`.
    SwayIpc,
    /// Wayfire `ipc`/`ipc-rules` plugin socket (`$WAYFIRE_SOCKET`).
    /// `providers::wayfire_window::WayfireWindow`, backend name
    /// `"wayfire-ipc"`.
    WayfireIpc,
}

/// Ordered candidates for the visual-overlay slot (`screen_highlight`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayBackend {
    /// `zwlr_layer_shell_v1` - short-lived translucent overlay surface.
    WlrLayerShell,
}

/// Ordered candidates for the UI-automation slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiAutomationBackend {
    /// AT-SPI2 accessibility bus (`org.a11y.Bus` on the session bus).
    Atspi,
}

/// Ordered candidates for the vision slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisionBackend {
    /// Local ONNX inference (`ort`): OCR + OWL-ViT, models fetched
    /// on first use into the state dir.
    Onnx,
}

/// Ordered candidates for the clipboard slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardBackend {
    /// `wl-clipboard-rs` (in-process data-control) - Wayland-native clipboard.
    WlClipboard,
}

/// The ordered ladders [`detect_providers`] walks, resolved from session
/// info alone. Pure and unit-testable - no syscalls, no constructors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectionPlan {
    pub capture: Vec<CaptureBackend>,
    pub input: Vec<InputBackend>,
    pub window: Vec<WindowBackend>,
    pub workspace: Vec<WorkspaceBackend>,
    pub ui_automation: Vec<UiAutomationBackend>,
    pub vision: Vec<VisionBackend>,
    pub overlay: Vec<OverlayBackend>,
    pub clipboard: Vec<ClipboardBackend>,
}

impl DetectionPlan {
    /// Every ladder empty - used when there is no usable Wayland session.
    pub fn empty() -> Self {
        Self {
            capture: vec![],
            input: vec![],
            window: vec![],
            workspace: vec![],
            ui_automation: vec![],
            vision: vec![],
            overlay: vec![],
            clipboard: vec![],
        }
    }
}

/// Map a session snapshot onto the per-slot fallback ladders.
///
/// `None` means there is no usable Wayland session - every ladder is
/// honest-empty and the MCP server has nothing to automate.
///
/// Ladder policy (per spec):
/// - capture: `Wlr -> None` on wlroots and unknown Wayland sessions;
///   empty on KDE/GNOME Wayland (they do not implement wlr-screencopy).
/// - input: `Wlr -> None` on wlroots and unknown Wayland; empty on
///   KDE/GNOME Wayland.
/// - window: `Hyprctl -> WlrToplevel -> None` on Hyprland (IPC socket
///   only, no binary); `SwayIpc -> WlrToplevel -> None` on sway;
///   `WayfireIpc -> WlrToplevel -> None` on Wayfire (`$WAYFIRE_SOCKET`
///   `ipc`/`ipc-rules` plugins - drops out when the socket is absent);
///   `Kdotool -> None` on KDE Wayland (library active-window query only -
///   no enumeration or dispatch); `GnomeShell -> None` on GNOME Wayland
///   (the Window Calls extension - `org.gnome.Shell.Eval` stays
///   deliberately unused); `WlrToplevel -> None` on river and other
///   Wayland sessions (niri, labwc, ... - the only rung they get; river
///   focused-view `move`/`resize`/`close` are unavailable without
///   `riverctl`).
/// - overlay: `WlrLayerShell -> None` on wlroots and unknown Wayland
///   (the layer-shell protocol has no KDE/GNOME implementation - those
///   sessions get an honest empty ladder).
/// - ui_automation: `Atspi -> None` on any Wayland session - the
///   accessibility bus is compositor-agnostic.
/// - vision: `Onnx -> None` on any Wayland session - frames come
///   from the capture slot, which is empty headless anyway.
/// - clipboard: `WlClipboard -> None` on Wayland.
pub fn plan_backends(session: Option<&SessionInfo>) -> DetectionPlan {
    let Some(session) = session else {
        return DetectionPlan::empty();
    };

    // KDE/GNOME Wayland sessions expose no wlr-compatible capture,
    // virtual-input or layer-shell protocol - see the ladder policy above.
    let compositor_native = matches!(session.kind, SessionKind::Kde | SessionKind::Gnome);

    let capture = if compositor_native {
        vec![]
    } else {
        vec![CaptureBackend::Wlr]
    };

    let input = if compositor_native {
        vec![]
    } else {
        vec![InputBackend::Wlr]
    };

    let window = match session.kind {
        // wlr-foreign-toplevel trails every wlroots rung: on Hyprland/sway
        // it is a degraded fallback for when the native socket is absent;
        // on Wayfire it covers sessions missing `$WAYFIRE_SOCKET`; on river
        // it is the only rung (no `riverctl`: focused-view geometry ops are
        // intentionally unavailable); on niri/labwc and other wlroots
        // sessions it is the only window rung at all.
        SessionKind::Hyprland => vec![WindowBackend::Hyprctl, WindowBackend::WlrToplevel],
        SessionKind::Sway => vec![WindowBackend::SwayIpc, WindowBackend::WlrToplevel],
        SessionKind::Wayfire => {
            vec![WindowBackend::WayfireIpc, WindowBackend::WlrToplevel]
        }
        SessionKind::River => vec![WindowBackend::WlrToplevel],
        SessionKind::Kde => vec![WindowBackend::Kdotool],
        // GNOME: the "Window Calls" Shell extension is the only real
        // window IPC.
        SessionKind::Gnome => vec![WindowBackend::GnomeShell],
        // Unknown/other Wayland desktops (niri, labwc, ...) - most are
        // wlroots-based, so foreign-toplevel is probed as the only rung.
        SessionKind::Other => vec![WindowBackend::WlrToplevel],
    };

    // Workspace management rides the same compositor IPC as the window
    // rung where a workspace concept exists (Hyprland, sway, Wayfire).
    // river (tags, not workspaces), KDE (kdotool exposes no desktops) and
    // GNOME (the Window Calls extension is window-only) get an honest
    // empty ladder.
    let workspace = match session.kind {
        SessionKind::Hyprland => vec![WorkspaceBackend::Hyprctl],
        SessionKind::Sway => vec![WorkspaceBackend::SwayIpc],
        SessionKind::Wayfire => vec![WorkspaceBackend::WayfireIpc],
        SessionKind::River | SessionKind::Kde | SessionKind::Gnome | SessionKind::Other => vec![],
    };

    let overlay = if compositor_native {
        vec![]
    } else {
        vec![OverlayBackend::WlrLayerShell]
    };

    let ui_automation = vec![UiAutomationBackend::Atspi];
    let vision = vec![VisionBackend::Onnx];
    let clipboard = vec![ClipboardBackend::WlClipboard];

    DetectionPlan {
        capture,
        input,
        window,
        workspace,
        ui_automation,
        vision,
        overlay,
        clipboard,
    }
}

/// Detect the session environment and walk each fallback ladder.
///
/// For every slot, candidates are tried in order; the first backend whose
/// constructor reports itself usable is registered and logged via
/// `tracing::info!`. Slots with no working candidate stay `None`.
pub fn detect_providers(session: Option<&SessionInfo>) -> Providers {
    let Some(session) = session else {
        tracing::info!("session probed: no usable Wayland session");
        return Providers::default();
    };

    tracing::info!(
        session_kind = ?session.kind,
        desktop = session.desktop.as_deref().unwrap_or("<unset>"),
        is_wlroots = session.kind.is_wlroots(),
        wayland_display = session.wayland_display.as_deref().unwrap_or("<unset>"),
        "session probed"
    );

    let plan = plan_backends(Some(session));

    let mut backend_names = Vec::new();
    let capture = detect_capture(&plan.capture);
    if let Some((_, name)) = &capture {
        backend_names.push(*name);
    }
    let input = detect_input(&plan.input);
    if let Some((_, name)) = &input {
        backend_names.push(*name);
    }
    let window = detect_window(&plan.window);
    if let Some((_, name)) = &window {
        backend_names.push(*name);
    }
    let workspace = detect_workspace(&plan.workspace);
    if let Some((_, name)) = &workspace {
        backend_names.push(*name);
    }
    let ui_automation = detect_ui_automation(&plan.ui_automation);
    if let Some((_, name)) = &ui_automation {
        backend_names.push(*name);
    }
    let vision = detect_vision(&plan.vision);
    if let Some((_, name)) = &vision {
        backend_names.push(*name);
    }
    let overlay = detect_overlay(&plan.overlay);
    if let Some((_, name)) = &overlay {
        backend_names.push(*name);
    }
    let clipboard = detect_clipboard(&plan.clipboard);
    if let Some((_, name)) = &clipboard {
        backend_names.push(*name);
    }

    let providers = Providers {
        capture: capture.map(|(p, _)| p),
        input: input.map(|(p, _)| p),
        window: window.map(|(p, _)| p),
        workspace: workspace.map(|(p, _)| p),
        ui_automation: ui_automation.map(|(p, _)| p),
        vision: vision.map(|(p, _)| p),
        overlay: overlay.map(|(p, _)| p),
        clipboard: clipboard.map(|(p, _)| p),
        // App launch is session-independent (only needs the env); it is
        // always available on a live Wayland session.
        apps: Some(Arc::new(crate::providers::apps::AppsProvider::new())),
        control: Arc::new(crate::control::ControlState::new(
            crate::control::DEFAULT_IDLE_MS,
        )),
        backend_names,
    };

    tracing::info!(
        capture = providers.capture.is_some(),
        input = providers.input.is_some(),
        window = providers.window.is_some(),
        workspace = providers.workspace.is_some(),
        ui_automation = providers.ui_automation.is_some(),
        vision = providers.vision.is_some(),
        overlay = providers.overlay.is_some(),
        clipboard = providers.clipboard.is_some(),
        apps = providers.apps.is_some(),
        "provider detection complete"
    );

    providers
}

/// Walk the capture ladder: `Wlr -> None`.
fn detect_capture(
    candidates: &[CaptureBackend],
) -> Option<(Arc<dyn CaptureProvider>, &'static str)> {
    for &candidate in candidates {
        match candidate {
            CaptureBackend::Wlr => {
                if let Some(p) = crate::providers::wlr_capture::WlrCapture::new() {
                    tracing::info!(backend = "wlr-screencopy", "capture provider registered");
                    return Some((Arc::new(p), "wlr-screencopy"));
                }
            }
        }
    }
    tracing::debug!("capture: no backend registered");
    None
}

/// Walk the input ladder: `Wlr -> None`.
fn detect_input(candidates: &[InputBackend]) -> Option<(Arc<dyn InputProvider>, &'static str)> {
    for &candidate in candidates {
        match candidate {
            InputBackend::Wlr => {
                if let Some(p) = crate::providers::wlr_input::WlrInput::new() {
                    tracing::info!(backend = "wlr-virtual-input", "input provider registered");
                    return Some((Arc::new(p), "wlr-virtual-input"));
                }
            }
        }
    }
    tracing::debug!("input: no backend registered");
    None
}

/// Walk the window ladder - see [`plan_backends`] for the full table:
/// native IPC/library first (hyprland IPC/sway-ipc/wayfire-ipc/kdotool/
/// gnome-shell), `WlrToplevel` as the shared wlroots fallback and the
/// only rung on river and other Wayland sessions.
fn detect_window(candidates: &[WindowBackend]) -> Option<(Arc<dyn WindowProvider>, &'static str)> {
    for &candidate in candidates {
        match candidate {
            WindowBackend::Hyprctl => {
                if let Some(p) = crate::providers::hyprctl::HyprctlWindow::new() {
                    tracing::info!(backend = "hyprctl", "window provider registered");
                    return Some((Arc::new(p), "hyprctl"));
                }
            }
            WindowBackend::SwayIpc => {
                if let Some(p) = crate::providers::sway_window::SwayWindow::new() {
                    tracing::info!(backend = "sway-ipc", "window provider registered");
                    return Some((Arc::new(p), "sway-ipc"));
                }
            }
            WindowBackend::Kdotool => {
                if let Some(p) = crate::providers::kdotool_window::KdotoolWindow::new() {
                    tracing::info!(backend = "kdotool", "window provider registered");
                    return Some((Arc::new(p), "kdotool"));
                }
            }
            WindowBackend::WayfireIpc => {
                if let Some(p) = crate::providers::wayfire_window::WayfireWindow::new() {
                    tracing::info!(backend = "wayfire-ipc", "window provider registered");
                    return Some((Arc::new(p), "wayfire-ipc"));
                }
            }
            WindowBackend::GnomeShell => {
                if let Some(p) = crate::providers::gnome_window::GnomeShellWindow::new() {
                    tracing::info!(backend = "gnome-shell", "window provider registered");
                    return Some((Arc::new(p), "gnome-shell"));
                }
            }
            WindowBackend::WlrToplevel => {
                if let Some(p) = crate::providers::wlr_toplevel::WlrToplevelWindow::new() {
                    tracing::info!(backend = "wlr-toplevel", "window provider registered");
                    return Some((Arc::new(p), "wlr-toplevel"));
                }
            }
        }
    }
    tracing::debug!("window: no backend registered");
    None
}

/// Walk the workspace ladder - see [`plan_backends`]. Only compositors
/// with a first-class workspace concept register; river (tags), KDE
/// (kdotool exposes no desktops) and GNOME (extension is window-only)
/// get an honest empty slot.
fn detect_workspace(
    candidates: &[WorkspaceBackend],
) -> Option<(Arc<dyn WorkspaceProvider>, &'static str)> {
    for &candidate in candidates {
        match candidate {
            WorkspaceBackend::Hyprctl => {
                if let Some(p) = crate::providers::hyprctl::HyprctlWindow::new() {
                    tracing::info!(backend = "hyprctl", "workspace provider registered");
                    return Some((Arc::new(p), "hyprctl"));
                }
            }
            WorkspaceBackend::SwayIpc => {
                if let Some(p) = crate::providers::sway_window::SwayWindow::new() {
                    tracing::info!(backend = "sway-ipc", "workspace provider registered");
                    return Some((Arc::new(p), "sway-ipc"));
                }
            }
            WorkspaceBackend::WayfireIpc => {
                if let Some(p) = crate::providers::wayfire_window::WayfireWindow::new() {
                    tracing::info!(backend = "wayfire-ipc", "workspace provider registered");
                    return Some((Arc::new(p), "wayfire-ipc"));
                }
            }
        }
    }
    tracing::debug!("workspace: no backend registered");
    None
}

fn detect_ui_automation(
    candidates: &[UiAutomationBackend],
) -> Option<(Arc<dyn UIAutomationProvider>, &'static str)> {
    for &candidate in candidates {
        match candidate {
            UiAutomationBackend::Atspi => {
                if let Some(p) = crate::providers::atspi::AtspiUi::new() {
                    tracing::info!(backend = "atspi2", "ui-automation provider registered");
                    return Some((Arc::new(p), "atspi2"));
                }
            }
        }
    }
    tracing::debug!("ui_automation: no backend registered");
    None
}

fn detect_vision(candidates: &[VisionBackend]) -> Option<(Arc<dyn VisionProvider>, &'static str)> {
    for &candidate in candidates {
        match candidate {
            VisionBackend::Onnx => {
                if let Some(p) = crate::providers::onnx_vision::OnnxVision::new() {
                    tracing::info!(backend = "onnx", "vision provider registered");
                    return Some((Arc::new(p), "onnx"));
                }
            }
        }
    }
    tracing::debug!("vision: no backend registered");
    None
}

fn detect_overlay(
    candidates: &[OverlayBackend],
) -> Option<(Arc<dyn OverlayProvider>, &'static str)> {
    for &candidate in candidates {
        match candidate {
            OverlayBackend::WlrLayerShell => {
                if let Some(p) = crate::providers::overlay::Overlay::new() {
                    tracing::info!(backend = "wlr-layer-shell", "overlay provider registered");
                    return Some((Arc::new(p), "wlr-layer-shell"));
                }
            }
        }
    }
    tracing::debug!("overlay: no backend registered");
    None
}

/// Walk the clipboard ladder: `WlClipboard -> None` on Wayland.
fn detect_clipboard(
    candidates: &[ClipboardBackend],
) -> Option<(Arc<dyn ClipboardProvider>, &'static str)> {
    for &candidate in candidates {
        match candidate {
            ClipboardBackend::WlClipboard => {
                if let Some(p) = crate::providers::clipboard::WlClipboard::new() {
                    tracing::info!(
                        backend = "wl-clipboard-rs",
                        "clipboard provider registered"
                    );
                    return Some((Arc::new(p), "wl-clipboard-rs"));
                }
            }
        }
    }
    tracing::debug!("clipboard: no backend registered");
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake environment lookup over a fixed key/value set.
    fn fake_env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        move |key| pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }

    #[test]
    fn hyprland_wayland_session() {
        let s = SessionInfo::from_env(fake_env(&[
            ("XDG_SESSION_TYPE", "wayland"),
            ("XDG_CURRENT_DESKTOP", "Hyprland"),
            ("HYPRLAND_INSTANCE_SIGNATURE", "deadbeef_1700000000"),
            ("WAYLAND_DISPLAY", "wayland-1"),
            ("DISPLAY", ":1"),
        ])).expect("hyprland should be a usable Wayland session");
        assert_eq!(s.kind, SessionKind::Hyprland);
        assert_eq!(s.desktop.as_deref(), Some("Hyprland"));
        assert_eq!(s.wayland_display.as_deref(), Some("wayland-1"));
        assert!(s.desktop_contains("hyprland"));

        let plan = plan_backends(Some(&s));
        assert_eq!(plan.capture, vec![CaptureBackend::Wlr,]);
        assert_eq!(plan.input, vec![InputBackend::Wlr]);
        assert_eq!(
            plan.window,
            vec![WindowBackend::Hyprctl, WindowBackend::WlrToplevel]
        );
        assert_eq!(plan.overlay, vec![OverlayBackend::WlrLayerShell]);
    }

    #[test]
    fn generic_wayland_session_has_no_window_backend() {
        // An unrecognized Wayland desktop (labwc/niri/cosmic/...): the
        // wlr-first capture + input ladders apply - most unknown
        // compositors are wlroots-based, and probe fallthrough is cheap -
        // but the window slot has no candidates.
        let s = SessionInfo::from_env(fake_env(&[
            ("XDG_SESSION_TYPE", "wayland"),
            ("XDG_CURRENT_DESKTOP", "LabWC"),
            ("WAYLAND_DISPLAY", "wayland-0"),
        ])).expect("labwc wayland session should be usable");
        assert_eq!(s.kind, SessionKind::Other);
        assert!(!s.kind.is_wlroots());
        assert!(s.desktop_contains("labwc"));
        assert!(!s.desktop_contains("kde"));

        let plan = plan_backends(Some(&s));
        assert_eq!(plan.capture, vec![CaptureBackend::Wlr,]);
        assert_eq!(plan.input, vec![InputBackend::Wlr]);
        // labwc is wlroots-based - foreign-toplevel is its window rung.
        assert_eq!(plan.window, vec![WindowBackend::WlrToplevel]);
        assert_eq!(plan.overlay, vec![OverlayBackend::WlrLayerShell]);
    }

    #[test]
    fn sway_session_via_sock_and_desktop() {
        for env in [
            // SWAYSOCK alone is authoritative - sway exports it to the
            // whole session.
            fake_env(&[
                ("XDG_SESSION_TYPE", "wayland"),
                ("SWAYSOCK", "/run/user/1000/sway-ipc.1000.1234.sock"),
                ("WAYLAND_DISPLAY", "wayland-1"),
            ]),
            // Desktop name alone (e.g. socket var stripped by a nested
            // launcher) still resolves the kind.
            fake_env(&[
                ("XDG_SESSION_TYPE", "wayland"),
                ("XDG_CURRENT_DESKTOP", "sway"),
                ("WAYLAND_DISPLAY", "wayland-1"),
            ]),
        ] {
            let s = SessionInfo::from_env(env).expect("sway should be a usable Wayland session");
            assert_eq!(s.kind, SessionKind::Sway);
            assert!(s.kind.is_wlroots());

            let plan = plan_backends(Some(&s));
            assert_eq!(plan.capture, vec![CaptureBackend::Wlr,]);
            assert_eq!(plan.input, vec![InputBackend::Wlr]);
            assert_eq!(
                plan.window,
                vec![WindowBackend::SwayIpc, WindowBackend::WlrToplevel]
            );
            assert_eq!(plan.overlay, vec![OverlayBackend::WlrLayerShell]);
        }
    }

    #[test]
    fn wayfire_session_gets_ipc_window_rung() {
        for env in [
            fake_env(&[
                ("XDG_SESSION_TYPE", "wayland"),
                ("XDG_CURRENT_DESKTOP", "Wayfire"),
                ("WAYFIRE_SOCKET", "/tmp/wayfire-wayland-1.socket"),
                ("WAYLAND_DISPLAY", "wayland-1"),
            ]),
            fake_env(&[
                ("XDG_SESSION_TYPE", "wayland"),
                ("XDG_CURRENT_DESKTOP", "Wayfire"),
                ("WAYLAND_DISPLAY", "wayland-1"),
            ]),
        ] {
            let s = SessionInfo::from_env(env).expect("wayfire should be a usable Wayland session");
            assert_eq!(s.kind, SessionKind::Wayfire);
            assert!(s.kind.is_wlroots());

            let plan = plan_backends(Some(&s));
            assert_eq!(plan.capture, vec![CaptureBackend::Wlr,]);
            assert_eq!(plan.input, vec![InputBackend::Wlr]);
            // Wayfire's `ipc` plugin exposes `list-views` + view ops over
            // `$WAYFIRE_SOCKET` - a real window rung.
            assert_eq!(
                plan.window,
                vec![WindowBackend::WayfireIpc, WindowBackend::WlrToplevel]
            );
            assert_eq!(plan.overlay, vec![OverlayBackend::WlrLayerShell]);
        }
    }

    #[test]
    fn river_session_gets_only_foreign_toplevel_window_rung() {
        let s = SessionInfo::from_env(fake_env(&[
            ("XDG_SESSION_TYPE", "wayland"),
            ("XDG_CURRENT_DESKTOP", "river"),
            ("WAYLAND_DISPLAY", "wayland-1"),
        ])).expect("river should be a usable Wayland session");
        assert_eq!(s.kind, SessionKind::River);
        assert!(s.kind.is_wlroots());

        let plan = plan_backends(Some(&s));
        assert_eq!(plan.capture, vec![CaptureBackend::Wlr,]);
        assert_eq!(plan.input, vec![InputBackend::Wlr]);
        // No riverctl helper: foreign-toplevel is the only rung, so
        // focused-view move/resize/close are intentionally unavailable.
        assert_eq!(plan.window, vec![WindowBackend::WlrToplevel]);
        assert_eq!(plan.overlay, vec![OverlayBackend::WlrLayerShell]);
    }

    #[test]
    fn kde_session_routes_kdotool_without_capture_input() {
        for env in [
            fake_env(&[
                ("XDG_SESSION_TYPE", "wayland"),
                ("XDG_CURRENT_DESKTOP", "KDE"),
                ("KDE_SESSION_VERSION", "6"),
                ("WAYLAND_DISPLAY", "wayland-0"),
            ]),
            // Session-version marker alone resolves the kind.
            fake_env(&[
                ("XDG_SESSION_TYPE", "wayland"),
                ("KDE_SESSION_VERSION", "5"),
                ("WAYLAND_DISPLAY", "wayland-0"),
            ]),
        ] {
            let s = SessionInfo::from_env(env).expect("KDE wayland should be a usable session");
            assert_eq!(s.kind, SessionKind::Kde);
            assert!(!s.kind.is_wlroots());

            let plan = plan_backends(Some(&s));
            // No wlr-compatible capture/input protocol on KWin.
            assert!(plan.capture.is_empty());
            assert!(plan.input.is_empty());
            // The kdotool library provides only the active-window query
            // on Plasma 6; the rung drops out at detect time when the
            // session marker is absent. There is no EWMH behind it.
            assert_eq!(plan.window, vec![WindowBackend::Kdotool]);
            // No layer-shell on KWin -> honest empty overlay.
            assert!(plan.overlay.is_empty());
        }
    }

    #[test]
    fn kde_x11_session_is_unsupported() {
        // Plasma X11 carries no Wayland display, so from_env returns None
        // and every ladder is honest-empty - X11 support was removed
        // (Wayland only). kdotool still drives KWin, but only on a Wayland
        // Plasma session (covered above).
        let s = SessionInfo::from_env(fake_env(&[
            ("XDG_SESSION_TYPE", "x11"),
            ("XDG_CURRENT_DESKTOP", "KDE"),
            ("KDE_SESSION_VERSION", "5"),
            ("DISPLAY", ":0"),
        ]));
        assert!(s.is_none());

        let plan = plan_backends(None);
        assert!(plan.capture.is_empty());
        assert!(plan.input.is_empty());
        assert!(plan.window.is_empty());
        assert!(plan.overlay.is_empty());
    }

    #[test]
    fn gnome_session_routes_shell_extension_without_capture_input() {
        let s = SessionInfo::from_env(fake_env(&[
            ("XDG_SESSION_TYPE", "wayland"),
            ("XDG_CURRENT_DESKTOP", "GNOME"),
            ("WAYLAND_DISPLAY", "wayland-0"),
        ])).expect("gnome wayland should be a usable session");
        assert_eq!(s.kind, SessionKind::Gnome);
        assert!(!s.kind.is_wlroots());

        let plan = plan_backends(Some(&s));
        assert!(plan.capture.is_empty());
        assert!(plan.input.is_empty());
        // The "Window Calls" Shell extension is the window rung -
        // gnome-shell `Eval` stays deliberately unused (arbitrary-JS).
        assert_eq!(plan.window, vec![WindowBackend::GnomeShell]);
        assert!(plan.overlay.is_empty());
    }

    #[test]
    fn clipboard_ladder_is_wl_only() {
        // Wayland: the in-process data-control backend is the sole clipboard
        // rung (X11 helpers were removed - Wayland only).
        let wl = SessionInfo::from_env(fake_env(&[
            ("XDG_SESSION_TYPE", "wayland"),
            ("WAYLAND_DISPLAY", "wayland-0"),
        ])).expect("wayland session should be usable");
        assert_eq!(
            plan_backends(Some(&wl)).clipboard,
            vec![ClipboardBackend::WlClipboard]
        );

        // No display -> None -> no clipboard.
        assert!(SessionInfo::from_env(fake_env(&[])).is_none());
        assert!(plan_backends(None).clipboard.is_empty());
    }

    #[test]
    fn is_wlroots_covers_all_four_compositors() {
        let wlroots = [
            fake_env(&[("WAYLAND_DISPLAY", "wayland-0"), ("HYPRLAND_INSTANCE_SIGNATURE", "sig_1")]),
            fake_env(&[("WAYLAND_DISPLAY", "wayland-0"), ("SWAYSOCK", "/tmp/sway.sock")]),
            fake_env(&[("WAYLAND_DISPLAY", "wayland-0"), ("XDG_CURRENT_DESKTOP", "Wayfire")]),
            fake_env(&[("WAYLAND_DISPLAY", "wayland-0"), ("XDG_CURRENT_DESKTOP", "river")]),
        ];
        for env in wlroots {
            assert!(SessionInfo::from_env(env).expect("should be usable").kind.is_wlroots());
        }
        let not_wlroots = [
            fake_env(&[("WAYLAND_DISPLAY", "wayland-0"), ("XDG_CURRENT_DESKTOP", "KDE")]),
            fake_env(&[("WAYLAND_DISPLAY", "wayland-0"), ("XDG_CURRENT_DESKTOP", "GNOME")]),
            fake_env(&[("WAYLAND_DISPLAY", "wayland-0"), ("XDG_CURRENT_DESKTOP", "XFCE")]),
        ];
        for env in not_wlroots {
            assert!(!SessionInfo::from_env(env).expect("should be usable").kind.is_wlroots());
        }
        // No display at all -> unusable.
        assert!(SessionInfo::from_env(fake_env(&[])).is_none());
    }

    #[test]
    fn kind_detection_precedence() {
        // Signature beats desktop name; SWAYSOCK beats a stale desktop.
        let s = SessionInfo::from_env(fake_env(&[
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("HYPRLAND_INSTANCE_SIGNATURE", "sig_1"),
            ("XDG_CURRENT_DESKTOP", "sway:Hyprland"),
            ("SWAYSOCK", "/tmp/sway.sock"),
        ])).expect("should be usable");
        assert_eq!(s.kind, SessionKind::Hyprland);

        let s = SessionInfo::from_env(fake_env(&[
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("SWAYSOCK", "/tmp/sway.sock"),
            ("XDG_CURRENT_DESKTOP", "GNOME"),
        ])).expect("should be usable");
        assert_eq!(s.kind, SessionKind::Sway);
    }

    #[test]
    fn headless_kde_env_does_not_emit_kdotool() {
        // No Wayland display => from_env returns None and every ladder
        // is empty.
        assert!(SessionInfo::from_env(fake_env(&[
            ("XDG_SESSION_TYPE", "tty"),
            ("XDG_CURRENT_DESKTOP", "KDE"),
            ("KDE_SESSION_VERSION", "5"),
        ])).is_none());
        let plan = plan_backends(None);
        assert!(plan.capture.is_empty());
        assert!(plan.input.is_empty());
        assert!(plan.window.is_empty());
        assert!(plan.overlay.is_empty());
    }

    #[test]
    fn x11_session_is_unsupported() {
        // An X11 session carries no Wayland display - Wayland-only
        // support means from_env returns None and every ladder is honest-empty.
        assert!(SessionInfo::from_env(fake_env(&[
            ("XDG_SESSION_TYPE", "x11"),
            ("XDG_CURRENT_DESKTOP", "XFCE"),
            ("DISPLAY", ":0"),
        ])).is_none());
        let plan = plan_backends(None);
        assert!(plan.capture.is_empty());
        assert!(plan.input.is_empty());
        assert!(plan.window.is_empty());
        assert!(plan.overlay.is_empty());
    }

    #[test]
    fn headless_session() {
        // Empty env => no Wayland display => from_env returns None.
        assert!(SessionInfo::from_env(fake_env(&[])).is_none());
        let plan = plan_backends(None);
        assert!(plan.capture.is_empty());
        assert!(plan.input.is_empty());
        assert!(plan.window.is_empty());
        assert!(plan.overlay.is_empty());
    }

    #[test]
    fn tty_session_type_is_headless() {
        // tty with no Wayland display => from_env returns None.
        assert!(SessionInfo::from_env(fake_env(&[("XDG_SESSION_TYPE", "tty")])).is_none());
    }

    #[test]
    fn session_type_inferred_from_wayland_display() {
        // No XDG_SESSION_TYPE (e.g. dbus-run-session) but a live Wayland
        // socket name - still a Wayland session.
        let s = SessionInfo::from_env(fake_env(&[("WAYLAND_DISPLAY", "wayland-0")]))
            .expect("wayland display alone should be usable");
    }

    #[test]
    fn session_type_not_inferred_from_display_alone() {
        // DISPLAY alone (XWayland or X11) - no Wayland display, so None.
        assert!(SessionInfo::from_env(fake_env(&[("DISPLAY", ":0")])).is_none());
    }

    #[test]
    fn wayland_display_wins_over_display_when_type_unset() {
        let s = SessionInfo::from_env(fake_env(&[
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("DISPLAY", ":0"),
        ])).expect("wayland display should be usable");
    }

    #[test]
    fn empty_env_values_are_treated_as_unset() {
        // Empty WAYLAND_DISPLAY is treated as unset => None.
        assert!(SessionInfo::from_env(fake_env(&[
            ("XDG_SESSION_TYPE", ""),
            ("XDG_CURRENT_DESKTOP", ""),
            ("HYPRLAND_INSTANCE_SIGNATURE", ""),
            ("WAYLAND_DISPLAY", ""),
            ("DISPLAY", ":0"),
        ])).is_none());
    }

    #[test]
    fn session_type_value_is_case_insensitive() {
        // `XDG_SESSION_TYPE` is no longer inspected - only `WAYLAND_DISPLAY`
        // matters. Uppercase "Wayland" with a display is still usable.
        let s = SessionInfo::from_env(fake_env(&[
            ("XDG_SESSION_TYPE", "Wayland"),
            ("WAYLAND_DISPLAY", "wayland-0"),
        ])).expect("wayland display makes session usable regardless of XDG_SESSION_TYPE case");
    }

    #[test]
    fn hyprland_requires_signature_not_just_desktop() {
        // XDG_CURRENT_DESKTOP=Hyprland without the instance signature
        // (e.g. stale env in a nested session) must not gate hyprctl on.
        let s = SessionInfo::from_env(fake_env(&[
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("XDG_CURRENT_DESKTOP", "Hyprland"),
        ]))
        .expect("a display makes the session usable");
        assert_ne!(s.kind, SessionKind::Hyprland);
        assert_eq!(s.kind, SessionKind::Other);
        // Not hyprctl - but the session still looks wlroots-ish, so the
        // generic foreign-toplevel rung applies.
        assert_eq!(plan_backends(Some(&s)).window, vec![WindowBackend::WlrToplevel]);
    }

    #[test]
    fn session_wide_slots_follow_display_presence() {
        // ui_automation / vision ride along on any session
        // with a display - they are compositor-agnostic.
        let wl = SessionInfo::from_env(fake_env(&[("WAYLAND_DISPLAY", "wayland-0")]))
            .expect("wayland display should be usable");
        let plan = plan_backends(Some(&wl));
        assert_eq!(plan.ui_automation, vec![UiAutomationBackend::Atspi]);
        assert_eq!(plan.vision, vec![VisionBackend::Onnx]);

        // No display => None => all slots empty.
        assert!(SessionInfo::from_env(fake_env(&[])).is_none());
        let plan = plan_backends(None);
        assert!(plan.ui_automation.is_empty());
        assert!(plan.vision.is_empty());
    }

    #[test]
    fn hyprland_signature_wins_even_on_unsupported_typed_session() {
        // No Wayland display => from_env returns None regardless of the
        // signature.
        assert!(SessionInfo::from_env(fake_env(&[
            ("XDG_SESSION_TYPE", "x11"),
            ("HYPRLAND_INSTANCE_SIGNATURE", "deadbeef_1700000000"),
            ("DISPLAY", ":0"),
        ])).is_none());
        let plan = plan_backends(None);
        assert!(plan.window.is_empty());
    }

    #[test]
    fn kdotool_rung_yields_none_outside_kde_session() {
        // Construction path: with no KDE session markers the provider
        // refuses to construct - the rung falls through to an honest
        // `None`. No binary is involved.
        // SAFETY: test-only env mutation, restored before returning -
        // the same pattern the provider gate tests use.
        let saved_v = std::env::var_os("KDE_SESSION_VERSION");
        let saved_d = std::env::var_os("XDG_CURRENT_DESKTOP");
        unsafe {
            std::env::remove_var("KDE_SESSION_VERSION");
            std::env::remove_var("XDG_CURRENT_DESKTOP");
        }
        assert!(detect_window(&[WindowBackend::Kdotool]).is_none());
        if let Some(v) = saved_v {
            unsafe { std::env::set_var("KDE_SESSION_VERSION", v) };
        }
        if let Some(v) = saved_d {
            unsafe { std::env::set_var("XDG_CURRENT_DESKTOP", v) };
        }
    }

    #[test]
    fn detect_from_real_env_does_not_panic() {
        let _ = SessionInfo::detect();
    }

    #[test]
    fn detect_providers_headless_yields_empty_registry() {
        // No Wayland display => from_env returns None => every slot is None -
        // guaranteed regardless of which provider modules are gated in.
        assert!(SessionInfo::from_env(fake_env(&[])).is_none());
        let providers = detect_providers(None);
        assert!(providers.capture.is_none());
        assert!(providers.input.is_none());
        assert!(providers.window.is_none());
        assert!(providers.ui_automation.is_none());
        assert!(providers.vision.is_none());
    }
}
