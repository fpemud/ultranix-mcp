//! Clipboard backend - in-process Wayland data-control, manager-gated.
//!
//! [`WlClipboard`] speaks the `ext-data-control-v1` /
//! `wlr-data-control-unstable-v1` protocols directly through
//! [`wl_clipboard_rs`] - the same protocols the `wl-copy`/`wl-paste`
//! helpers use - so no external clipboard package is needed and there is
//! nothing to pin on `PATH`.
//!
//! Wayland clipboard data is served by whatever process owns the
//! selection, so a plain in-process copy would be lost the moment the MCP
//! server exits. Persistence is the job of a **clipboard manager**
//! (`wl-clip-persist`, `cliphist`, ...) - a daemon that grabs every new
//! selection and keeps serving it after the copying app goes away. This
//! backend therefore only registers when such a manager is detected
//! running; otherwise the clipboard tools report `ProviderUnavailable` and
//! the agent does not use them (same "environment not fulfilled -> tool
//! unavailable" rule as every other backend).
//!
//! Reads, MIME enumeration, writes and clearing run in-process on a
//! [`tokio::task::spawn_blocking`] thread, bounded by
//! [`spawn::SUBPROCESS_TIMEOUT`] (the protocol itself has no timeout).
//! Reads are text-first: `get_text` never surfaces binary payloads, and an
//! empty/no-text selection maps to `Ok(None)` rather than an error.

use std::io::Read;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use wl_clipboard_rs::copy::{self, MimeType, Options, Source};
use wl_clipboard_rs::paste::{self, ClipboardType, Seat};

use crate::security::spawn;
use crate::traits::ClipboardProvider;

/// Clipboard managers that own and persist the Wayland selection. The
/// backend is available only when one of these is running.
const CLIPBOARD_MANAGERS: &[&str] = &[
    "wl-clip-persist", // wlroots data-control persist daemon (recommended)
    "cliphist",        // clipboard history daemon (serves the selection)
    "greenclip",       // dmenu-driven clipboard manager
    "clipman",         // CLI clipboard manager
    "copyq",           // Qt clipboard manager
    "parcellite",      // GTK clipboard manager
    "clipit",          // fork of parcellite
];

/// Clipboard via in-process Wayland data-control (`wl-clipboard-rs`),
/// Wayland-only and gated on a running clipboard manager.
pub struct WlClipboard;

/// Compile-time contract: `ClipboardProvider` requires `Send + Sync`.
const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<WlClipboard>();
};

/// Session gate for the Wayland backend: a non-empty `WAYLAND_DISPLAY`.
fn wayland_display() -> Option<()> {
    let d = std::env::var_os("WAYLAND_DISPLAY")?;
    (!d.is_empty()).then_some(())
}

/// A selection that is merely empty (or has no text) is not a backend
/// failure - the same states `wl-paste` reports with a non-zero exit.
fn is_empty_selection(err: &paste::Error) -> bool {
    matches!(
        err,
        paste::Error::NoSeats | paste::Error::ClipboardEmpty | paste::Error::NoMimeType
    )
}

/// Run one blocking data-control exchange on the blocking pool, bounded by
/// the subprocess budget. `spawn_blocking` tasks cannot be cancelled, so a
/// wedged compositor leaves the worker behind - but the tool call still
/// returns instead of hanging the server.
async fn blocking<T, F>(what: &'static str, f: F) -> Result<T>
where
    F: FnOnce() -> Result<T> + Send + 'static,
    T: Send + 'static,
{
    let joined =
        match tokio::time::timeout(spawn::SUBPROCESS_TIMEOUT, tokio::task::spawn_blocking(f)).await
        {
            Ok(joined) => joined,
            Err(_) => bail!(
                "clipboard {what} timed out after {:?}",
                spawn::SUBPROCESS_TIMEOUT
            ),
        };
    joined.with_context(|| format!("clipboard {what} worker failed"))?
}

/// Probe the compositor for the data-control protocol without disturbing the
/// selection. An empty clipboard (`ClipboardEmpty`) still proves the protocol
/// negotiated; `NoSeats` does too. Any other error - unsupported protocol,
/// dead socket - leaves the backend unregistered so the tools report the
/// honest `ProviderUnavailable`.
fn data_control_supported() -> bool {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let supported = matches!(
            paste::get_mime_types_ordered(ClipboardType::Regular, Seat::Unspecified),
            Ok(_) | Err(paste::Error::ClipboardEmpty | paste::Error::NoSeats)
        );
        let _ = tx.send(supported);
    });
    // Bounded startup probe: a wedged compositor must not block server start.
    rx.recv_timeout(Duration::from_millis(750)).unwrap_or(false)
}

