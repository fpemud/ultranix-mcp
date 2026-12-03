//! Provider traits - the dependency-injection contract every backend
//! implements. Mirrors the sibling `ultrawin-mcp` pattern: each provider is
//! held as `Option<Arc<dyn Trait>>`, fully mockable in tests, and tools
//! degrade to typed `ProviderUnavailable` errors when a backend is `None`.

use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::control::ControlState;

/// A screen-space rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// A captured frame, encoded as PNG bytes (callers base64-encode for MCP).
#[derive(Debug, Clone)]
pub struct Frame {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// A single detected word/icon from the vision pipeline.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Detection {
    pub text: String,
    pub rect: Rect,
    pub confidence: f32,
}

/// One match from [`UIAutomationProvider::find_elements`]: whatever
/// accessibility metadata the backend can supply plus the bounding rect.
/// `name`/`role` are `""` and `states` empty when the backend reports
/// geometry only.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ElementMatch {
    pub name: String,
    pub role: String,
    pub states: Vec<String>,
    pub bounds: Rect,
}

/// A window record returned by [`WindowProvider`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowInfo {
    /// Compositor address/identifier (e.g. Hyprland `address`).
    pub id: String,
    pub title: String,
    pub class: String,
    pub workspace: i32,
    pub rect: Rect,
    pub focused: bool,
    /// Floating (vs tiled) state - `None` when the backend can't report it.
    pub floating: Option<bool>,
    /// Fullscreen state - `None` when the backend can't report it.
    pub fullscreen: Option<bool>,
    /// Owning process id - `None` when the backend can't report it.
    pub pid: Option<i64>,
    /// Monitor/output index or id - `None` when the backend can't report it.
    pub monitor: Option<i64>,
}

/// Damage-driven capture session abstraction. Implementations own a
/// persistent ext-image-copy-capture session and live on a dedicated
/// blocking thread - `next_frame` performs synchronous roundtrips, so it
/// must never run on the async executor. Used by `screenshot {window}`,
/// which opens a session scoped to one toplevel and waits out its first
/// frame.
pub trait StreamCapture: Send {
    /// Block up to `wait` for the next *changed* frame. `Ok(None)` means
    /// the deadline passed with no screen damage - the stream task must
    /// not advance `seq` or write for it.
    fn next_frame(&mut self, wait: std::time::Duration) -> Result<Option<Frame>>;
}

/// Screen capture (in-process Wayland protocols).
#[async_trait]
pub trait CaptureProvider: Send + Sync {
    /// Capture the full compositor output, or `region` when given.
    async fn capture_frame(&self, region: Option<Rect>) -> Result<Frame>;
    /// Current pointer position, if the backend can report it.
    async fn cursor_position(&self) -> Result<(i32, i32)>;
    /// Monitor/output inventory as compositor-native JSON.
    async fn screen_info(&self) -> Result<Value>;
    /// Single frame of one toplevel window (the `screenshot` window
    /// scope). Default reports unsupported; backends that can open a
    /// window session capture its first frame.
    async fn capture_window(&self, window_id: &str) -> Result<Frame> {
        let _ = window_id;
        anyhow::bail!("backend does not support per-window capture")
    }
}

/// Input injection (wlr virtual pointer/keyboard).
#[async_trait]
pub trait InputProvider: Send + Sync {
    async fn mouse_move(&self, x: i32, y: i32) -> Result<()>;
    async fn mouse_click(&self, x: i32, y: i32, button: &str) -> Result<()>;
    async fn mouse_button(&self, button: &str, down: bool) -> Result<()>;
    async fn scroll(&self, dx: f64, dy: f64) -> Result<()>;
    async fn key_event(&self, key: &str, down: bool) -> Result<()>;
    async fn type_text(&self, text: &str) -> Result<()>;
    /// Current pointer position per the input backend (may differ from
    /// `CaptureProvider::cursor_position` on compositors exposing both).
    async fn cursor_position(&self) -> Result<(i32, i32)>;
    /// Release every key and mouse button this provider is currently
    /// holding. Called when the human presses STOP - a stuck-down key or
    /// button is worse than a dropped action.
    async fn release_all(&self) -> Result<()> {
        Ok(())
    }
}

