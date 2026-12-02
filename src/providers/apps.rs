//! Application index and launch, ported from steel-hand's `apps.py`.
//!
//! Scans the XDG data dirs for `applications/*.desktop`, parses the
//! `[Desktop Entry]` group, resolves a query through steel-hand's
//! specificity tiers (exact id > exact name > unique executable > unique
//! word-prefix > unique substring), and launches via the `.desktop`
//! `Exec` line parsed per the freedesktop spec - **no shell, no `sh -c`**.
//!
//! Launch is the one deliberate exception to the "server spawns no
//! external helpers" rule: the spawned process *is* the user-visible
//! action (the app the caller asked to start), not an internal helper.
//! The argv comes from the caller's own `.desktop` files, is parsed
//! strictly (quoting + field-code stripping), and is executed directly
//! with a sanitised environment in its own session - there is no `PATH`
//! hijack surface and no interpreter in the chain.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use async_trait::async_trait;

use crate::traits::{AppInfo, AppProvider, LaunchError, LaunchOutcome};

/// Wayland-session app index/launcher. Stateless: scans on demand.
#[derive(Default)]
pub struct AppsProvider;

impl AppsProvider {
    pub fn new() -> Self {
        Self
    }
}

// ---------------------------------------------------------------------------
// .desktop scanning + parsing
// ---------------------------------------------------------------------------

/// Standard data roots that normally hold `applications/*.desktop`
/// (flatpak, snap, nix, local, distro) - steel-hand's `_standard_app_dirs`.
fn data_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Ok(xdg) = std::env::var("XDG_DATA_DIRS") {
        for d in xdg.split(':').filter(|d| !d.is_empty()) {
            dirs.push(PathBuf::from(d));
        }
    }
    if dirs.is_empty() {
        dirs.push("/usr/local/share".into());
        dirs.push("/usr/share".into());
    }
    if let Some(home) = std::env::var_os("HOME") {
        let h = PathBuf::from(home);
        dirs.push(h.join(".local/share"));
        dirs.push(h.join(".local/share/flatpak/exports/share"));
    }
    dirs.push("/var/lib/flatpak/exports/share".into());
    dirs.push("/var/lib/snapd/desktop".into());
    dirs.push("/run/current-system/sw/share".into());
    dirs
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

/// Parse a `.desktop` file's `[Desktop Entry]` group. Returns `None` for
/// files that are not applications (Type != Application), are hidden or
/// `NoDisplay`, or fail `TryExec`.
fn parse_desktop(path: &Path, id: &str) -> Option<AppInfo> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut in_entry = false;
    let mut name = String::new();
    let mut exec = String::new();
    let mut icon = String::new();
    let mut comment = String::new();
    let mut generic_name = String::new();
    let mut keywords = String::new();
    let mut try_exec = String::new();
    let mut app_type = String::new();
    let mut no_display = false;
    let mut hidden = false;
    let mut terminal = false;
    let mut dbus_activatable = false;

    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let v = v.trim();
        match k.trim() {
            "Name" => name = v.to_string(),
            "Exec" => exec = v.to_string(),
            "Icon" => icon = v.to_string(),
            "Comment" => comment = v.to_string(),
            "GenericName" => generic_name = v.to_string(),
            "Keywords" => {
                keywords = v
                    .trim_matches(';')
                    .split(';')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(";");
            }
            "TryExec" => try_exec = v.to_string(),
            "Type" => app_type = v.to_string(),
            "NoDisplay" => no_display = parse_bool(v),
            "Hidden" => hidden = parse_bool(v),
            "Terminal" => terminal = parse_bool(v),
            "DBusActivatable" => dbus_activatable = parse_bool(v),
            _ => {}
        }
    }
    if !app_type.is_empty() && app_type != "Application" {
        return None;
    }
    if hidden || no_display || name.is_empty() {
        return None;
    }
    if !try_exec.is_empty() {
        let exe = exec_argv0(&try_exec);
        if !exe.is_empty() && !which(&exe) {
            return None;
        }
    }
    Some(AppInfo {
        id: id.to_string(),
        name,
        exec,
        icon,
        comment,
        generic_name,
        keywords: keywords.split(';').map(|s| s.to_string()).collect(),
        no_display,
        hidden,
        terminal,
        dbus_activatable,
    })
}

fn parse_bool(v: &str) -> bool {
    matches!(v, "true" | "True" | "TRUE" | "1")
}

fn exec_argv0(exec: &str) -> String {
    exec_to_argv(exec).into_iter().next().unwrap_or_default()
}

/// Is `exe` resolvable along `PATH`?
fn which(exe: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|d| {
        let c = d.join(exe);
        c.is_file()
            && std::fs::metadata(&c)
                .map(|m| m.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
    })
}

// ---------------------------------------------------------------------------
// Exec parsing (freedesktop, no shell)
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
// Launch
// ---------------------------------------------------------------------------

