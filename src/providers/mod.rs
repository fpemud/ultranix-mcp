//! Provider registry - the `Option<Arc<dyn Trait>>` injection point.
//! Backends register themselves at startup; `None` slots make tools
//! degrade to `-32010 ProviderUnavailable` instead of failing silently.

pub mod atspi;
pub mod apps;
pub mod clipboard;
pub(crate) mod common;
pub mod font5x7;
pub mod glide;
pub mod gnome_window;
pub mod hyprctl;
pub mod kdotool_window;
pub mod mock;
pub mod onnx_vision;
pub mod overlay;
pub mod rmlvo;
pub mod sway_window;
pub mod wayfire_window;
pub mod wlr_capture;
pub mod wlr_input;
pub mod wlr_stream;
pub mod wlr_toplevel;
use std::sync::Arc;

use crate::traits::{
    AppProvider, CaptureProvider, ClipboardProvider, InputProvider, OverlayProvider,
    UIAutomationProvider, VisionProvider, WindowProvider, WorkspaceProvider,
};

/// Every injectable backend, one slot per capability.
pub struct Providers {
    pub capture: Option<Arc<dyn CaptureProvider>>,
    pub input: Option<Arc<dyn InputProvider>>,
    pub ui_automation: Option<Arc<dyn UIAutomationProvider>>,
    pub window: Option<Arc<dyn WindowProvider>>,
    /// Workspace management (`get_workspaces` / `switch_workspace`) - the
    /// compositor IPC slot for workspace enumeration and switching.
    pub workspace: Option<Arc<dyn WorkspaceProvider>>,
    pub vision: Option<Arc<dyn VisionProvider>>,
    /// Visual overlay (`screen_highlight`) - layer-shell or equivalent.
    pub overlay: Option<Arc<dyn OverlayProvider>>,
    /// Clipboard backend (`clipboard_*` tools) - `wl-clipboard-rs`.
    pub clipboard: Option<Arc<dyn ClipboardProvider>>,
    /// Application index/launcher (`app_list` / `app_launch`).
    pub apps: Option<Arc<dyn AppProvider>>,
    /// Shared AI-control / kill-switch state (`control` tool, STOP banner).
    pub control: Arc<crate::control::ControlState>,
    /// Backend names that actually initialised (e.g. `"wlr-screencopy"`,
    /// `"atspi2"`) - surfaced in `capabilities.ultranix.providers`.
    pub backend_names: Vec<&'static str>,
}

impl Default for Providers {
    fn default() -> Self {
        Self {
            capture: None,
            input: None,
            ui_automation: None,
            window: None,
            workspace: None,
            vision: None,
            overlay: None,
            clipboard: None,
            apps: None,
            control: Arc::new(crate::control::ControlState::new(
                crate::control::DEFAULT_IDLE_MS,
            )),
            backend_names: Vec::new(),
        }
    }
}

impl Providers {
    /// Registry populated entirely with mocks (Phase 0 / tests).
    pub fn all_mocks() -> Self {
        Self {
            capture: Some(Arc::new(mock::MockCapture)),
            input: Some(Arc::new(mock::MockInput)),
            ui_automation: Some(Arc::new(mock::MockUiAutomation)),
            window: Some(Arc::new(mock::MockWindow)),
            workspace: Some(Arc::new(mock::MockWorkspace)),
            vision: Some(Arc::new(mock::MockVision)),
            overlay: Some(Arc::new(mock::MockOverlay)),
            clipboard: Some(Arc::new(mock::MockClipboard)),
            apps: Some(Arc::new(mock::MockApps)),
            control: Arc::new(crate::control::ControlState::new(
                crate::control::DEFAULT_IDLE_MS,
            )),
            backend_names: vec![
                "mock-capture",
                "mock-input",
                "mock-ui-automation",
                "mock-window",
                "mock-workspace",
                "mock-vision",
                "mock-overlay",
                "mock-clipboard",
                "mock-apps",
            ],
        }
    }

    /// Empty registry - every tool reports `ProviderUnavailable`.
    pub fn empty() -> Self {
        Self::default()
    }
}
