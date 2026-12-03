//! `control` tool - AI-control / kill-switch lifecycle.
//!
//! `start` arms the on-screen STOP banner (the indicator that a human can
//! click to stop the AI), `stop` ends the control session cleanly,
//! `status` reports the shared state and `resume` clears a human STOP.
//! Input-injection tools pulse the same state automatically (see the gate
//! in [`super`]); a human STOP refuses them with `-32020 StoppedByUser`.

use rmcp::model::{CallToolResult, ErrorData, Tool};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{json_result, parse_args, text_result, tool};
use crate::providers::Providers;
use crate::traits::InputProvider;

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum ControlAction {
    /// Arm control: show the STOP banner and (re)start the idle clock.
    Start,
    /// End the control session cleanly (the banner exits, if not stopped).
    Stop,
    /// Report `{active, stopped, grab, idle_ms}`.
    Status,
    /// Clear a human STOP and resume control.
    Resume,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ControlParams {
    action: ControlAction,
    /// `start` only: freeze mode - the banner swallows pointer input across
    /// the whole output (human AND AI pointer; see docs/TOOLS.md).
    #[serde(default)]
    grab: bool,
    /// `start` only: idle window in ms before an unattended banner fades
    /// (1000-60000; default 8000).
    #[serde(default)]
    idle_ms: Option<u64>,
}

pub(super) fn tools() -> Vec<Tool> {
    vec![tool::<ControlParams>(
        "control",
        "Arm, stop, or report AI control and the human-visible STOP banner.",
    )]
}

pub(super) async fn dispatch(
    name: &str,
    args: &Map<String, Value>,
    providers: &Providers,
) -> Option<Result<CallToolResult, ErrorData>> {
    Some(match name {
        "control" => control(args, providers).await,
        _ => return None,
    })
}

async fn control(args: &Map<String, Value>, providers: &Providers) -> Result<CallToolResult, ErrorData> {
    let p: ControlParams = parse_args("control", args)?;
    let ctl = &providers.control;
    match p.action {
        ControlAction::Start => {
            if let Some(ms) = p.idle_ms {
                ctl.set_idle_ms(ms.clamp(1000, 60_000));
            }
            ctl.set_grab(p.grab);
            ctl.resume();
            if let Some(overlay) = &providers.overlay {
                crate::control::ensure_banner(&providers.control, std::sync::Arc::clone(overlay));
            }
            Ok(text_result("control started; STOP banner armed"))
        }
        ControlAction::Stop => {
            ctl.deactivate();
            // Clean end: release any key/button the AI was holding.
            if let Some(input) = providers.input.as_deref() {
                let _ = input.release_all().await;
            }
            Ok(text_result("control stopped"))
        }
        ControlAction::Status => Ok(json_result(&json!({
            "active": ctl.is_active(),
            "stopped": ctl.is_stopped(),
            "grab": ctl.is_grab(),
            "idle_ms": ctl.idle_ms(),
        }))),
        ControlAction::Resume => {
            ctl.resume();
            Ok(text_result("control resumed"))
        }
    }
}
