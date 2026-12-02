//! App tools (2) - `AppProvider` for launching and listing applications.

use rmcp::model::{CallToolResult, ErrorData, Tool};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{app_provider, backend_error, invalid_params, parse_args, text_result, tool, tool_error};
use crate::providers::Providers;
use crate::traits::LaunchError;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct LaunchParams {
    /// Application id (`org.kde.kate.desktop`), exact name, or a unique
    /// part of either. Ambiguous queries are rejected with the candidates.
    query: String,
}

pub(super) fn tools() -> Vec<Tool> {
    vec![
        tool::<NoParams>(
            "app_list",
            "List visible desktop applications (id, name, exec, icon, comment, keywords).",
        ),
        tool::<LaunchParams>(
            "app_launch",
            "Launch an application by id, exact name, or a unique part of a name \
             (no shell - the .desktop Exec line is parsed per the freedesktop spec).",
        ),
    ]
}

pub(super) async fn dispatch(
    name: &str,
    args: &Map<String, Value>,
    providers: &Providers,
) -> Option<Result<CallToolResult, ErrorData>> {
    Some(match name {
        "app_list" => app_list(args, providers).await,
        "app_launch" => app_launch(args, providers).await,
        _ => return None,
    })
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct NoParams {}

async fn app_list(
    args: &Map<String, Value>,
    providers: &Providers,
) -> Result<CallToolResult, ErrorData> {
    let _p: NoParams = parse_args("app_list", args)?;
    let apps = app_provider(providers)?;
    let list = match apps.list_apps().await {
        Ok(list) => list,
        Err(e) => return Ok(backend_error(e)),
    };
    let list = list
        .into_iter()
        .map(|a| {
            json!({
                "id": a.id,
                "name": a.name,
                "exec": a.exec,
                "icon": a.icon,
                "comment": a.comment,
                "generic_name": a.generic_name,
                "keywords": a.keywords,
                "terminal": a.terminal,
                "dbus_activatable": a.dbus_activatable,
            })
        })
        .collect::<Vec<Value>>();
    Ok(super::json_result(&Value::Array(list)))
}

async fn app_launch(
    args: &Map<String, Value>,
    providers: &Providers,
) -> Result<CallToolResult, ErrorData> {
    let p: LaunchParams = parse_args("app_launch", args)?;
    let apps = app_provider(providers)?;
    match apps.launch(&p.query).await {
        Ok(o) => {
            let pid = o.pid.map(|p| p.to_string()).unwrap_or_else(|| "n/a".into());
            Ok(text_result(format!(
                "Launched {} ({}) - pid {pid}",
                o.name, o.id
            )))
        }
        Err(LaunchError::Resolve(msg)) => Err(invalid_params(msg)),
        Err(LaunchError::Launch(msg)) => Ok(tool_error(msg)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::Providers;

    #[tokio::test]
    async fn app_launch_succeeds_with_apps_provider() {
        let providers = Providers::all_mocks();
        let r = app_launch(json!({"query": "mock"}).as_object().unwrap(), &providers).await;
        let r = r.expect("no ErrorData");
        assert_eq!(r.content[0].as_text().unwrap().text, "Launched Mock App (mock-app.desktop) - pid n/a");
    }

    #[tokio::test]
    async fn app_list_returns_json() {
        let providers = Providers::all_mocks();
        let r = app_list(json!({}).as_object().unwrap(), &providers).await;
        let r = r.expect("no ErrorData");
        let text = r.content[0].as_text().unwrap().text.clone();
        assert!(text.contains("mock-app.desktop"));
        assert!(text.contains("Mock App"));
    }
}
