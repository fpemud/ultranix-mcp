//! Application index and launch, backed by GIO's desktop database.
//!
//! Listing enumerates `applications/*.desktop` under the **standard** XDG
//! data dirs (via the `xdg` crate: `$XDG_DATA_HOME` then each
//! `$XDG_DATA_DIRS`, falling back to the spec defaults) and parses each
//! file with `gio::DesktopAppInfo`. No non-standard flatpak/snap/nix dirs
//! are hardcoded - the caller's environment decides via `XDG_DATA_DIRS`.
//!
//! Launch resolves a query through steel-hand's specificity tiers (exact
//! id > exact name > unique executable > unique word-prefix > unique
//! substring) and hands it to `gio::DesktopAppInfo::launch`, so a launch
//! from this server behaves exactly like a user script calling GIO:
//! D-Bus activation for `DBusActivatable` apps, `Terminal=true` wrapped
//! by GIO's configured terminal, no pid is ever returned (the app is
//! launched and forgotten, never referenced by pid).
//!
//! GIO owns the spawn. We never shell, never parse `Exec` for launching,
//! and never sanitise a child environment beyond what GIO does - any
//! imperfection in that path is GIO's, not this server's.

use std::path::PathBuf;

use anyhow::Result;
use async_trait::async_trait;
use gio::prelude::*;

use crate::traits::{AppInfo, AppProvider, LaunchError, LaunchOutcome};

/// Wayland-session app index/launcher. Stateless: scans on demand.
#[derive(Default)]
pub struct AppsProvider;

impl AppsProvider {
    pub fn new() -> Self {
        // GIO/GLib needs its type system before any DesktopAppInfo use.
        // Idempotent; safe on every construction.
        let _ = glib::init();
        Self
    }
}

// ---------------------------------------------------------------------------
// .desktop discovery (standard XDG dirs only)
// ---------------------------------------------------------------------------

/// Standard data roots that normally hold `applications/*.desktop`:
/// `$XDG_DATA_HOME` then each `$XDG_DATA_DIRS`, per the freedesktop Base
/// Directory spec. Non-standard dirs (flatpak/snap/nix) are deliberately
/// not added - the environment's `XDG_DATA_DIRS` decides.
fn data_dirs() -> Vec<PathBuf> {
    match xdg::BaseDirectories::new() {
        Ok(xdg) => {
            let mut dirs = Vec::with_capacity(1 + xdg.get_data_dirs().len());
            dirs.push(xdg.get_data_home());
            dirs.extend(xdg.get_data_dirs());
            dirs
        }
        Err(_) => {
            // Spec defaults when HOME/XDG are unusable.
            let mut dirs = Vec::new();
            if let Some(home) = std::env::var_os("HOME") {
                dirs.push(PathBuf::from(home).join(".local/share"));
            }
            dirs.push("/usr/local/share".into());
            dirs.push("/usr/share".into());
            dirs
        }
    }
}

/// Every `applications/*.desktop` file under the data dirs, with its
/// data-dir-relative id (`org.kde.kate.desktop`).
fn desktop_files() -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for base in data_dirs() {
        let apps_dir = base.join("applications");
        let Ok(rd) = std::fs::read_dir(&apps_dir) else {
            continue;
        };
        let mut stack: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir() || p.extension().and_then(|s| s.to_str()) == Some("desktop"))
            .collect();
        while let Some(p) = stack.pop() {
            if p.is_dir() {
                if let Ok(sub) = std::fs::read_dir(&p) {
                    stack.extend(sub.flatten().map(|e| e.path()));
                }
                continue;
            }
            let rel = p
                .strip_prefix(&base)
                .unwrap_or(&p)
                .to_string_lossy()
                .into_owned();
            if !seen.insert(rel.clone()) {
                continue;
            }
            out.push((p, rel));
        }
    }
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

// ---------------------------------------------------------------------------
// Exec parsing (freedesktop, no shell). Used only by `resolve` to match
// on an app's executable basename; launching itself never parses `Exec` -
// GIO does that.
// ---------------------------------------------------------------------------

