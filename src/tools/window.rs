//! Admin tools (3) - `WindowProvider` for windowing.

use rmcp::model::{CallToolResult, ErrorData, Tool};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{
    backend, backend_error, invalid_params, json_result, parse_args, text_result, tool, tool_error,
    window_json, window_provider, workspace_provider,
};
use crate::providers::Providers;
use crate::traits::{Rect, WindowInfo, WindowProvider, WorkspaceProvider};

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum WindowAction {
    Focus,
    Move,
    Resize,
    Minimize,
    Close,
    /// Move the window onto another workspace (compositor workspace IPC).
    MoveToWorkspace,
}

impl WindowAction {
    fn as_str(self) -> &'static str {
        match self {
            Self::Focus => "focus",
            Self::Move => "move",
            Self::Resize => "resize",
            Self::Minimize => "minimize",
            Self::Close => "close",
            Self::MoveToWorkspace => "move_to_workspace",
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct WindowControlParams {
    /// Window operation to apply
    action: WindowAction,
    /// Hyprland address ("0x...") or unique title/class substring;
    /// omit for the active window. On focused-view-only backends (river)
    /// `"focused"` - or omitting the selector - addresses the focused
    /// view directly.
    window: Option<String>,
    /// Target x (move only)
    x: Option<i32>,
    /// Target y (move only)
    y: Option<i32>,
    /// Target width (resize only)
    w: Option<i32>,
    /// Target height (resize only)
    h: Option<i32>,
    /// Relative x delta (move only; focused-view backends such as river)
    dx: Option<i32>,
    /// Relative y delta (move only; focused-view backends such as river)
    dy: Option<i32>,
    /// Relative width delta (resize only; focused-view backends such as river)
    dw: Option<i32>,
    /// Relative height delta (resize only; focused-view backends such as river)
    dh: Option<i32>,
    /// Target workspace (move_to_workspace only) - a workspace `id` or
    /// name from `get_workspaces`.
    workspace: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct NoParams {}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct FocusWindowParams {
    /// Window title, app id / class, or a unique part of either
    /// (exact > prefix > substring; ambiguous queries are rejected with
    /// the candidate list)
    query: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SwitchWorkspaceParams {
    /// Workspace `id` or name, from `get_workspaces`.
    workspace: String,
}

pub(super) fn tools() -> Vec<Tool> {
    vec![
        tool::<WindowControlParams>(
            "window_control",
            "Focus, move, resize, minimise, close, or move-to-workspace a window via compositor dispatchers.",
        ),
        tool::<FocusWindowParams>(
            "focus_window",
            "Focus the window matching a title or app-id query (exact > prefix > substring; ambiguous queries list the candidates).",
        ),
        tool::<NoParams>("get_windows", "List all managed windows."),
        tool::<NoParams>(
            "get_active_window",
            "Return the focused window, or {\"focused\": null} when nothing is focused.",
        ),
        tool::<NoParams>("get_workspaces", "List all workspaces the compositor knows."),
        tool::<SwitchWorkspaceParams>(
            "switch_workspace",
            "Switch the active/visible workspace to the given id or name.",
        ),
    ]
}

pub(super) async fn dispatch(
    name: &str,
    args: &Map<String, Value>,
    providers: &Providers,
) -> Option<Result<CallToolResult, ErrorData>> {
    Some(match name {
        "window_control" => window_control(args, providers).await,
        "focus_window" => focus_window(args, providers).await,
        "get_windows" => get_windows(args, providers).await,
        "get_active_window" => get_active_window(args, providers).await,
        "get_workspaces" => get_workspaces(args, providers).await,
        "switch_workspace" => switch_workspace(args, providers).await,
        _ => return None,
    })
}

/// Resolve the `window` selector: `None` -> active window; `Some(s)` -> exact
/// address match, else unique case-insensitive title/class substring.
/// Backend faults surface as `isError` results; bad selectors as
/// `InvalidParams`.
async fn resolve_window(
    window: &dyn WindowProvider,
    selector: Option<&str>,
) -> Result<WindowInfo, ResolveWindowError> {
    let Some(selector) = selector else {
        return window
            .active_window()
            .await
            .map_err(ResolveWindowError::Backend)?
            .ok_or(ResolveWindowError::NoActive);
    };
    let windows = window
        .list_windows()
        .await
        .map_err(ResolveWindowError::Backend)?;
    if let Some(w) = windows.iter().find(|w| w.id == selector) {
        return Ok(w.clone());
    }
    let needle = selector.to_lowercase();
    let matches: Vec<WindowInfo> = windows
        .into_iter()
        .filter(|w| {
            w.title.to_lowercase().contains(&needle) || w.class.to_lowercase().contains(&needle)
        })
        .collect();
    match matches.len() {
        0 => Err(ResolveWindowError::NoMatch(selector.to_string())),
        1 => Ok(matches.into_iter().next().expect("len checked")),
        n => Err(ResolveWindowError::Ambiguous {
            selector: selector.to_string(),
            candidates: matches.iter().map(|w| w.id.clone()).collect(),
            count: n,
        }),
    }
}

enum ResolveWindowError {
    Backend(anyhow::Error),
    NoActive,
    NoMatch(String),
    Ambiguous {
        selector: String,
        candidates: Vec<String>,
        count: usize,
    },
}

/// Synthetic `WindowInfo` for focused-view-only backends (river): the
/// compositor can act on the focused view but cannot report its
/// title/class/geometry - the fields are deliberately marked rather
/// than fabricated.
fn focused_view_info() -> WindowInfo {
    WindowInfo {
        id: "focused".into(),
        title: "(focused view)".into(),
        class: String::new(),
        workspace: -1,
        rect: Rect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        },
        focused: true,
        floating: None,
        fullscreen: None,
        pid: None,
        monitor: None,
    }
}

async fn window_control(
    args: &Map<String, Value>,
    providers: &Providers,
) -> Result<CallToolResult, ErrorData> {
    let p: WindowControlParams = parse_args("window_control", args)?;
    let deltas = [p.dx, p.dy, p.dw, p.dh].into_iter().flatten().count();
    // Per-action parameter rules (docs/TOOLS.md): move needs x,y or
    // dx,dy (relative deltas, focused-view backends); resize needs w,h
    // or dw,dh; the other actions take no geometry at all.
    match p.action {
        WindowAction::Move => match (p.x, p.y, p.dx, p.dy) {
            (Some(_), Some(_), None, None) | (None, None, Some(_), Some(_)) => {}
            _ => {
                return Err(invalid_params(
                    "window_control: move requires x and y, or dx and dy",
                ));
            }
        },
        WindowAction::Resize => match (p.w, p.h, p.dw, p.dh) {
            (Some(w), Some(h), None, None) if w >= 1 && h >= 1 => {}
            (None, None, Some(_), Some(_)) => {}
            _ => {
                return Err(invalid_params(
                    "window_control: resize requires w and h (both >= 1), or dw and dh",
                ));
            }
        },
        WindowAction::MoveToWorkspace => {
            if p.workspace.as_deref().is_none_or(str::is_empty) {
                return Err(invalid_params(
                    "window_control: move_to_workspace requires workspace",
                ));
            }
            if deltas > 0 {
                return Err(invalid_params(
                    "window_control: dx/dy/dw/dh apply only to move/resize",
                ));
            }
        }
        _ => {
            if deltas > 0 {
                return Err(invalid_params(
                    "window_control: dx/dy/dw/dh apply only to move/resize",
                ));
            }
        }
    }
    let window = window_provider(providers)?;
    if deltas > 0 && window.focused_view_selector().is_none() {
        return Err(invalid_params(
            "window_control: dx/dy/dw/dh relative deltas are only valid on focused-view backends (river)",
        ));
    }
    // Focused-view-only backends (river) cannot enumerate or identify
    // windows, so the literal `"focused"` selector - and, on such a
    // backend, an omitted selector - address the focused view directly.
    let target = match (window.focused_view_selector(), p.window.as_deref()) {
        (Some(_), None) => focused_view_info(),
        (Some(fid), Some(sel)) if sel == fid => focused_view_info(),
        _ => match resolve_window(window, p.window.as_deref()).await {
            Ok(w) => w,
            Err(ResolveWindowError::Backend(e)) => return Ok(backend_error(e)),
            Err(ResolveWindowError::NoActive) => {
                return Ok(tool_error("window_control: no active window"));
            }
            Err(ResolveWindowError::NoMatch(sel)) => {
                return Err(invalid_params(format!(
                    "window_control: no window matches '{sel}'"
                )));
            }
            Err(ResolveWindowError::Ambiguous {
                selector,
                candidates,
                count,
            }) => {
                return Err(invalid_params(format!(
                    "window_control: ambiguous window '{selector}' - {count} candidates: {}",
                    candidates.join(", ")
                )));
            }
        },
    };
    // `move_to_workspace` routes through the workspace IPC slot, not the
    // window dispatcher - the window is resolved first so the selector
    // is a live id, then handed to the workspace backend.
    if p.action == WindowAction::MoveToWorkspace {
        let workspace = workspace_provider(providers)?;
        let selector = p.workspace.as_deref().expect("validated above");
        backend!(
            workspace
                .move_window_to_workspace(&target.id, selector)
                .await
        );
        return Ok(text_result(format!(
            "move_to_workspace: {} moved to workspace \"{}\"",
            target.id, selector
        )));
    }
    let mut dispatch_args = match p.action {
        WindowAction::Move if p.dx.is_some() => json!({"dx": p.dx, "dy": p.dy}),
        WindowAction::Move => json!({"x": p.x, "y": p.y}),
        WindowAction::Resize if p.dw.is_some() => json!({"dw": p.dw, "dh": p.dh}),
        WindowAction::Resize => json!({"w": p.w, "h": p.h}),
        _ => json!({}),
    };
    // Snapshot-id guards: providers whose ids come from a fresh
    // enumeration (`wlr-toplevel-N`) verify these against the new
    // snapshot before acting - a reordered list can never retarget the
    // op onto a different window. Other backends ignore unknown keys.
    if target.id.starts_with("wlr-toplevel-") {
        dispatch_args["expect_title"] = json!(target.title);
        dispatch_args["expect_class"] = json!(target.class);
    }
    backend!(
        window
            .dispatch(p.action.as_str(), &target.id, &dispatch_args)
            .await
    );
    Ok(text_result(format!(
        "{} applied to {} (\"{}\")",
        p.action.as_str(),
        target.id,
        target.title
    )))
}

/// Resolve a `focus_window` query through steel-hand's tiers: exact id,
/// then exact title/class (case-insensitive), then prefix, then unique
/// substring. Ambiguity at any tier rejects with the candidates.
async fn resolve_focus_query(
    window: &dyn WindowProvider,
    query: &str,
) -> Result<WindowInfo, ResolveWindowError> {
    let windows = window
        .list_windows()
        .await
        .map_err(ResolveWindowError::Backend)?;
    if let Some(w) = windows.iter().find(|w| w.id == query) {
        return Ok(w.clone());
    }
    let q = query.to_lowercase();
    let matches = |pred: fn(&WindowInfo, &str) -> bool| -> Vec<WindowInfo> {
        windows
            .iter()
            .filter(|w| pred(w, &q))
            .cloned()
            .collect()
    };
    let exact = matches(|w, q| w.title.to_lowercase() == *q || w.class.to_lowercase() == *q);
    if !exact.is_empty() {
        return finish_tier(query, exact);
    }
    let prefix = matches(|w, q| {
        w.title.to_lowercase().starts_with(q) || w.class.to_lowercase().starts_with(q)
    });
    if !prefix.is_empty() {
        return finish_tier(query, prefix);
    }
    let substring = matches(|w, q| {
        w.title.to_lowercase().contains(q) || w.class.to_lowercase().contains(q)
    });
    finish_tier(query, substring)
}

fn finish_tier(
    query: &str,
    mut matches: Vec<WindowInfo>,
) -> Result<WindowInfo, ResolveWindowError> {
    match matches.len() {
        0 => Err(ResolveWindowError::NoMatch(query.to_string())),
        1 => Ok(matches.pop().expect("len checked")),
        n => Err(ResolveWindowError::Ambiguous {
            selector: query.to_string(),
            candidates: matches.iter().map(|w| w.id.clone()).collect(),
            count: n,
        }),
    }
}

async fn focus_window(
    args: &Map<String, Value>,
    providers: &Providers,
) -> Result<CallToolResult, ErrorData> {
    let p: FocusWindowParams = parse_args("focus_window", args)?;
    let window = window_provider(providers)?;
    let target = match resolve_focus_query(window, &p.query).await {
        Ok(w) => w,
        Err(ResolveWindowError::Backend(e)) => return Ok(backend_error(e)),
        Err(ResolveWindowError::NoActive) => {
            return Ok(tool_error("focus_window: no active window"));
        }
        Err(ResolveWindowError::NoMatch(sel)) => {
            return Err(invalid_params(format!(
                "focus_window: no window matches '{sel}'"
            )));
        }
        Err(ResolveWindowError::Ambiguous {
            selector,
            candidates,
            count,
        }) => {
            return Err(invalid_params(format!(
                "focus_window: ambiguous query '{selector}' - {count} candidates: {}",
                candidates.join(", ")
            )));
        }
    };
    let mut dispatch_args = json!({});
    if target.id.starts_with("wlr-toplevel-") {
        dispatch_args["expect_title"] = json!(target.title);
        dispatch_args["expect_class"] = json!(target.class);
    }
    backend!(
        window
            .dispatch("focus", &target.id, &dispatch_args)
            .await
    );
    Ok(text_result(format!(
        "Focused {} (\"{}\")",
        target.id, target.title
    )))
}

/// `get_windows` wire shape: `window_json` plus `floating`,
/// `fullscreen`, `pid`, `monitor` (docs/TOOLS.md `get_windows`).
/// `null` when the backend can't report the field.
fn window_json_full(w: &WindowInfo) -> Value {
    let mut v = window_json(w);
    if let Some(o) = v.as_object_mut() {
        o.insert(
            "floating".into(),
            w.floating.map(Value::from).unwrap_or(Value::Null),
        );
        o.insert(
            "fullscreen".into(),
            w.fullscreen.map(Value::from).unwrap_or(Value::Null),
        );
        o.insert("pid".into(), w.pid.map(Value::from).unwrap_or(Value::Null));
        o.insert(
            "monitor".into(),
            w.monitor.map(Value::from).unwrap_or(Value::Null),
        );
    }
    v
}

async fn get_windows(
    args: &Map<String, Value>,
    providers: &Providers,
) -> Result<CallToolResult, ErrorData> {
    let _p: NoParams = parse_args("get_windows", args)?;
    let window = window_provider(providers)?;
    let windows = backend!(window.list_windows().await);
    Ok(json_result(&Value::Array(
        windows.iter().map(window_json_full).collect(),
    )))
}

async fn get_active_window(
    args: &Map<String, Value>,
    providers: &Providers,
) -> Result<CallToolResult, ErrorData> {
    let _p: NoParams = parse_args("get_active_window", args)?;
    let window = window_provider(providers)?;
    let active = backend!(window.active_window().await);
    let out = match active {
        Some(w) => window_json_full(&w),
        None => json!({"focused": null}),
    };
    Ok(json_result(&out))
}

/// `get_workspaces` wire shape for a [`WorkspaceInfo`].
fn workspace_json(w: &crate::traits::WorkspaceInfo) -> Value {
    json!({
        "id": w.id,
        "name": w.name,
        "index": w.index,
        "active": w.active,
        "monitor": w.monitor,
        "windows": w.window_count,
    })
}

async fn get_workspaces(
    args: &Map<String, Value>,
    providers: &Providers,
) -> Result<CallToolResult, ErrorData> {
    let _p: NoParams = parse_args("get_workspaces", args)?;
    let workspace = workspace_provider(providers)?;
    let workspaces = backend!(workspace.list_workspaces().await);
    Ok(json_result(&Value::Array(
        workspaces.iter().map(workspace_json).collect(),
    )))
}

async fn switch_workspace(
    args: &Map<String, Value>,
    providers: &Providers,
) -> Result<CallToolResult, ErrorData> {
    let p: SwitchWorkspaceParams = parse_args("switch_workspace", args)?;
    let workspace = workspace_provider(providers)?;
    backend!(workspace.switch_workspace(&p.workspace).await);
    Ok(text_result(format!(
        "Switched to workspace \"{}\"",
        p.workspace
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::Providers;
    use rmcp::model::ContentBlock;
    use serde_json::json;

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().expect("test args must be an object").clone()
    }

    fn text_of(result: &CallToolResult) -> String {
        result
            .content
            .first()
            .and_then(ContentBlock::as_text)
            .map(|t| t.text.clone())
            .unwrap_or_default()
    }

    #[tokio::test]
    async fn get_workspaces_with_mocks_lists_one() {
        let r = get_workspaces(&Map::new(), &Providers::all_mocks())
            .await
            .unwrap();
        let v: Value = serde_json::from_str(&text_of(&r)).unwrap();
        let arr = v.as_array().unwrap();
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["id"], "1");
        assert_eq!(arr[0]["active"], true);
        assert_eq!(arr[0]["windows"], 1);
    }

    #[tokio::test]
    async fn switch_workspace_with_mocks_succeeds() {
        let r = switch_workspace(&args(json!({"workspace": "1"})), &Providers::all_mocks())
            .await
            .unwrap();
        assert_eq!(text_of(&r), "Switched to workspace \"1\"");
    }

    #[tokio::test]
    async fn switch_workspace_unknown_is_backend_error() {
        let r = switch_workspace(&args(json!({"workspace": "9"})), &Providers::all_mocks())
            .await
            .unwrap();
        assert_eq!(r.is_error, Some(true));
        assert!(text_of(&r).contains("no such workspace"));
    }

    #[tokio::test]
    async fn switch_workspace_without_provider_is_unavailable() {
        let err = switch_workspace(&args(json!({"workspace": "1"})), &Providers::empty())
            .await
            .unwrap_err();
        assert_eq!(err.code.0, -32010);
        assert_eq!(err.data.unwrap()["provider"], "WorkspaceProvider");
    }

    #[tokio::test]
    async fn window_control_move_to_workspace_with_mocks() {
        let r = window_control(
            &args(json!({"action": "move_to_workspace", "window": "0x0", "workspace": "1"})),
            &Providers::all_mocks(),
        )
        .await
        .unwrap();
        assert_eq!(text_of(&r), "move_to_workspace: 0x0 moved to workspace \"1\"");
    }

    #[tokio::test]
    async fn window_control_move_to_workspace_requires_workspace() {
        let err = window_control(
            &args(json!({"action": "move_to_workspace", "window": "0x0"})),
            &Providers::all_mocks(),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code.0, -32602);
    }
}
