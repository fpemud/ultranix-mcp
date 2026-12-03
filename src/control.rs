//! Shared AI-control / kill-switch state.
//!
//! One [`ControlState`] lives per server process, shared between the tool
//! layer (which checks the kill switch before injecting input and pulses
//! the indicator on every input action) and the on-screen STOP banner
//! (which the human clicks to engage the kill switch).
//!
//! Semantics (docs/TOOLS.md `control`):
//!
//! - **Kill switch** (`stopped`): engaged by the human pressing STOP on the
//!   banner. While engaged, every input-injection and state-changing tool is
//!   refused with `-32020 StoppedByUser`; `control resume` (or the banner's
//!   RESUME button) clears it.
//! - **Control active** (`active`): set by `pulse()` on every input action
//!   and by `control start`; cleared by `control stop`, by the banner loop
//!   when the AI goes idle (`idle_ms`), or by the human STOP.
//!
//! The banner task is spawned once via [`ensure_banner`]; later `pulse()`
//! calls only refresh the idle clock, never stack another banner.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Default idle window after which an unattended indicator fades out.
pub const DEFAULT_IDLE_MS: u64 = 8000;

/// AI-control state: kill switch + active-flag + idle clock + banner task.
pub struct ControlState {
    /// Kill switch - engaged by the human STOP button.
    stopped: AtomicBool,
    /// AI control active (the indicator should be visible).
    active: AtomicBool,
    /// `true` -> the banner swallows pointer input across the whole output
    /// (freeze mode: neither human nor AI pointer reaches the apps).
    grab: AtomicBool,
    /// Monotonic clock of the last `pulse()` (input action / control start).
    last_pulse: Mutex<Instant>,
    /// Idle window in ms before an unattended banner exits.
    idle_ms: AtomicU64,
    /// The running STOP-banner task, so pulses never double-spawn.
    banner: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl ControlState {
    /// Fresh state with the given idle window.
    pub fn new(idle_ms: u64) -> Self {
        Self {
            stopped: AtomicBool::new(false),
            active: AtomicBool::new(false),
            grab: AtomicBool::new(false),
            last_pulse: Mutex::new(Instant::now()),
            idle_ms: AtomicU64::new(idle_ms),
            banner: Mutex::new(None),
        }
    }

    /// The AI is acting: (re)start the idle clock and mark control active.
    pub fn pulse(&self) {
        *self
            .last_pulse
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Instant::now();
        self.active.store(true, Ordering::SeqCst);
    }

    /// End the control session (AI-driven, or the banner's idle timeout).
    pub fn deactivate(&self) {
        self.active.store(false, Ordering::SeqCst);
    }

    /// Engage the kill switch (the human STOP button on the banner).
    pub fn engage_stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
    }

    /// Clear the kill switch and resume control.
    pub fn resume(&self) {
        self.stopped.store(false, Ordering::SeqCst);
        self.pulse();
    }

    /// Set freeze mode (`control start {grab: true}`) - the banner swallows
    /// pointer input across the whole output.
    pub fn set_grab(&self, grab: bool) {
        self.grab.store(grab, Ordering::SeqCst);
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }

    pub fn is_grab(&self) -> bool {
        self.grab.load(Ordering::SeqCst)
    }

    pub fn idle_ms(&self) -> u64 {
        self.idle_ms.load(Ordering::SeqCst)
    }

    /// Replace the idle window (`control start {idle_ms}`).
    pub fn set_idle_ms(&self, ms: u64) {
        self.idle_ms.store(ms, Ordering::SeqCst);
    }

    pub fn idle_elapsed(&self) -> Duration {
        self.last_pulse
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .elapsed()
    }

    /// The idle window elapsed while control is active (banner fade-out).
    pub fn idle_expired(&self) -> bool {
        self.is_active() && self.idle_elapsed() >= Duration::from_millis(self.idle_ms())
    }

    /// Slot holding the running banner task (guarded, so a pulse does not
    /// spawn a second one).
    pub fn banner_slot(&self) -> &Mutex<Option<tokio::task::JoinHandle<()>>> {
        &self.banner
    }
}

/// Spawn the interactive STOP banner once; later calls are no-ops while a
/// banner task is still alive. Called on `control start` and from the
/// input-injection gate.
pub fn ensure_banner(ctl: &Arc<ControlState>, overlay: Arc<dyn crate::traits::OverlayProvider>) {
    let mut slot = ctl
        .banner_slot()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let need_new = match slot.as_ref() {
        Some(handle) => handle.is_finished(),
        None => true,
    };
    if need_new {
        let ctl = Arc::clone(ctl);
        *slot = Some(tokio::spawn(async move {
            let _ = overlay.stop_banner(ctl).await;
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kill_switch_roundtrip() {
        let ctl = ControlState::new(DEFAULT_IDLE_MS);
        assert!(!ctl.is_stopped());
        ctl.engage_stop();
        assert!(ctl.is_stopped());
        ctl.resume();
        assert!(!ctl.is_stopped());
        assert!(ctl.is_active()); // resume pulses
    }

    #[test]
    fn pulse_activates_and_idle_times_out() {
        let ctl = ControlState::new(0); // 0 ms idle window - always expired
        assert!(!ctl.is_active());
        ctl.pulse();
        assert!(ctl.is_active());
        // A zero idle window is expired immediately (Duration >= 0 always).
        assert!(ctl.idle_expired());
        ctl.deactivate();
        assert!(!ctl.is_active());
        assert!(!ctl.idle_expired());
    }

    #[test]
    fn grab_flag_roundtrip() {
        let ctl = ControlState::new(DEFAULT_IDLE_MS);
        assert!(!ctl.is_grab());
        ctl.set_grab(true);
        assert!(ctl.is_grab());
        ctl.set_grab(false);
        assert!(!ctl.is_grab());
    }

    #[test]
    fn idle_ms_setter_takes_effect() {
        let ctl = ControlState::new(DEFAULT_IDLE_MS);
        assert_eq!(ctl.idle_ms(), DEFAULT_IDLE_MS);
        ctl.set_idle_ms(1234);
        assert_eq!(ctl.idle_ms(), 1234);
    }
}