/// Accessibility tree (AT-SPI2).
#[async_trait]
pub trait UIAutomationProvider: Send + Sync {
    /// Serialized a11y tree from the root, to `depth` levels.
    async fn get_root_json(&self, depth: u32) -> Result<Value>;
    /// Serialized a11y subtree for the currently focused element.
    async fn get_focused_json(&self) -> Result<Value>;
    /// Find an element matching `query` (role/name/text). Returns its
    /// bounding rect when found.
    async fn find_element(&self, query: &str) -> Result<Option<Rect>>;
    /// All matches for `query`, capped at `limit`, in tree order. The
    /// default impl wraps [`find_element`](Self::find_element) into a
    /// single-element vec with empty `name`/`role`/`states`; backends
    /// that can enumerate multiple hits (AT-SPI) override it.
    async fn find_elements(&self, query: &str, limit: usize) -> Result<Vec<ElementMatch>> {
        let Some(bounds) = self.find_element(query).await? else {
            return Ok(Vec::new());
        };
        Ok(if limit == 0 {
            Vec::new()
        } else {
            vec![ElementMatch {
                name: String::new(),
                role: String::new(),
                states: Vec::new(),
                bounds,
            }]
        })
    }
    /// Invoke the element's default action (AT-SPI `Action` interface).
    async fn invoke_element(&self, query: &str) -> Result<bool>;
    /// Invoke a *named* action on the matched element - the
    /// `invoke_element` `action` enum: `"press"`, `"focus"`, `"expand"`,
    /// `"collapse"` (docs/TOOLS.md). Backends that can enumerate the AT-SPI
    /// `Action` interface's action names should override; the default maps
    /// `"press"`/`"activate"` onto the element's default action and reports
    /// every other name as unsupported (`Ok(false)`).
    async fn invoke_element_action(&self, query: &str, action: &str) -> Result<bool> {
        match action {
            "press" | "activate" => self.invoke_element(query).await,
            _ => Ok(false),
        }
    }
}

/// Window management via compositor IPC (Hyprland IPC first, then fallbacks).
#[async_trait]
pub trait WindowProvider: Send + Sync {
    async fn list_windows(&self) -> Result<Vec<WindowInfo>>;
    async fn active_window(&self) -> Result<Option<WindowInfo>>;
    /// Backend-native window op: `focus|move|resize|minimize|close`.
    async fn dispatch(&self, action: &str, window_id: &str, args: &Value) -> Result<()>;
    /// Selector token that addresses the *focused view* directly,
    /// bypassing `list_windows`/`active_window` resolution - for
    /// compositors (river) that can act on the focused view but cannot
    /// enumerate or identify it. `None` (default) means selectors always
    /// resolve through the window list.
    fn focused_view_selector(&self) -> Option<&'static str> {
        None
    }
}

/// A workspace record returned by [`WorkspaceProvider`]. Compositor-native
/// shape: id/name/index are whatever the backend reports (Hyprland's
/// `id`/`name`, sway's `num`/`name`, Wayfire's flat grid index), so the
/// selector a client feeds back to `switch_workspace`/`move_window_to_workspace`
/// is the `id` string.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceInfo {
    /// Compositor-native identifier (e.g. Hyprland workspace id, sway num).
    pub id: String,
    /// Human-readable name ("2", "special", "web").
    pub name: String,
    /// Numeric index, `-1` when the backend has no meaningful index.
    pub index: i32,
    /// Whether this is the currently active/visible workspace.
    pub active: bool,
    /// Monitor/output the workspace is on, when the backend reports it.
    pub monitor: Option<i64>,
    /// Number of managed windows on this workspace.
    pub window_count: usize,
}

/// Workspace management via compositor IPC - the first-class companion to
/// [`WindowProvider`]. A workspace is an agent-addressable container: the
/// server can enumerate them, switch the active one, and move windows
/// between them. Backends that cannot report a given dimension (e.g. a
/// workspace has no window count) report it honestly (`None`/`0`) rather
/// than fabricating.
#[async_trait]
pub trait WorkspaceProvider: Send + Sync {
    /// Every workspace the compositor currently knows.
    async fn list_workspaces(&self) -> Result<Vec<WorkspaceInfo>>;
    /// Switch the active/visible workspace to the one addressed by
    /// `selector` (a [`WorkspaceInfo::id`] or backend-native name).
    async fn switch_workspace(&self, selector: &str) -> Result<()>;
    /// Move window `window_id` onto workspace `selector`. Default reports
    /// unsupported - not every compositor exposes cross-workspace moves
    /// through its IPC.
    async fn move_window_to_workspace(&self, window_id: &str, selector: &str) -> Result<()> {
        let _ = (window_id, selector);
        anyhow::bail!("backend does not support moving windows between workspaces")
    }
}

/// OCR + icon detection (ONNX Runtime).
#[async_trait]
pub trait VisionProvider: Send + Sync {
    /// OCR over a frame: detected words with bounding boxes.
    async fn recognize_text(&self, frame: &Frame) -> Result<Vec<Detection>>;
    /// Locate UI icons matching a natural-language description.
    async fn find_icon(&self, frame: &Frame, description: &str) -> Result<Vec<Detection>>;
}

