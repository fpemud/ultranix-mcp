//! Clipboard backend - `wl-clipboard` (`wl-copy`/`wl-paste`) on Wayland.
//!
//! [`WlClipboard`] is the Wayland rung of the clipboard fallback ladder;
//! it constructs only when `WAYLAND_DISPLAY` is set and both helpers were
//! pinned on `PATH` at startup.
//!
//! All spawns go through [`crate::security::spawn`]: the canonicalized
//! absolute paths pinned by [`crate::security::whitelist`] at
//! construction, a scrubbed environment, and [`spawn::SUBPROCESS_TIMEOUT`]
//! per spawn - a `PATH` hijack after construction cannot substitute a
//! trojan, and a wedged child cannot hang a call.
//!
//! Reads are text-first: `get_text` never surfaces binary payloads. A
//! non-zero read exit is the helper's "empty/no-text selection" signal
//! (`wl-paste` exits 1 with "Nothing is copied") and maps to `Ok(None)` -
//! a dead session still surfaces as an error on the write paths, which
//! check exit status.
//!
//! Writes feed the payload over stdin - never argv - so copied secrets
//! cannot leak through the process list, and so `sanitize_arg` never has
//! to bless arbitrary text. `wl-copy` daemonizes to serve the
//! selection; its stdout/stderr are set to null because an inherited or
//! piped fd would be held open by the serving child and stall the wait
//! until the timeout.

use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use tokio::io::AsyncWriteExt as _;

use crate::security::{spawn, whitelist};
use crate::traits::ClipboardProvider;

/// Clipboard via `wl-copy`/`wl-paste` (the `wl-clipboard` package),
/// Wayland-only.
pub struct WlClipboard {
    /// Pinned `wl-copy` - `set_text` (stdin payload) and `clear`.
    wl_copy: PathBuf,
    /// Pinned `wl-paste` - `get_text` and `list_mimes`.
    wl_paste: PathBuf,
}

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

/// Pinned `<bin> <args>` -> the full `Output`; the caller decides what a
/// non-zero exit means (read paths map it to an empty clipboard, write
/// paths map it to an error).
async fn run_status(bin: &Path, args: &[&str]) -> Result<Output> {
    let mut cmd = spawn::command(bin, args);
    spawn::output_within(&mut cmd, spawn::SUBPROCESS_TIMEOUT)
        .await
        .with_context(|| format!("spawn {}", bin.display()))
}

/// [`run_status`] + the usual "non-zero exit is an error" contract -
/// the write paths (`wl-copy --clear`).
async fn run(bin: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = run_status(bin, args).await?;
    if !out.status.success() {
        bail!("{} {:?} exited {}", bin.display(), args, out.status);
    }
    Ok(out.stdout)
}

/// Pinned `<bin> <args>` with `input` fed to stdin; non-zero exit is an
/// error. Stdout/stderr are null - the copy helpers daemonize to serve
/// the selection, and a captured fd held by the daemon child would keep
/// the wait open until the timeout.
async fn run_stdin(bin: &Path, args: &[&str], input: &[u8]) -> Result<()> {
    let mut cmd = spawn::command(bin, args);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = spawn::spawn_retried(&mut cmd)
        .await
        .with_context(|| format!("spawn {}", bin.display()))?;
    let mut stdin = child.stdin.take().expect("stdin was piped");
    // Feed the payload on its own task so a child that exits early (or
    // stops reading) cannot deadlock the wait on a full pipe buffer.
    // Dropping `stdin` at the end of the task sends the child its EOF.
    let input = input.to_vec();
    let writer = tokio::spawn(async move {
        let _ = stdin.write_all(&input).await;
    });
    let status = match tokio::time::timeout(spawn::SUBPROCESS_TIMEOUT, child.wait()).await {
        Ok(r) => r.with_context(|| format!("wait on {}", bin.display()))?,
        Err(_) => {
            let _ = child.kill().await; // reap the wedged child
            let _ = writer.await;
            bail!(
                "{} timed out after {:?}",
                bin.display(),
                spawn::SUBPROCESS_TIMEOUT
            );
        }
    };
    let _ = writer.await;
    if !status.success() {
        bail!("{} {:?} exited {}", bin.display(), args, status);
    }
    Ok(())
}

