//! Keyboard layout (RMLVO) auto-detection, ported from steel-hand's
//! `keymap.py` detection chain and restricted to config-file + env
//! parsing (no subprocesses, no shell).
//!
//! Sources tried in order, first non-empty `layout` wins:
//! 1. `XKB_DEFAULT_*` env vars (rules/model/layout/variant/options).
//! 2. sway: `~/.config/sway/config` + `config.d/*` (`input * { xkb_layout ... }`).
//! 3. Hyprland: `~/.config/hypr/hyprland.conf` + `hypr/*.conf`
//!    (`input { kb_layout ... }`).
//! 4. niri: `~/.config/niri/config.kdl` (`input { keyboard { xkb.layout ... } }`).
//! 5. KDE: `~/.config/kxkbrc` (`[Layout] LayoutList=... VariantList=...`).
//!
//! The detected layout feeds [`crate::providers::wlr_input::build_keymap`]
//! so `type_text` uses the session's actual layout, not the XKB default.

use std::path::PathBuf;

/// Rules / model / layout / variant / options (XKB names). All empty
/// means "use XKB defaults".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rmlvo {
    pub rules: String,
    pub model: String,
    pub layout: String,
    pub variant: String,
    pub options: String,
}

impl Rmlvo {
    fn from_env() -> Self {
        let env = |k: &str| std::env::var(k).unwrap_or_default();
        Self {
            rules: env("XKB_DEFAULT_RULES"),
            model: env("XKB_DEFAULT_MODEL"),
            layout: env("XKB_DEFAULT_LAYOUT"),
            variant: env("XKB_DEFAULT_VARIANT"),
            options: env("XKB_DEFAULT_OPTIONS"),
        }
    }

    fn non_empty(&self) -> bool {
        !self.layout.is_empty()
    }
}

/// Detect the session RMLVO. Returns env defaults when nothing else is
/// found (which is exactly the previous behaviour).
pub fn detect() -> Rmlvo {
    let env = Rmlvo::from_env();
    if env.non_empty() {
        return env;
    }
    for path in config_files() {
        if let Some(r) = parse_file(&path)
            && r.non_empty()
        {
            return r;
        }
    }
    env
}

fn config_files() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let cfg = |p: &str| home.join(".config").join(p);
    let mut files = vec![cfg("sway/config"), cfg("niri/config.kdl"), cfg("kxkbrc")];
    // Hyprland drops includes from hyprland.conf - read them too.
    files.push(cfg("hypr/hyprland.conf"));
    if let Ok(rd) = std::fs::read_dir(cfg("hypr")) {
        let mut extra: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("conf"))
            .collect();
        extra.sort();
        files.extend(extra);
    }
    if let Ok(rd) = std::fs::read_dir(cfg("sway/config.d")) {
        let mut extra: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("conf"))
            .collect();
        extra.sort();
        files.extend(extra);
    }
    files
}

fn parse_file(path: &PathBuf) -> Option<Rmlvo> {
    let text = std::fs::read_to_string(path).ok()?;
    match path.file_name()?.to_str()? {
        "config.kdl" => parse_niri(&text),
        "kxkbrc" => parse_kxkbrc(&text),
        _ if path.to_string_lossy().contains("/sway/") => parse_sway(&text),
        _ => parse_hypr(&text),
    }
}

/// sway: `input * { xkb_layout "us,de" xkb_variant "" xkb_options "..." }`
fn parse_sway(text: &str) -> Option<Rmlvo> {
    let mut r = Rmlvo::default();
    for line in text.lines() {
        let line = strip_comment(line).trim();
        if line.starts_with("xkb_") {
            let (k, v) = line.split_once(' ')?;
            let v = unquote(v.trim());
            match k.trim() {
                "xkb_layout" => r.layout = v,
                "xkb_variant" => r.variant = v,
                "xkb_options" => r.options = v,
                "xkb_model" => r.model = v,
                "xkb_rules" => r.rules = v,
                _ => {}
            }
        }
    }
    if r.non_empty() {
        Some(r)
    } else {
        None
    }
}

