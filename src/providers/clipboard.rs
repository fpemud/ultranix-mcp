//! Clipboard backend - in-process Wayland data-control.
//!
//! [`WlClipboard`] speaks the `ext-data-control-v1` /
//! `wlr-data-control-unstable-v1` protocols directly through
//! [`wl_clipboard_rs`] - the same protocols the `wl-copy`/`wl-paste`
//! helpers use - so no external clipboard package is needed and there is
//! nothing to pin on `PATH`. The crate serves the selection on a background
//! thread inside this process; no helper process is forked.
//!
//! Wayland clipboard data is served by whatever process owns the selection,
//! so content written here is lost when the MCP server exits. No external
//! clipboard manager is required or probed.
//!
//! Reads, MIME enumeration, writes and clearing run in-process on a
//! [`tokio::task::spawn_blocking`] thread, bounded by
//! [`CLIPBOARD_BLOCKING_TIMEOUT`] (the protocol itself has no timeout).
//! Reads are text-first: `get_text` never surfaces binary payloads, and an
//! empty/no-text selection maps to `Ok(None)` rather than an error.

use std::io::Read;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use wl_clipboard_rs::copy::{self, MimeType, Options, Source};
use wl_clipboard_rs::paste::{self, ClipboardType, Seat};

use crate::traits::ClipboardProvider;

/// Clipboard via in-process Wayland data-control (`wl-clipboard-rs`),
/// Wayland-only.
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

/// Budget for a blocking clipboard exchange. The name is historical: no
/// subprocess is actually spawned - this bounds the `spawn_blocking` task
/// so a wedged compositor cannot hang the server.
const CLIPBOARD_BLOCKING_TIMEOUT: Duration = Duration::from_secs(5);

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
        match tokio::time::timeout(CLIPBOARD_BLOCKING_TIMEOUT, tokio::task::spawn_blocking(f)).await
        {
            Ok(joined) => joined,
            Err(_) => bail!(
                "clipboard {what} timed out after {:?}",
                CLIPBOARD_BLOCKING_TIMEOUT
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

impl WlClipboard {
    /// Available iff `WAYLAND_DISPLAY` is set and the compositor advertises
    /// data-control. The selection is served by a background thread inside
    /// this process and is lost when the MCP server exits.
    pub fn new() -> Option<Self> {
        wayland_display()?;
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
    /// types). A background thread in this process serves the selection
    /// until it is replaced or this server exits.
    async fn set_text(&self, text: &str) -> Result<()> {
        let bytes: Box<[u8]> = text.as_bytes().into();
        blocking("set_text", move || {
            Options::new()
                .copy(Source::Bytes(bytes), MimeType::Text)
                .map_err(Into::into)
        })
        .await
    }

    /// Drop the selection entirely.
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

    /// End-to-end against the live session. Ignored by default because it
    /// replaces the developer's clipboard; run with
    /// `cargo test live_clipboard_roundtrip -- --ignored`.
    #[tokio::test]
    #[ignore = "needs a live Wayland session"]
    async fn live_clipboard_roundtrip() {
        let cb = WlClipboard::new().expect("live session with data-control");
        let payload = "ultranix-mcp clipboard roundtrip; $(not a shell) é";
        cb.set_text(payload).await.unwrap();
        assert_eq!(cb.get_text().await.unwrap().as_deref(), Some(payload));
        let mimes = cb.list_mimes().await.unwrap();
        assert!(
            mimes.iter().any(|m| m.starts_with("text/plain")),
            "{mimes:?}"
        );
        // A clipboard manager that happens to be running may re-serve a
        // previous selection after clear, so only assert clear succeeds.
        cb.clear().await.unwrap();
    }
}