/// Does `/proc/<pid>/comm` name a known clipboard manager? `comm` is the
/// truncated process name, so this only needs an exact match against the
/// (all short) manager names.
fn comm_is_manager(comm: &str) -> bool {
    let comm = comm.trim_end_matches('\n').trim_end_matches('\0');
    CLIPBOARD_MANAGERS.contains(&comm)
}

/// Does the raw NUL-separated `/proc/<pid>/cmdline` reference a known
/// clipboard manager? Matches the basename of any argv token, so a manager
/// running as `wl-clip-persist ...` or `wl-clip-persist watch ...` is seen
/// even when its `comm` is generic.
fn cmdline_has_manager(cmdline: &[u8]) -> bool {
    cmdline
        .split(|&b| b == 0)
        .filter(|tok| !tok.is_empty())
        .any(|tok| {
            let tok = String::from_utf8_lossy(tok);
            let base = tok.rsplit('/').next().unwrap_or(&tok);
            CLIPBOARD_MANAGERS.contains(&base)
        })
}

/// Detect a running clipboard manager by scanning `/proc`. Only a
/// *running* manager makes the clipboard backend useful - without one,
/// `clipboard_set` would not survive the MCP server exiting.
fn clipboard_manager_running() -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return false;
    };
    entries.flatten().any(|e| {
        let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
            return false;
        };
        if pid == std::process::id() {
            return false;
        }
        if let Ok(comm) = std::fs::read_to_string(format!("/proc/{pid}/comm"))
            && comm_is_manager(&comm)
        {
            return true;
        }
        if let Ok(cmdline) = std::fs::read(format!("/proc/{pid}/cmdline")) {
            return cmdline_has_manager(&cmdline);
        }
        false
    })
}

impl WlClipboard {
    /// Available iff `WAYLAND_DISPLAY` is set, a clipboard manager is
    /// running (it is what keeps the selection alive after this server
    /// exits), and the compositor advertises data-control. Without the
    /// manager the backend does not register and the clipboard tools answer
    /// `ProviderUnavailable` - the agent sees a missing capability instead
    /// of a clipboard that silently loses content.
    pub fn new() -> Option<Self> {
        wayland_display()?;
        if !clipboard_manager_running() {
            tracing::info!(
                "no clipboard manager ({} or similar) running; clipboard disabled",
                CLIPBOARD_MANAGERS[0]
            );
            return None;
        }
        data_control_supported().then_some(Self)
    }
}

#[async_trait]
impl ClipboardProvider for WlClipboard {
    /// Read the current plain-text selection; an empty/no-text clipboard is
    /// `Ok(None)`.
    async fn get_text(&self) -> Result<Option<String>> {
        blocking("get_text", || {
            let (mut pipe, _mime) = match paste::get_contents(
                ClipboardType::Regular,
                Seat::Unspecified,
                paste::MimeType::Text,
            ) {
                Ok(found) => found,
                Err(err) if is_empty_selection(&err) => return Ok(None),
                Err(err) => return Err(err.into()),
            };
            let mut buf = Vec::new();
            pipe.read_to_end(&mut buf)
                .context("read clipboard contents")?;
            if buf.is_empty() {
                return Ok(None);
            }
            Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
        })
        .await
    }

