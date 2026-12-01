//! Shared provider helpers - the single home for code the provider
//! backends used to carry as private copies.
//!
//! Shared families:
//!
//! - **`hyprctl` degraded-read helpers**(`parse_cursorpos`,
//!   [`hyprctl_cursorpos`], [`hyprctl_monitors`], [`hyprctl_screen_size`]):
//!   backends without their own read channel (e.g. `grim`) reuse
//!   Hyprland's IPC for cursor position / monitor inventory. The binary is
//!   always the canonicalized path pinned by
//!   [`crate::security::whitelist`] at construction and spawned under the
//!   scrubbed env + timeouts of [`crate::security::spawn`].
//! - [`OutputInfo`] (the `wl_output` geometry record used by the two
//!   in-process Wayland backends) and the `ULTRANIX_SCREEN_*` screen-size
//!   parsers ([`parse_screen_size`], [`screen_size_from_env`],
//!   [`parse_monitors_extent`]).

// Every consumer of this module is feature-gated (`wayland`, `a11y`,
// `vision`), so under `--no-default-features` nothing uses it -
// dead-code warnings there are feature-shape artifacts, not real drift.
#![allow(dead_code)]

use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;

// ---------------------------------------------------------------------------
// hyprctl helpers
// ---------------------------------------------------------------------------

/// Parse `hyprctl cursorpos` output - modern JSON `{"x":N,"y":M}` or the
/// legacy `x, y` pair.
pub(crate) fn parse_cursorpos(s: &str) -> Option<(i32, i32)> {
    let t = s.trim();
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        let x = v.get("x")?.as_i64()?;
        let y = v.get("y")?.as_i64()?;
        return Some((x as i32, y as i32));
    }
    let (xs, ys) = t.split_once(',')?;
    Some((xs.trim().parse().ok()?, ys.trim().parse().ok()?))
}

/// Pinned `hyprctl -j cursorpos`, scrubbed env, bounded wait.
pub(crate) async fn hyprctl_cursorpos(bin: &Path) -> Result<(i32, i32)> {
    let mut cmd = crate::security::spawn::command(bin, &["-j", "cursorpos"]);
    let out =
        crate::security::spawn::output_within(&mut cmd, crate::security::spawn::SUBPROCESS_TIMEOUT)
            .await
            .context("run hyprctl cursorpos")?;
    if !out.status.success() {
        bail!("hyprctl cursorpos exited {}", out.status);
    }
    parse_cursorpos(&String::from_utf8_lossy(&out.stdout))
        .ok_or_else(|| anyhow!("unparseable hyprctl cursorpos output"))
}

/// Pinned `hyprctl -j monitors`, scrubbed env, bounded wait. Returns the
/// raw compositor JSON array (per-monitor records).
pub(crate) async fn hyprctl_monitors(bin: &Path) -> Result<Value> {
    let mut cmd = crate::security::spawn::command(bin, &["-j", "monitors"]);
    let out =
        crate::security::spawn::output_within(&mut cmd, crate::security::spawn::SUBPROCESS_TIMEOUT)
            .await
            .context("run hyprctl monitors")?;
    if !out.status.success() {
        bail!("hyprctl monitors exited {}", out.status);
    }
    serde_json::from_slice(&out.stdout).context("parse hyprctl monitors JSON")
}

/// Best-effort desktop extent via `hyprctl -j monitors` (blocking; used
/// only at provider construction). `None` off Hyprland - `bin` is the
/// pinned whitelisted path under a scrubbed env, and the wait is bounded
/// so a wedged helper cannot stall provider detection.
pub(crate) fn hyprctl_screen_size(bin: &Path) -> Option<(i32, i32)> {
    let mut cmd = crate::security::spawn::std_command(bin, &["-j", "monitors"]);
    let out = crate::security::spawn::std_output_within(
        &mut cmd,
        crate::security::spawn::SUBPROCESS_TIMEOUT,
    )?;
    if !out.status.success() {
        return None;
    }
    parse_monitors_extent(&out.stdout)
}

// ---------------------------------------------------------------------------
// Screen-size parsing
// ---------------------------------------------------------------------------

/// Combined screen-size env var (`"1920x1080"`); per-axis
/// `ULTRANIX_SCREEN_WIDTH`/`ULTRANIX_SCREEN_HEIGHT` are the fallback.
pub(crate) const ENV_SCREEN_SIZE: &str = "ULTRANIX_SCREEN_SIZE";
pub(crate) const ENV_SCREEN_W: &str = "ULTRANIX_SCREEN_WIDTH";
pub(crate) const ENV_SCREEN_H: &str = "ULTRANIX_SCREEN_HEIGHT";

/// Parse `"WxH"` (also `"W,H"`) into positive pixel dimensions.
pub(crate) fn parse_screen_size(s: &str) -> Option<(i32, i32)> {
    let t = s.trim();
    let (w, h) = t
        .split_once(['x', 'X', ','])
        .map(|(w, h)| (w.trim(), h.trim()))?;
    let (w, h) = (w.parse().ok()?, h.parse().ok()?);
    (w > 0 && h > 0).then_some((w, h))
}

