//! Clipboard backend - in-process Wayland data-control.
//!
//! [`WlClipboard`] speaks the `ext-data-control-v1` /
//! `wlr-data-control-unstable-v1` protocols directly through
//! [`wl_clipboard_rs`] - the same protocols the `wl-copy`/`wl-paste`
//! helpers use - so no external clipboard package is needed and there is
//! nothing to pin on `PATH`.
//!
//! Reads, MIME enumeration and clearing run in-process on a
//! [`tokio::task::spawn_blocking`] thread, bounded by
//! [`spawn::SUBPROCESS_TIMEOUT`] (the protocol itself has no timeout). Reads
//! are text-first: `get_text` never surfaces binary payloads, and an
//! empty/no-text selection maps to `Ok(None)` rather than an error.
//!
//! Writes re-exec the server binary in [`CLIPBOARD_DAEMON_FLAG`] mode: the
//! child owns the selection and serves it until another client replaces it.
//! That keeps the `wl-copy` behavior users expect - the copied text survives
//! the MCP server exiting - while still speaking the protocol from this
//! crate. The payload travels over a pipe, never argv, so copied secrets
//! cannot leak via the process list.

use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::process::{ChildStdout, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use wl_clipboard_rs::copy::{self, MimeType, Options, Source};
use wl_clipboard_rs::paste::{self, ClipboardType, Seat};

use crate::security::spawn;
use crate::traits::ClipboardProvider;

/// Hidden argv flag that turns this binary into a selection-serving child.
/// Kept out of `--help`; only [`reexec_copy`] passes it.
pub const CLIPBOARD_DAEMON_FLAG: &str = "--clipboard-daemon";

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

/// Run one blocking data-control exchange on the blocking pool, bounded by
/// the subprocess budget. `spawn_blocking` tasks cannot be cancelled, so a
/// wedged compositor leaves the worker behind - but the tool call still
/// returns instead of hanging the server.
async fn blocking<T, F>(what: &'static str, f: F) -> Result<T>
where
    F: FnOnce() -> Result<T> + Send + 'static,
    T: Send + 'static,
{
    let joined = match tokio::time::timeout(
        spawn::SUBPROCESS_TIMEOUT,
        tokio::task::spawn_blocking(f),
    )
    .await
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

impl WlClipboard {
    /// Available iff `WAYLAND_DISPLAY` is set (non-empty) and the compositor
    /// advertises data-control - the protocol the clipboard tools need.
    pub fn new() -> Option<Self> {
        wayland_display()?;
        data_control_supported().then_some(Self)
    }
}

/// Copy `bytes` in-process. Used by unit tests, where `current_exe()` is the
/// test harness and cannot be re-exec'd as the clipboard daemon.
fn copy_in_process(bytes: &[u8]) -> Result<()> {
    Options::new()
        .copy(Source::Bytes(bytes.into()), MimeType::Text)
        .map_err(Into::into)
}

/// Spawn the server binary in daemon mode, hand it `bytes` over stdin, and
/// wait until it reports that the selection is being served. The child
/// outlives this process, exactly like the `wl-copy` helper did.
fn reexec_copy(bytes: &[u8]) -> Result<()> {
    let exe = std::env::current_exe().context("resolve ultranix-mcp executable")?;
    let mut cmd = spawn::std_command(&exe, &[CLIPBOARD_DAEMON_FLAG]);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .with_context(|| format!("spawn {}", exe.display()))?;

    let mut stdin = child.stdin.take().expect("stdin is piped");
    let write = stdin
        .write_all(bytes)
        .context("write clipboard payload to daemon");
    drop(stdin);
    if let Err(err) = write {
        let _ = child.kill();
        let _ = child.wait();
        return Err(err);
    }

    let mut stdout = child.stdout.take().expect("stdout is piped");
    let ready = wait_ready(&mut stdout, spawn::SUBPROCESS_TIMEOUT);
    match ready {
        Ok(true) => {
            // The daemon owns the selection now. Reap it off-thread so it
            // does not linger as a zombie when another client takes over.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            Ok(())
        }
        other => {
            let _ = child.kill();
            let _ = child.wait();
            let mut stderr = String::new();
            if let Some(mut pipe) = child.stderr.take() {
                let _ = pipe.read_to_string(&mut stderr);
            }
            match other {
                Err(err) => Err(err).context("wait for clipboard daemon"),
                _ => bail!(
                    "clipboard daemon did not start: {}",
                    stderr.trim()
                ),
            }
        }
    }
}

/// Poll the daemon's status pipe until it writes `ready\n`, exits, or the
/// deadline passes.
fn wait_ready(stdout: &mut ChildStdout, dur: Duration) -> Result<bool> {
    let deadline = Instant::now() + dur;
    let mut buf = Vec::new();
    loop {
        if buf.windows(b"ready\n".len()).any(|w| w == b"ready\n") {
            return Ok(true);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(false);
        }
        let mut pfd = libc::pollfd {
            fd: stdout.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `pfd` points at one valid pollfd for the duration of the call.
        let n = unsafe { libc::poll(&mut pfd, 1, left.as_millis().min(i32::MAX as u128) as i32) };
        if n < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err.into());
        }
        if n == 0 {
            return Ok(false);
        }
        let mut chunk = [0u8; 64];
        let n = stdout.read(&mut chunk).context("read clipboard daemon status")?;
        if n == 0 {
            return Ok(false);
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > 256 {
            return Ok(false);
        }
    }
}

/// Selection-serving child entrypoint (hidden `--clipboard-daemon` mode).
///
/// Reads the payload from stdin, then blocks serving it to the compositor
/// until another client takes the clipboard. `ready\n` on stdout tells the
/// parent that the copy was accepted; errors go to stderr and exit non-zero.
pub fn serve_clipboard_stdin() -> Result<()> {
    let mut opts = Options::new();
    opts.foreground(true);
    let prepared = opts.prepare_copy(Source::StdIn, MimeType::Text)?;

    let mut out = std::io::stdout();
    out.write_all(b"ready\n")?;
    out.flush()?;
    drop(out);

    prepared.serve()?;
    Ok(())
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
    /// types). In production the selection is served by a re-exec'd child so
    /// it survives this server exiting.
    async fn set_text(&self, text: &str) -> Result<()> {
        let bytes: Box<[u8]> = text.as_bytes().into();
        blocking("set_text", move || {
            // `cfg!(test)`: the test harness cannot re-exec itself as the
            // daemon, so unit tests exercise the in-process copy path.
            if cfg!(test) {
                copy_in_process(&bytes)
            } else {
                reexec_copy(&bytes)
            }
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
    #[ignore = "replaces the live Wayland clipboard"]
    async fn live_clipboard_roundtrip() {
        let cb = WlClipboard::new().expect("live Wayland session with data-control");
        let payload = "ultranix-mcp clipboard roundtrip; $(not a shell) é";
        cb.set_text(payload).await.unwrap();
        assert_eq!(cb.get_text().await.unwrap().as_deref(), Some(payload));
        let mimes = cb.list_mimes().await.unwrap();
        assert!(
            mimes.iter().any(|m| m.starts_with("text/plain")),
            "{mimes:?}"
        );
        cb.clear().await.unwrap();
        assert_eq!(cb.get_text().await.unwrap(), None);
        assert!(cb.list_mimes().await.unwrap().is_empty());
    }
}