/// Sanitised child environment: ensure Wayland/D-Bus/XDG vars are
/// visible, extend `XDG_DATA_DIRS`, and drop interpreter-specific vars
/// that belong to the server, not the app.
fn launch_env() -> Vec<(String, String)> {
    fn set(env: &mut Vec<(String, String)>, k: &str, v: String) {
        env.retain(|(ek, _)| ek != k);
        env.push((k.to_string(), v));
    }
    let mut env: Vec<(String, String)> = std::env::vars().collect();
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| format!("/run/user/{}", unsafe { libc::getuid() }));
    set(&mut env, "XDG_RUNTIME_DIR", runtime.clone());
    if let Some(ws) = std::env::var_os("WAYLAND_DISPLAY") {
        set(&mut env, "WAYLAND_DISPLAY", ws.to_string_lossy().into_owned());
    }
    if let Some(d) = std::env::var_os("DISPLAY") {
        set(&mut env, "DISPLAY", d.to_string_lossy().into_owned());
    }
    if !env.iter().any(|(k, _)| k == "DBUS_SESSION_BUS_ADDRESS")
        && Path::new(&runtime).join("bus").exists()
    {
        set(&mut env, "DBUS_SESSION_BUS_ADDRESS", format!("unix:path={runtime}/bus"));
    }
    let home = std::env::var_os("HOME")
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    set(&mut env, "HOME", home.clone());
    // Extend XDG_DATA_DIRS so the app's own lookups see flatpak/snap.
    let mut dirs: Vec<String> = std::env::var("XDG_DATA_DIRS")
        .map(|d| d.split(':').map(|s| s.to_string()).collect())
        .unwrap_or_else(|_| vec!["/usr/local/share".into(), "/usr/share".into()]);
    for extra in [
        "/var/lib/flatpak/exports/share",
        &format!("{home}/.local/share/flatpak/exports/share"),
        "/var/lib/snapd/desktop",
    ] {
        if !dirs.contains(&extra.to_string()) {
            dirs.push(extra.to_string());
        }
    }
    set(&mut env, "XDG_DATA_DIRS", dirs.join(":"));
    // Vars that belong to our interpreter/runtime, never the app.
    for k in ["GDK_BACKEND", "PYTHONPATH", "PYTHONHOME", "PYTHONSTARTUP", "PYTHONUNBUFFERED"] {
        env.retain(|(ek, _)| ek != k);
    }
    env
}

/// Launch an app detached. Returns once the child has either exited
/// (fast failure) or survived a short watch window (running).
fn launch_detached(app: &AppInfo) -> Result<LaunchOutcome> {
    if app.terminal {
        bail!(
            "'{}' requires a terminal (Terminal=true) - ultranix-mcp does not \
             wrap apps in a terminal emulator",
            app.id
        );
    }
    let argv = exec_to_argv(&app.exec);
    if argv.is_empty() {
        bail!("application '{}' has no Exec line", app.id);
    }
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]);
    cmd.envs(launch_env());
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    cmd.current_dir(std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default());
    // Detach: own session, so the app survives the server and never gets
    // a Ctrl-C from the invoking terminal.
    // SAFETY: `setsid` has no preconditions beyond being called in the
    // child; the fork/exec sequence is exactly `posix_spawn`'s contract.
    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = cmd
        .spawn()
        .with_context(|| format!("cannot launch {}", argv[0]))?;
    let pid = child.id();
    let mut stderr = child.stderr.take();
    // Watch briefly: a launcher that exits non-zero in the first ~500 ms
    // is a fast failure we should report, not silently swallow.
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
    loop {
        match child.try_wait().context("wait application")? {
            Some(status) => {
                let mut msg = String::new();
                if let Some(mut err) = stderr.take() {
                    let _ = err.read_to_string(&mut msg);
                }
                if status.success() {
                    return Ok(LaunchOutcome {
                        id: app.id.clone(),
                        name: app.name.clone(),
                        pid: Some(pid),
                    });
                }
                bail!(
                    "'{}' failed (exit {}): {}",
                    argv[0],
                    status.code().unwrap_or(-1),
                    msg.trim().chars().take(300).collect::<String>()
                );
            }
            None => {
                if std::time::Instant::now() >= deadline {
                    // Still running - it is the app. Reap in the
                    // background so the server never accumulates zombies.
                    std::thread::spawn(move || {
                        let _ = child.wait();
                    });
                    return Ok(LaunchOutcome {
                        id: app.id.clone(),
                        name: app.name.clone(),
                        pid: Some(pid),
                    });
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// AppProvider
// ---------------------------------------------------------------------------

#[async_trait]
impl AppProvider for AppsProvider {
    async fn list_apps(&self) -> Result<Vec<AppInfo>> {
        Ok(desktop_files()
            .into_iter()
            .filter_map(|(p, id)| parse_desktop(&p, &id))
            .collect())
    }

    async fn launch(&self, query: &str) -> Result<LaunchOutcome, LaunchError> {
        let apps = self.list_apps().await.map_err(|e| LaunchError::Launch(e.to_string()))?;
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
        launch_detached(&app).map_err(|e| LaunchError::Launch(e.to_string()))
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