    /// Own the selection with `text` (offered as the common plain-text MIME
    /// types). The running clipboard manager immediately grabs and keeps
    /// serving it, so the content survives this server exiting.
    async fn set_text(&self, text: &str) -> Result<()> {
        let bytes: Box<[u8]> = text.as_bytes().into();
        blocking("set_text", move || {
            Options::new()
                .copy(Source::Bytes(bytes), MimeType::Text)
                .map_err(Into::into)
        })
        .await
    }

    /// Drop the selection entirely. Note: a clipboard manager that already
    /// owns a previous selection may re-serve it after a clear - whether the
    /// clipboard ends up empty is then up to the manager.
    async fn clear(&self) -> Result<()> {
        blocking("clear", || {
            copy::clear(copy::ClipboardType::Regular, copy::Seat::All).map_err(Into::into)
        })
        .await
    }

    /// MIME types the clipboard owner currently offers; an empty selection
    /// yields an empty list, not an error.
    async fn list_mimes(&self) -> Result<Vec<String>> {
        blocking("list_mimes", || {
            match paste::get_mime_types_ordered(ClipboardType::Regular, Seat::Unspecified) {
                Ok(mimes) => Ok(mimes),
                Err(err) if is_empty_selection(&err) => Ok(Vec::new()),
                Err(err) => Err(err.into()),
            }
        })
        .await
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_selection_is_not_a_failure() {
        assert!(is_empty_selection(&paste::Error::NoSeats));
        assert!(is_empty_selection(&paste::Error::ClipboardEmpty));
        assert!(is_empty_selection(&paste::Error::NoMimeType));
        assert!(!is_empty_selection(&paste::Error::MissingProtocol {
            name: "zwlr_data_control_manager_v1",
            version: 2,
        }));
    }

    #[test]
    fn manager_name_matching() {
        // Exact `comm` names and argv basenames are recognized.
        assert!(comm_is_manager("wl-clip-persist\n"));
        assert!(comm_is_manager("cliphist"));
        assert!(cmdline_has_manager(b"/usr/bin/wl-clip-persist\0watch\0"));
        assert!(cmdline_has_manager(b"/opt/bin/cliphist\0store\0"));
        // Other processes are not managers.
        assert!(!comm_is_manager("wayfire\n"));
        assert!(!comm_is_manager("wl-copy"));
        assert!(!cmdline_has_manager(b"/usr/bin/wl-paste\0"));
        assert!(!cmdline_has_manager(b""));
    }

    #[test]
    fn new_is_none_without_session_vars() {
        let _env = crate::test_env::lock();
        // SAFETY: test-only env mutation, restored before returning -
        // the same pattern the sibling gate tests in wlr_capture.rs use.
        let saved_w = std::env::var_os("WAYLAND_DISPLAY");
        unsafe { std::env::remove_var("WAYLAND_DISPLAY") };
        assert!(WlClipboard::new().is_none());
        if let Some(v) = saved_w {
            unsafe { std::env::set_var("WAYLAND_DISPLAY", v) };
        }
    }

    /// End-to-end against the live session with a running clipboard manager.
    /// Ignored by default because it needs a manager and replaces the
    /// developer's clipboard; run with
    /// `cargo test live_clipboard_roundtrip -- --ignored`.
    #[tokio::test]
    #[ignore = "needs a running clipboard manager + live Wayland session"]
    async fn live_clipboard_roundtrip() {
        let cb = WlClipboard::new().expect("live session with manager + data-control");
        let payload = "ultranix-mcp clipboard roundtrip; $(not a shell) é";
        cb.set_text(payload).await.unwrap();
        assert_eq!(cb.get_text().await.unwrap().as_deref(), Some(payload));
        let mimes = cb.list_mimes().await.unwrap();
        assert!(
            mimes.iter().any(|m| m.starts_with("text/plain")),
            "{mimes:?}"
        );
        // A running manager may re-serve a previous selection after clear,
        // so only assert that clear itself succeeds.
        cb.clear().await.unwrap();
    }
}