/// Hyprland: `input { kb_layout = us,de kb_variant = "" kb_options = "..." }`
fn parse_hypr(text: &str) -> Option<Rmlvo> {
    let mut r = Rmlvo::default();
    let mut in_input = false;
    for line in text.lines() {
        let line = strip_comment(line).trim();
        if line.starts_with("input") && line.contains('{') {
            in_input = true;
            continue;
        }
        if line.starts_with('}') && in_input {
            in_input = false;
            continue;
        }
        if !in_input {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let v = unquote(v.trim());
        match k.trim() {
            "kb_layout" => r.layout = v,
            "kb_variant" => r.variant = v,
            "kb_options" => r.options = v,
            "kb_model" => r.model = v,
            "kb_rules" => r.rules = v,
            _ => {}
        }
    }
    if r.non_empty() {
        Some(r)
    } else {
        None
    }
}

/// niri: `input { keyboard { xkb.layout "us,de" } }`
fn parse_niri(text: &str) -> Option<Rmlvo> {
    let mut r = Rmlvo::default();
    for line in text.lines() {
        let line = strip_comment(line).trim();
        let line = line.trim_start_matches('}').trim();
        if let Some(rest) = line.strip_prefix("xkb.") {
            let Some((k, v)) = rest.split_once('"') else { continue };
            let v = v.split('"').next().unwrap_or("").to_string();
            match k.trim() {
                "layout" => r.layout = v,
                "variant" => r.variant = v,
                "options" => r.options = v,
                "model" => r.model = v,
                "rules" => r.rules = v,
                _ => {}
            }
        }
    }
    if r.non_empty() {
        Some(r)
    } else {
        None
    }
}

/// KDE: `[Layout]` section with `LayoutList`/`VariantList`/`Use`/`Options`.
fn parse_kxkbrc(text: &str) -> Option<Rmlvo> {
    let mut r = Rmlvo::default();
    let mut in_layout = false;
    for line in text.lines() {
        let line = line.trim();
        if line == "[Layout]" {
            in_layout = true;
            continue;
        }
        if in_layout && line.starts_with('[') {
            break;
        }
        if !in_layout {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        match k.trim() {
            "LayoutList" => r.layout = v.trim().to_string(),
            "VariantList" => r.variant = v.trim().to_string(),
            "Options" => r.options = v.trim().to_string(),
            "Model" => r.model = v.trim().to_string(),
            _ => {}
        }
    }
    if r.non_empty() {
        Some(r)
    } else {
        None
    }
}

fn strip_comment(line: &str) -> &str {
    line.split('#').next().unwrap_or(line)
}

fn unquote(s: &str) -> String {
    s.trim_matches('"').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sway_layout() {
        let text = r#"input "*" {
    xkb_layout "us,de"
    xkb_variant "colemak,"
    xkb_options "grp:alt_shift_toggle"
}
"#;
        let r = parse_sway(text).unwrap();
        assert_eq!(r.layout, "us,de");
        assert_eq!(r.variant, "colemak,");
        assert_eq!(r.options, "grp:alt_shift_toggle");
    }

    #[test]
    fn parses_hypr_layout() {
        let text = r#"
input {
    kb_layout = us,de
    kb_variant = colemak,
    kb_options = grp:alt_shift_toggle
}
"#;
        let r = parse_hypr(text).unwrap();
        assert_eq!(r.layout, "us,de");
        assert_eq!(r.variant, "colemak,");
        assert_eq!(r.options, "grp:alt_shift_toggle");
    }

    #[test]
    fn parses_niri_layout() {
        let text = r#"
input {
    keyboard {
        xkb.layout "us,de"
        xkb.variant "colemak,"
    }
}
"#;
        let r = parse_niri(text).unwrap();
        assert_eq!(r.layout, "us,de");
        assert_eq!(r.variant, "colemak,");
    }

    #[test]
    fn parses_kxkbrc_layout() {
        let text = "[Layout]\nLayoutList=us,de\nVariantList=colemak,\nOptions=grp:alt_shift_toggle\n";
        let r = parse_kxkbrc(text).unwrap();
        assert_eq!(r.layout, "us,de");
        assert_eq!(r.variant, "colemak,");
        assert_eq!(r.options, "grp:alt_shift_toggle");
    }

    #[test]
    fn no_layout_is_none() {
        assert!(parse_sway("bindsym $mod+Return exec kitty\n").is_none());
        assert!(parse_hypr("general { gap_size 5 }\n").is_none());
        assert!(parse_niri("output DP-1 { mode 2560x1440 }\n").is_none());
        assert!(parse_kxkbrc("[General]\nfoo=bar\n").is_none());
    }
}
