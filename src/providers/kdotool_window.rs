//! KDE `WindowProvider` via the `kdotool` **library** crate - no CLI spawn.
//!
//! The KDE rung of the window fallback ladder
//! ([`WindowBackend::Kdotool`]), live on Plasma 6 Wayland sessions. The
//! crate injects a temporary KWin JavaScript snippet over the KWin D-Bus
//! scripting interface; this process does the same work in-process.
//!
//! ## Hard limitation (by design)
//!
//! `kdotool` 0.3.0 exposes only `get_active_window_info()` and
//! `ActiveWindowInfo` as library API. It does **not** expose the CLI's
//! window enumeration or any dispatch verb (`windowactivate`, `windowclose`,
//! `windowmove`, `windowsize`, `windowminimize`, ...). Accordingly:
//!
//! - `active_window` returns the focused window (id/title/class/pid/rect).
//! - `list_windows` returns an honest error - there is no library-side
//!   enumeration.
//! - `dispatch` returns an honest error for every action - no window can be
//!   focused, moved, resized, minimized or closed through this rung.
//!
//! Fields the library does not report (`workspace`, `floating`, `fullscreen`,
//! `monitor`) keep their honest defaults rather than being guessed.
//!
//! [`WindowBackend::Kdotool`]: crate::backend::detect::WindowBackend::Kdotool

use anyhow::{Result, anyhow, bail};
use async_trait::async_trait;
use serde_json::Value;

use crate::traits::{Rect, WindowInfo, WindowProvider};

/// KWin window management through the `kdotool` library API.
///
/// Stateless: every call is a short `spawn_blocking` task, so the provider
/// holds no D-Bus or KWin state across awaits and remains `Send + Sync`.
pub struct KdotoolWindow;

/// Compile-time contract: `WindowProvider` requires `Send + Sync`.
const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<KdotoolWindow>();
};

/// Session gate: the `kdotool` crate itself requires KDE Plasma 6 and
/// checks `KDE_SESSION_VERSION`. Mirror that check so the rung drops out
/// honestly instead of failing on every call under Plasma 5.
fn kde_session() -> Option<()> {
    (std::env::var("KDE_SESSION_VERSION").ok().as_deref() == Some("6")).then_some(())
}

impl KdotoolWindow {
    /// Available only on a KDE Plasma 6 session. No binary is probed.
    pub fn new() -> Option<Self> {
        kde_session()?;
        Some(Self)
    }

    /// Library result -> [`WindowInfo`]. Unreported fields keep their
    /// honest defaults rather than being guessed.
    fn from_library(info: kdotool::ActiveWindowInfo) -> WindowInfo {
        WindowInfo {
            id: info.id,
            title: info.title,
            class: info.class_name,
            // The library does not expose the KWin desktop number.
            workspace: -1,
            rect: Rect {
                x: info.x as i32,
                y: info.y as i32,
                w: info.width as i32,
                h: info.height as i32,
            },
            focused: true,
            floating: None,
            fullscreen: None,
            pid: (info.pid > 0).then_some(info.pid as i64),
            monitor: None,
        }
    }
}

#[async_trait]
impl WindowProvider for KdotoolWindow {
    async fn list_windows(&self) -> Result<Vec<WindowInfo>> {
        bail!(
            "kdotool library exposes only the active window; window enumeration is unavailable without the CLI"
        )
    }

    async fn active_window(&self) -> Result<Option<WindowInfo>> {
        let result = tokio::task::spawn_blocking(kdotool::get_active_window_info)
            .await
            .map_err(|e| anyhow!("kdotool worker failed: {e}"))?;
        match result {
            Ok(info) => Ok(Some(Self::from_library(info))),
            // The crate reports an empty focus with this exact message;
            // that is a legitimate `Ok(None)`, not a backend failure.
            Err(e) if e.to_string().contains("No active window") => Ok(None),
            Err(e) => Err(anyhow!("kdotool active-window query failed: {e}")),
        }
    }

    async fn dispatch(&self, _action: &str, _window_id: &str, _args: &Value) -> Result<()> {
        bail!(
            "kdotool library exposes no dispatch verbs; focus/move/resize/minimize/close are unavailable without the CLI"
        )
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_library_info_without_guessing() {
        let info = kdotool::ActiveWindowInfo {
            id: "{a1a1a1a1-0000-0000-0000-000000000001}".into(),
            title: "notes".into(),
            class_name: "kitty".into(),
            pid: 4242,
            x: 10.5,
            y: 20.5,
            width: 640.0,
            height: 480.0,
        };
        let w = KdotoolWindow::from_library(info);
        assert_eq!(w.id, "{a1a1a1a1-0000-0000-0000-000000000001}");
        assert_eq!(w.title, "notes");
        assert_eq!(w.class, "kitty");
        assert_eq!(w.pid, Some(4242));
        assert_eq!(
            w.rect,
            Rect {
                x: 10,
                y: 20,
                w: 640,
                h: 480
            }
        );
        assert!(w.focused);
        assert_eq!(w.workspace, -1);
        assert!(w.floating.is_none());
        assert!(w.fullscreen.is_none());
        assert!(w.monitor.is_none());
    }

    #[test]
    fn new_requires_plasma_6() {
        let _env = crate::test_env::lock();
        let saved = std::env::var_os("KDE_SESSION_VERSION");
        unsafe { std::env::set_var("KDE_SESSION_VERSION", "5") };
        assert!(KdotoolWindow::new().is_none());
        unsafe { std::env::set_var("KDE_SESSION_VERSION", "6") };
        assert!(KdotoolWindow::new().is_some());
        match saved {
            Some(v) => unsafe { std::env::set_var("KDE_SESSION_VERSION", v) },
            None => unsafe { std::env::remove_var("KDE_SESSION_VERSION") },
        }
    }
}