/// On-screen highlight overlay (wlr-layer-shell).
#[async_trait]
pub trait OverlayProvider: Send + Sync {
    /// Draw a translucent rectangle over `rect` for `duration_ms`, then
    /// remove it. Purely visual - implementations must not affect
    /// capture or input.
    async fn highlight(&self, rect: Rect, duration_ms: u64) -> Result<()>;

    /// Draw a text banner for `duration_ms`, then remove it. Purely
    /// visual - implementations must not affect capture or input.
    async fn banner(&self, banner: Banner) -> Result<()>;

    /// Show the interactive STOP banner for the duration of AI control and
    /// return when control ends (idle timeout / `control stop`) or the
    /// surface is dismissed. While it runs the shared `ctl` is the only
    /// channel: the human pressing STOP engages the kill switch, RESUME
    /// clears it. Implementations run on a spawned blocking thread; the
    /// caller (see `control::ensure_banner`) never awaits this directly.
    async fn stop_banner(&self, ctl: Arc<ControlState>) -> Result<()>;
}

/// A short-lived on-screen text banner ([`OverlayProvider::banner`]).
#[derive(Debug, Clone)]
pub struct Banner {
    /// Text to render. Lowercase renders as uppercase; characters
    /// without a glyph render as a hollow box (never dropped).
    pub text: String,
    /// Top-left of the banner in logical layout coordinates. `None`
    /// centres the banner horizontally near the top of the first output.
    pub x: Option<i32>,
    pub y: Option<i32>,
    /// How long the banner stays visible, in milliseconds.
    pub duration_ms: u64,
    /// Integer glyph scale (1 = 5×7 px cells).
    pub scale: u32,
    /// Banner background colour as `(r, g, b, a)`.
    pub bg: (u8, u8, u8, u8),
    /// Text colour as `(r, g, b, a)`.
    pub fg: (u8, u8, u8, u8),
}

impl Default for Banner {
    fn default() -> Self {
        Self {
            text: String::new(),
            x: None,
            y: None,
            duration_ms: 1500,
            scale: 1,
            // Translucent near-black pill with light text.
            bg: (0x1a, 0x1a, 0x22, 0xcc),
            fg: (0xee, 0xf2, 0xff, 0xff),
        }
    }
}

/// A parsed `.desktop` application entry.
#[derive(Debug, Clone)]
pub struct AppInfo {
    /// Data-dir-relative id, e.g. `org.kde.kate.desktop`.
    pub id: String,
    pub name: String,
    /// The freedesktop `Exec` line (parsed at launch, never shelled).
    pub exec: String,
    pub icon: String,
    pub comment: String,
    pub generic_name: String,
    pub keywords: Vec<String>,
    pub no_display: bool,
    pub hidden: bool,
    /// `Terminal=true` apps are not launched (no terminal wrapper).
    pub terminal: bool,
    pub dbus_activatable: bool,
}

/// Result of launching an application. GIO owns the launch and never
/// exposes a pid - the app is launched and forgotten, not referenced by
/// pid.
#[derive(Debug, Clone)]
pub struct LaunchOutcome {
    pub id: String,
    pub name: String,
}

/// Why an app launch failed. `Resolve` is a bad/ambiguous query (maps to
/// `InvalidParams`); `Launch` is a spawn/exec failure (maps to a text
/// error - the action was well-formed but the process did not start).
#[derive(Debug, Clone)]
pub enum LaunchError {
    Resolve(String),
    Launch(String),
}

impl std::fmt::Display for LaunchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Resolve(m) | Self::Launch(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for LaunchError {}

/// Application index and launch (`app_list` / `app_launch`).
#[async_trait]
pub trait AppProvider: Send + Sync {
    /// Every visible application from the XDG data dirs.
    async fn list_apps(&self) -> Result<Vec<AppInfo>>;
    /// Resolve `query` (id/name/unique substring) and launch it.
    async fn launch(&self, query: &str) -> Result<LaunchOutcome, LaunchError>;
}

/// Clipboard access (`wl-clipboard-rs` on Wayland).
///
/// The contract is text-first: reads surface UTF-8 text only - binary
/// payloads are never moved through the provider boundary (a clipboard
/// can carry arbitrary secrets; the tool layer is not a file bridge).
#[async_trait]
pub trait ClipboardProvider: Send + Sync {
    /// Current clipboard text, or `None` when the clipboard is empty or
    /// offers no text MIME type.
    async fn get_text(&self) -> Result<Option<String>>;
    /// Overwrite the clipboard with `text`.
    async fn set_text(&self, text: &str) -> Result<()>;
    /// Drop the selection entirely - subsequent reads report empty.
    async fn clear(&self) -> Result<()>;
    /// MIME types the clipboard owner currently offers (empty when the
    /// clipboard is empty).
    async fn list_mimes(&self) -> Result<Vec<String>>;
}
