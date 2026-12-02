//! Pinned-binary resolution - retained as the explicit statement that the
//! server spawns **no** external helpers. Every desktop capability now uses
//! an in-process protocol/D-Bus/IPC client (Wayland protocols,
//! `wl-clipboard-rs`, Hyprland IPC socket, `kdotool` library). The set is
//! empty by design: there is no binary to pin and no `PATH` surface to
//! hijack.
//!
//! `busctl`/`gdbus` are deliberately absent - generic D-Bus clients are
//! arbitrary-exec primitives; D-Bus work happens in-process via
//! `zbus`/`dbus` inside the relevant crates.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Binaries that provider code may spawn internally, pinned to absolute
/// paths at startup.
pub const WHITELIST: &[&str] = &[];

/// The command set resolved to absolute paths, pinned at startup.
///
/// Resolution happens once: every member is looked up along `PATH`, and the
/// first executable hit is canonicalized and stored. A member absent from
/// `PATH` is simply unpinned - [`PinnedBins::get`] then returns `None` and
/// the provider reports the backend as unavailable.
#[derive(Debug, Clone, Default)]
pub struct PinnedBins {
    bins: HashMap<String, PathBuf>,
}

impl PinnedBins {
    /// Resolve every member along `PATH` exactly once.
    pub fn resolve() -> Self {
        let path_var = std::env::var_os("PATH").unwrap_or_default();
        let dirs: Vec<PathBuf> = std::env::split_paths(&path_var).collect();
        Self::resolve_in(&dirs)
    }

    /// Resolution against an explicit directory list - factored out for
    /// hermetic tests (mutating `PATH` inside a test process is unsound).
    pub(crate) fn resolve_in(dirs: &[PathBuf]) -> Self {
        let mut bins = HashMap::with_capacity(WHITELIST.len());
        'members: for name in WHITELIST {
            for dir in dirs {
                let candidate = dir.join(name);
                if is_executable(&candidate)
                    && let Ok(abs) = candidate.canonicalize()
                {
                    bins.insert((*name).to_string(), abs);
                    continue 'members;
                }
            }
        }
        Self { bins }
    }

    /// The pinned path for `name`, if resolved at startup.
    pub fn get(&self, name: &str) -> Option<&Path> {
        self.bins.get(name).map(PathBuf::as_path)
    }

    /// Whether `name` was resolved at pin time.
    pub fn is_available(&self, name: &str) -> bool {
        self.bins.contains_key(name)
    }
}

/// Search `PATH` once and pin the set - process-wide. Every caller (each
/// provider's pin field) shares the single snapshot taken on first use, so
/// resolution can never observe a `PATH` mutated between two construction
/// sites.
pub fn resolve_binaries() -> PinnedBins {
    static SHARED: std::sync::OnceLock<PinnedBins> = std::sync::OnceLock::new();
    SHARED.get_or_init(PinnedBins::resolve).clone()
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.is_file()
        && path
            .metadata()
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitelist_is_empty_by_design() {
        assert!(WHITELIST.is_empty());
        let pins = PinnedBins::resolve();
        assert!(pins.get("hyprctl").is_none());
        assert!(!pins.is_available("kdotool"));
        assert!(!pins.is_available("riverctl"));
    }
}