/// Parse an `Exec=` line into argv, honouring single/double quoting and
/// backslash escapes, then stripping field codes (`%f %F %u %U %i %c
/// %k %v %m`) and collapsing `%%` to `%`.
fn exec_to_argv(exec: &str) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut in_quote: Option<char> = None;
    let mut chars = exec.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' | '\'' if in_quote.is_none() => in_quote = Some(c),
            _ if Some(c) == in_quote => in_quote = None,
            '\\' => match chars.peek() {
                Some(&n) => {
                    cur.push(n);
                    chars.next();
                }
                None => cur.push('\\'),
            },
            ' ' | '\t' if in_quote.is_none() => {
                if !cur.is_empty() {
                    args.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        args.push(cur);
    }
    // Strip field codes, unescape %%.
    args.into_iter()
        .map(|a| strip_field_codes(&a))
        .filter(|a| !a.is_empty())
        .collect()
}

fn strip_field_codes(tok: &str) -> String {
    let mut out = String::with_capacity(tok.len());
    let mut chars = tok.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%' {
            match chars.peek() {
                Some('f') | Some('F') | Some('u') | Some('U') | Some('i') | Some('c') | Some('k')
                | Some('v') | Some('m') => {
                    chars.next();
                    continue;
                }
                Some('%') => {
                    chars.next();
                    out.push('%');
                }
                _ => out.push('%'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn exec_argv0(exec: &str) -> String {
    exec_to_argv(exec).into_iter().next().unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Resolution (steel-hand tiers)
// ---------------------------------------------------------------------------

/// Collapse a string to lowercase alphanumeric words separated by single
/// spaces (`_norm`).
fn norm(s: &str) -> String {
    let mut out = String::new();
    let mut prev_space = true;
    for c in s.chars() {
        if c.is_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Why a query did not resolve to exactly one app.
#[derive(Debug)]
pub enum ResolveError {
    /// Query was blank.
    Empty,
    /// No app matched; `suggestions` are close-name alternatives.
    NoMatch { query: String, suggestions: Vec<String> },
    /// More than one app matched; `candidates` are `name (id)` strings.
    Ambiguous { query: String, candidates: Vec<String> },
}

/// Resolve `query` to one [`AppInfo`] using steel-hand's tiers.
pub fn resolve(apps: &[AppInfo], query: &str) -> Result<AppInfo, ResolveError> {
    let q = query.trim();
    if q.is_empty() {
        return Err(ResolveError::Empty);
    }
    // Tier 1: exact id (with or without .desktop).
    for cand in [q.to_string(), format!("{q}.desktop")] {
        if let Some(a) = apps.iter().find(|a| a.id == cand) {
            return Ok(a.clone());
        }
    }
    // Tier 2: case-insensitive id / exact name.
    let ql = q.to_lowercase();
    for a in apps {
        if a.id.to_lowercase() == ql
            || a.id.to_lowercase() == format!("{ql}.desktop")
            || a.name.to_lowercase() == ql
        {
            return Ok(a.clone());
        }
    }
    let qn = norm(q);
    if qn.is_empty() {
        return Err(ResolveError::NoMatch {
            query: q.to_string(),
            suggestions: Vec::new(),
        });
    }
    let rows: Vec<(&AppInfo, String, String, String)> = apps
        .iter()
        .map(|a| {
            let id_wo = a.id.trim_end_matches(".desktop").to_string();
            (a, norm(&a.name), norm(&id_wo), norm(&exec_argv0(&a.exec)))
        })
        .collect();

    let ambiguous = |q: &str, amb: Vec<&AppInfo>| ResolveError::Ambiguous {
        query: q.to_string(),
        candidates: amb
            .iter()
            .map(|a| format!("{} ({})", a.name, a.id))
            .collect(),
    };

    // Tier 3: exact normalized name or id -> shortest name wins.
    let exact: Vec<&AppInfo> = rows
        .iter()
        .filter(|(_, n, id, _)| qn == *n || qn == *id)
        .map(|(a, _, _, _)| *a)
        .collect();
    if !exact.is_empty() {
        let mut exact = exact;
        exact.sort_by_key(|a| (a.name.len(), a.id.clone()));
        return Ok(exact[0].clone());
    }
    // Tier 4: exact executable basename or last reverse-DNS component,
    // unique.
    let exact_exe: Vec<&AppInfo> = rows
        .iter()
        .filter(|(_, _n, id, exe)| {
            qn == *exe || id.split_whitespace().next_back().is_some_and(|last| qn == last)
        })
        .map(|(a, _, _, _)| *a)
        .collect();
    if exact_exe.len() == 1 {
        return Ok(exact_exe[0].clone());
    }
    if !exact_exe.is_empty() {
        return Err(ambiguous(q, exact_exe));
    }
    // Tier 5: unique word-prefix of name or id.
    let prefix: Vec<&AppInfo> = rows
        .iter()
        .filter(|(_, n, id, _)| {
            n.split_whitespace().any(|w| w.starts_with(&qn))
                || id.split_whitespace().any(|w| w.starts_with(&qn))
        })
        .map(|(a, _, _, _)| *a)
        .collect();
    if prefix.len() == 1 {
        return Ok(prefix[0].clone());
    }
    if !prefix.is_empty() {
        return Err(ambiguous(q, prefix));
    }
    // Tier 6: unique substring of name or id.
    let sub: Vec<&AppInfo> = rows
        .iter()
        .filter(|(_, n, id, _)| n.contains(&qn) || id.contains(&qn))
        .map(|(a, _, _, _)| *a)
        .collect();
    if sub.len() == 1 {
        return Ok(sub[0].clone());
    }
    if !sub.is_empty() {
        return Err(ambiguous(q, sub));
    }
    // Tier 7: near misses - keywords / generic name / fuzzy, suggested
    // but never launched.
    let mut scored: Vec<(f64, String)> = Vec::new();
    for (a, n, id, _) in &rows {
        let kws = a.keywords.iter().any(|k| norm(k).contains(&qn));
        let generic = norm(&a.generic_name);
        let sc = if kws || (!generic.is_empty() && generic.contains(&qn)) {
            0.65
        } else {
            fuzzy(&qn, n).max(fuzzy(&qn, id)) * 0.7
        };
        scored.push((sc, format!("{} ({})", a.name, a.id)));
    }
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let suggestions = scored
        .into_iter()
        .filter(|(sc, _)| *sc >= 0.3)
        .take(5)
        .map(|(_, s)| s)
        .collect();
    Err(ResolveError::NoMatch {
        query: q.to_string(),
        suggestions,
    })
}

/// Simple fuzzy similarity 0..=1 (subsequence ratio).
fn fuzzy(a: &str, b: &str) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let mut it = b.chars();
    let mut matched = 0usize;
    let mut last = 0usize;
    for (i, ca) in a.chars().enumerate() {
        for (j, cb) in it.by_ref().enumerate() {
            if ca == cb {
                matched += 1;
                last = j;
                break;
            }
        }
        if matched == 0 && last == 0 && i > 0 {
            break;
        }
    }
    matched as f64 / a.chars().count().max(1) as f64
}

// ---------------------------------------------------------------------------
// AppProvider
// ---------------------------------------------------------------------------

#[async_trait]
impl AppProvider for AppsProvider {
    async fn list_apps(&self) -> Result<Vec<AppInfo>> {
        let mut out = Vec::new();
        for (path, _rel) in desktop_files() {
            let Some(info) = gio::DesktopAppInfo::from_filename(&path) else {
                continue;
            };
            // Only real applications (Type=Application) - never
            // Link/Directory desktop files.
            if let Some(t) = info.string("Type") {
                if t.to_string() != "Application" {
                    continue;
                }
            }
            if !info.should_show() {
                continue;
            }
            let id = info
                .id()
                .map(|s| s.to_string())
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            out.push(AppInfo {
                id,
                name: info.name().to_string(),
                exec: info
                    .commandline()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                icon: info.string("Icon").map(|s| s.to_string()).unwrap_or_default(),
                comment: info.description().map(|s| s.to_string()).unwrap_or_default(),
                generic_name: info.generic_name().map(|s| s.to_string()).unwrap_or_default(),
                keywords: info.keywords().into_iter().map(|k| k.to_string()).collect(),
                no_display: info.is_nodisplay(),
                hidden: info.is_hidden(),
                terminal: info.boolean("Terminal"),
                dbus_activatable: info.boolean("DBusActivatable"),
            });
        }
        Ok(out)
    }

    async fn launch(&self, query: &str) -> Result<LaunchOutcome, LaunchError> {
        let apps = self
            .list_apps()
            .await
            .map_err(|e| LaunchError::Launch(e.to_string()))?;
        let app = resolve(&apps, query).map_err(|e| LaunchError::Resolve(match e {
            ResolveError::Empty => "empty application name".to_string(),
            ResolveError::NoMatch { query, suggestions } => {
                let sugg = if suggestions.is_empty() {
                    "none".to_string()
                } else {
                    suggestions.join(", ")
                };
                format!(
                    "no application matches '{query}' - only an exact name/id or a \
                     unique part of a name is launched. Close matches: {sugg}"
                )
            }
            ResolveError::Ambiguous {
                query,
                candidates,
            } => format!(
                "'{query}' matches {} applications, be more specific: {}",
                candidates.len(),
                candidates.join(", ")
            ),
        }))?;
        let info = gio::DesktopAppInfo::new(&app.id).ok_or_else(|| {
            LaunchError::Launch(format!("'{}' is not in the desktop database", app.id))
        })?;
        // No files/URIs: GIO expands %f/%F/%u/%U to empty, exactly like a
        // user script calling `gio launch`. D-Bus activation for
        // DBusActivatable apps and Terminal=true wrapping are GIO's.
        info.launch(&[], None::<&gio::AppLaunchContext>)
            .map_err(|e| LaunchError::Launch(e.to_string()))?;
        Ok(LaunchOutcome {
            id: app.id,
            name: app.name,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_exec_quoting_and_field_codes() {
        assert_eq!(
            exec_to_argv(r#"foo --bar "baz qux" %U %F"#),
            vec!["foo", "--bar", "baz qux"]
        );
        assert_eq!(exec_to_argv(r#"foo \%literal"#), vec!["foo", "%literal"]);
        assert_eq!(exec_to_argv("foo %F %i bar"), vec!["foo", "bar"]);
        assert_eq!(exec_to_argv("foo 'a b' c"), vec!["foo", "a b", "c"]);
        // A single quoted token that is only a field code collapses away.
        assert_eq!(exec_to_argv(r#"foo "%F""#), vec!["foo"]);
    }

    #[test]
    fn norm_collapses_to_words() {
        assert_eq!(norm("Firefox  Web Browser"), "firefox web browser");
        assert_eq!(norm("  org.kde.kate  "), "org kde kate");
        assert_eq!(norm("a1-b2_c3"), "a1 b2 c3");
    }

    fn app(id: &str, name: &str, exec: &str) -> AppInfo {
        AppInfo {
            id: id.into(),
            name: name.into(),
            exec: exec.into(),
            icon: String::new(),
            comment: String::new(),
            generic_name: String::new(),
            keywords: vec![],
            no_display: false,
            hidden: false,
            terminal: false,
            dbus_activatable: false,
        }
    }

    #[test]
    fn resolve_tiers_prefer_exact() {
        let apps = vec![
            app("org.kde.kate.desktop", "Kate", "kate %F"),
            app("org.gnome.gedit.desktop", "Text Editor", "gedit %F"),
        ];
        // Exact id.
        assert_eq!(resolve(&apps, "org.kde.kate").unwrap().name, "Kate");
        assert_eq!(resolve(&apps, "org.kde.kate.desktop").unwrap().name, "Kate");
        // Exact name.
        assert_eq!(resolve(&apps, "Text Editor").unwrap().name, "Text Editor");
        // Unique substring.
        assert_eq!(resolve(&apps, "kate").unwrap().name, "Kate");
        assert_eq!(resolve(&apps, "gedit").unwrap().name, "Text Editor");
    }

    #[test]
    fn resolve_ambiguous_rejected() {
        let apps = vec![
            app("a.editor.desktop", "Editor One", "editorone"),
            app("b.editor.desktop", "Editor Two", "editortwo"),
        ];
        let e = resolve(&apps, "editor").unwrap_err();
        assert!(matches!(e, ResolveError::Ambiguous { .. }));
    }

    #[test]
    fn resolve_no_match_suggests() {
        let apps = vec![
            app("org.kde.kate.desktop", "Kate", "kate"),
            app("org.gnome.gedit.desktop", "Text Editor", "gedit"),
        ];
        let e = resolve(&apps, "calc").unwrap_err();
        match e {
            ResolveError::NoMatch { suggestions, .. } => assert!(suggestions.is_empty()),
            _ => panic!("expected NoMatch"),
        }
    }

    #[test]
    fn resolve_blank_is_empty() {
        assert!(matches!(resolve(&[], "  ").unwrap_err(), ResolveError::Empty));
    }
}