/// `--list-types`/TARGETS output -> MIME list: one entry per line,
/// blanks dropped.
fn parse_mimes(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

impl WlClipboard {
    /// Available iff `WAYLAND_DISPLAY` is set (non-empty) and both
    /// `wl-copy` and `wl-paste` were pinned on `PATH` at construction -
    /// reads need `wl-paste`, writes need `wl-copy`, and a half-installed
    /// package is a broken backend either way.
    pub fn new() -> Option<Self> {
        wayland_display()?;
        Self::with_pins(&whitelist::resolve_binaries())
    }

    /// [`Self::new`] against a caller-supplied pin set, minus the
    /// `WAYLAND_DISPLAY` session gate - the testable seam: hermetic
    /// tests resolve a fresh `PinnedBins` over a tempdir `PATH` and
    /// exercise the real spawn paths without mutating process env.
    pub fn with_pins(pins: &whitelist::PinnedBins) -> Option<Self> {
        Some(Self {
            wl_copy: pins.get("wl-copy")?.to_path_buf(),
            wl_paste: pins.get("wl-paste")?.to_path_buf(),
        })
    }
}

#[async_trait]
impl ClipboardProvider for WlClipboard {
    /// `wl-paste --no-newline --type text` -> text; a non-zero exit or
    /// empty stdout reads as `Ok(None)` (empty/no-text selection).
    async fn get_text(&self) -> Result<Option<String>> {
        let out = run_status(&self.wl_paste, &["--no-newline", "--type", "text"]).await?;
        if !out.status.success() || out.stdout.is_empty() {
            return Ok(None);
        }
        Ok(Some(String::from_utf8_lossy(&out.stdout).into_owned()))
    }

    /// `wl-copy` with the text on stdin - the helper daemonizes to serve
    /// the selection; the foreground spawn exits once the copy is taken.
    async fn set_text(&self, text: &str) -> Result<()> {
        run_stdin(&self.wl_copy, &[], text.as_bytes()).await
    }

    /// `wl-copy --clear`.
    async fn clear(&self) -> Result<()> {
        run(&self.wl_copy, &["--clear"]).await.map(|_| ())
    }

    /// `wl-paste --list-types` -> offered MIME types; an empty selection
    /// yields an empty list, not an error.
    async fn list_mimes(&self) -> Result<Vec<String>> {
        let out = run_status(&self.wl_paste, &["--list-types"]).await?;
        if !out.status.success() {
            return Ok(Vec::new());
        }
        Ok(parse_mimes(&String::from_utf8_lossy(&out.stdout)))
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// Write `body` as an executable named `name` inside `dir`.
    fn write_exe(dir: &Path, name: &str, body: &str) {
        use std::io::Write;
        let path = dir.join(name);
        // Write a sibling temp file then rename: `File::create` on a path
        // that a still-running child exec'd earlier fails ETXTBSY, while a
        // rename over a busy executable is atomic and allowed.
        let tmp = dir.join(format!(".{name}.tmp-{}", std::process::id()));
        {
            let mut f = std::fs::File::create(&tmp).unwrap();
            f.write_all(body.as_bytes()).unwrap();
            f.sync_all().unwrap();
        }
        let mut perms = std::fs::metadata(&tmp).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&tmp, perms).unwrap();
        std::fs::rename(&tmp, &path).unwrap();
    }

    /// Fake `wl-copy`: keeps the "clipboard" in `<dir>/clip` - `wl-copy`
    /// stores stdin, `wl-copy --clear` removes the file.
    fn wl_copy_script(dir: &Path) -> String {
        format!(
            "#!/bin/sh\n\
             f='{d}/clip'\n\
             if [ \"$1\" = \"--clear\" ]; then rm -f \"$f\"; exit 0; fi\n\
             cat > \"$f\"\n",
            d = dir.display()
        )
    }

    /// Fake `wl-paste`: `--list-types` prints a fixed type list when the
    /// clip file is non-empty; otherwise prints the clip file or exits 1
    /// with the real helper's "Nothing is copied" message.
    fn wl_paste_script(dir: &Path) -> String {
        format!(
            "#!/bin/sh\n\
             f='{d}/clip'\n\
             if [ \"$1\" = \"--list-types\" ]; then\n\
             \tif [ -s \"$f\" ]; then printf 'text/plain\\nUTF8_STRING\\ntext/plain;charset=utf-8\\n'; exit 0; fi\n\
             \texit 1\n\
             fi\n\
             if [ -s \"$f\" ]; then cat \"$f\"; exit 0; fi\n\
             echo 'Nothing is copied' >&2\n\
             exit 1\n",
            d = dir.display()
        )
    }

    // ---- pure parsing -------------------------------------------------

    #[test]
    fn parse_mimes_drops_blank_lines() {
        assert_eq!(
            parse_mimes("text/plain\n\n UTF8_STRING \n\ntext/html\n"),
            vec!["text/plain", "UTF8_STRING", "text/html"]
        );
        assert_eq!(parse_mimes(""), Vec::<String>::new());
        assert_eq!(parse_mimes("  \n \n"), Vec::<String>::new());
    }

    // ---- construction probes -------------------------------------------

    #[test]
    fn wl_with_pins_requires_both_helpers() {
        let dir = tempfile::tempdir().unwrap();
        let pins = whitelist::PinnedBins::resolve_in(&[dir.path().to_path_buf()]);
        assert!(WlClipboard::with_pins(&pins).is_none());

        // Half the package is not a backend - writes would be dead.
        write_exe(dir.path(), "wl-copy", &wl_copy_script(dir.path()));
        let pins = whitelist::PinnedBins::resolve_in(&[dir.path().to_path_buf()]);
        assert!(WlClipboard::with_pins(&pins).is_none());

        write_exe(dir.path(), "wl-paste", &wl_paste_script(dir.path()));
        let pins = whitelist::PinnedBins::resolve_in(&[dir.path().to_path_buf()]);
        let cb = WlClipboard::with_pins(&pins).expect("both pins resolve");
        assert!(cb.wl_copy.is_absolute() && cb.wl_paste.is_absolute());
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

    // ---- hermetic spawn paths (fake helpers via resolve_in) -----------

    #[tokio::test]
    async fn wl_clipboard_roundtrip_via_fakes() {
        let dir = tempfile::tempdir().unwrap();
        write_exe(dir.path(), "wl-copy", &wl_copy_script(dir.path()));
        write_exe(dir.path(), "wl-paste", &wl_paste_script(dir.path()));
        let pins = whitelist::PinnedBins::resolve_in(&[dir.path().to_path_buf()]);
        let cb = WlClipboard::with_pins(&pins).unwrap();

        // Empty selection: reads report None / empty, not errors.
        assert_eq!(cb.get_text().await.unwrap(), None);
        assert!(cb.list_mimes().await.unwrap().is_empty());

        cb.set_text("hello clipboard").await.unwrap();
        assert_eq!(
            cb.get_text().await.unwrap().as_deref(),
            Some("hello clipboard")
        );
        let mimes = cb.list_mimes().await.unwrap();
        assert!(mimes.contains(&"text/plain".to_string()), "{mimes:?}");

        cb.clear().await.unwrap();
        assert_eq!(cb.get_text().await.unwrap(), None);
        assert!(cb.list_mimes().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn wl_clipboard_binary_payload_and_failures() {
        let dir = tempfile::tempdir().unwrap();
        write_exe(dir.path(), "wl-copy", &wl_copy_script(dir.path()));
        write_exe(dir.path(), "wl-paste", &wl_paste_script(dir.path()));
        let pins = whitelist::PinnedBins::resolve_in(&[dir.path().to_path_buf()]);
        let cb = WlClipboard::with_pins(&pins).unwrap();

        // Payloads with newlines/metacharacters cross stdin untouched -
        // they never pass through argv or a shell.
        let payload = "line1\nline2; rm -rf / $(evil) `x` 'quoted' é";
        cb.set_text(payload).await.unwrap();
        assert_eq!(cb.get_text().await.unwrap().as_deref(), Some(payload));

        // A failing wl-copy surfaces as an error on the write path.
        write_exe(dir.path(), "wl-copy", "#!/bin/sh\nexit 1\n");
        assert!(cb.set_text("x").await.is_err());
        assert!(cb.clear().await.is_err());
    }

}