/// Screen bounds from `ULTRANIX_SCREEN_SIZE`, else the per-axis
/// `ULTRANIX_SCREEN_WIDTH`/`ULTRANIX_SCREEN_HEIGHT` pair. The getter
/// indirection keeps this testable without touching process env.
pub(crate) fn screen_size_from_env(get: impl Fn(&str) -> Option<String>) -> Option<(i32, i32)> {
    if let Some(wh) = get(ENV_SCREEN_SIZE).and_then(|v| parse_screen_size(&v)) {
        return Some(wh);
    }
    let w: i32 = get(ENV_SCREEN_W)?.trim().parse().ok()?;
    let h: i32 = get(ENV_SCREEN_H)?.trim().parse().ok()?;
    (w > 0 && h > 0).then_some((w, h))
}

/// Bounding box of `hyprctl -j monitors` output (position + logical size).
pub(crate) fn parse_monitors_extent(bytes: &[u8]) -> Option<(i32, i32)> {
    let arr = serde_json::from_slice::<Value>(bytes)
        .ok()?
        .as_array()?
        .clone();
    let (mut w, mut h) = (0i64, 0i64);
    for m in &arr {
        let (Some(x), Some(y), Some(mw), Some(mh)) = (
            m.get("x").and_then(|v| v.as_i64()),
            m.get("y").and_then(|v| v.as_i64()),
            m.get("width").and_then(|v| v.as_i64()),
            m.get("height").and_then(|v| v.as_i64()),
        ) else {
            continue;
        };
        w = w.max(x + mw);
        h = h.max(y + mh);
    }
    (w > 0 && h > 0).then_some((w as i32, h as i32))
}

// ---------------------------------------------------------------------------
// wl_output geometry record
// ---------------------------------------------------------------------------

/// Accumulated `wl_output` geometry - the full field set of
/// `wlr_capture` (name/make/model/refresh/scale are unused by
/// `wlr_input`, which only needs the layout rect).
#[derive(Clone, Default)]
pub(crate) struct OutputInfo {
    pub(crate) name: String,
    pub(crate) make: String,
    pub(crate) model: String,
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) refresh_millihz: i32,
    pub(crate) scale: i32,
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_cursorpos_json_and_pair() {
        assert_eq!(parse_cursorpos("{\"x\":1017,\"y\":664}"), Some((1017, 664)));
        assert_eq!(parse_cursorpos("1234, 567"), Some((1234, 567)));
        assert_eq!(parse_cursorpos("garbage"), None);
        // JSON takes precedence when it parses; negative coords pass through.
        assert_eq!(parse_cursorpos("{\"x\":-5,\"y\":2}"), Some((-5, 2)));
        assert_eq!(parse_cursorpos("  7,8  "), Some((7, 8)));
        assert_eq!(parse_cursorpos(""), None);
        assert_eq!(parse_cursorpos("1,2,3"), None);
        // JSON without x/y falls back to the pair form, which then fails.
        assert_eq!(parse_cursorpos("{\"a\":1}"), None);
    }

    #[test]
    fn parse_screen_size_accepts_common_forms() {
        assert_eq!(parse_screen_size("1920x1080"), Some((1920, 1080)));
        assert_eq!(parse_screen_size("3840X2160"), Some((3840, 2160)));
        assert_eq!(parse_screen_size("1024,768"), Some((1024, 768)));
        assert_eq!(parse_screen_size(" 2560 x 1440 "), Some((2560, 1440)));
        assert_eq!(parse_screen_size("garbage"), None);
        assert_eq!(parse_screen_size("1920x"), None);
        assert_eq!(parse_screen_size("0x1080"), None);
        assert_eq!(parse_screen_size("-1x10"), None);
    }

    #[test]
    fn screen_size_from_env_prefers_combined_then_pair() {
        let env = |pairs: &[(&str, &str)]| {
            let pairs: Vec<(String, String)> = pairs
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect();
            move |key: &str| pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
        };
        assert_eq!(
            screen_size_from_env(env(&[("ULTRANIX_SCREEN_SIZE", "3440x1440")])),
            Some((3440, 1440))
        );
        assert_eq!(
            screen_size_from_env(env(&[
                ("ULTRANIX_SCREEN_WIDTH", "2560"),
                ("ULTRANIX_SCREEN_HEIGHT", "1440"),
            ])),
            Some((2560, 1440))
        );
        // Combined wins over the per-axis pair.
        assert_eq!(
            screen_size_from_env(env(&[
                ("ULTRANIX_SCREEN_SIZE", "1920x1080"),
                ("ULTRANIX_SCREEN_WIDTH", "9999"),
                ("ULTRANIX_SCREEN_HEIGHT", "9999"),
            ])),
            Some((1920, 1080))
        );
        assert_eq!(screen_size_from_env(env(&[])), None);
        assert_eq!(
            screen_size_from_env(env(&[("ULTRANIX_SCREEN_SIZE", "bogus")])),
            None
        );
    }

    #[test]
    fn parse_monitors_extent_takes_layout_bounding_box() {
        let json = br#"[
            {"x":0,"y":0,"width":1920,"height":1080},
            {"x":1920,"y":-300,"width":2560,"height":1440}
        ]"#;
        assert_eq!(parse_monitors_extent(json), Some((4480, 1140)));
        assert_eq!(parse_monitors_extent(b"[]"), None);
        assert_eq!(parse_monitors_extent(b"not json"), None);
        // Entries missing a field are skipped.
        let partial = br#"[{"x":0,"y":0,"width":800}, {"x":0,"y":0,"width":640,"height":480}]"#;
        assert_eq!(parse_monitors_extent(partial), Some((640, 480)));
    }

}
