//! Process-wide environment lock for tests.
//!
//! `std::env::set_var` / `remove_var` mutate global process state, and the
//! lib test harness runs every module on parallel threads. Tests that read or
//! write environment variables therefore all share this one lock; per-module
//! locks are not enough because the variables overlap across providers
//! (`WAYLAND_DISPLAY`, `XDG_RUNTIME_DIR`, `XDG_CURRENT_DESKTOP`, ...).

use std::sync::{Mutex, MutexGuard};

static ENV_LOCK: Mutex<()> = Mutex::new(());

/// Serialize a test that mutates or depends on process environment.
///
/// Poison-tolerant: a panicking test must not turn every later env test into
/// a secondary failure.
pub(crate) fn lock() -> MutexGuard<'static, ()> {
    ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}
