//! rmcp server wiring: `tools/list` + `tools/call`, category filtering,
//! stdio transport.

use std::sync::Arc;

use rmcp::handler::server::ServerHandler;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, ErrorData, Implementation, ListToolsResult,
    PaginatedRequestParams, ServerCapabilities, ServerInfo, Tool,
};
use rmcp::service::RequestContext;
use rmcp::{RoleServer, serve_server};

use crate::providers::Providers;
use crate::tools;

/// Shared server state: provider registry + enabled tool categories.
#[derive(Clone)]
pub struct UltraNixServer {
    providers: Arc<Providers>,
    /// Enabled categories (`None` = all).
    categories: Option<Arc<Vec<String>>>,
    /// Security pipeline (runtime access-control policy + category gate).
    /// `None` = unsecured mode (tests).
    security: Option<Arc<crate::security::SecurityContext>>,
}

impl UltraNixServer {
    pub fn new(providers: Providers, categories: Vec<String>) -> Self {
        Self {
            providers: Arc::new(providers),
            categories: if categories.is_empty() {
                None
            } else {
                Some(Arc::new(categories))
            },
            security: None,
        }
    }

    /// `tools/list` assembly: the static catalog (category + policy
    /// filtered).
    fn advertised_tools(&self, policy: Option<&crate::security::policy::Policy>) -> Vec<Tool> {
        let cats = self.categories.as_deref().map(|v| v.as_slice());
        tools::list_tools_for(cats, policy)
    }

    /// Attach the security context. The configured category set is
    /// mirrored onto the context so the dispatch path enforces the same
    /// filter `tools/list` advertises.
    pub fn with_security(mut self, mut security: crate::security::SecurityContext) -> Self {
        security.categories = self.categories.as_deref().map(|v| v.to_vec());
        self.security = Some(Arc::new(security));
        self
    }

    /// Serve MCP over stdio (JSON-RPC on stdout, logs on stderr).
    pub async fn serve_stdio(self) -> anyhow::Result<()> {
        let service = serve_server(self, rmcp::transport::stdio()).await?;
        service.waiting().await?;
        Ok(())
    }
}

impl ServerHandler for UltraNixServer {
    fn get_info(&self) -> ServerInfo {
        // `capabilities.ultranix` extension block - API_VERSIONING.md.
        let categories = self.categories.as_deref().map(|v| v.as_slice());
        let cats: Vec<serde_json::Value> = tools::categories()
            .filter(|c| categories.is_none_or(|enabled| enabled.contains(&c.to_string())))
            .map(|c| serde_json::Value::String(c.into()))
            .collect();
        let ultranix = serde_json::json!({
            "toolSurfaceVersion": "2.0",
            "categories": cats,
            "providers": self.providers.backend_names,
            "features": {
                "spatialFocus": true,
                "actionHistory": false,
                "imageContent": true,
            }
        });
        let mut caps = ServerCapabilities::builder().enable_tools().build();
        caps.extensions
            .get_or_insert_with(Default::default)
            .insert("ultranix".into(), ultranix.as_object().unwrap().clone());
        ServerInfo::new(caps).with_server_info({
            let mut info = Implementation::from_build_env();
            info.name = "ultranix-mcp".into();
            info.version = env!("CARGO_PKG_VERSION").into();
            info
        })
    }

    async fn list_tools(
        &self,
        _params: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        // Stdio has no authenticated key identity - the default role
        // decides the advertised surface.
        let policy = self.security.as_ref().map(|sec| &sec.policy);
        Ok(ListToolsResult {
            tools: self.advertised_tools(policy),
            ..Default::default()
        })
    }

    async fn call_tool(
        &self,
        params: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let args = params.arguments.unwrap_or_default();
        let result = match &self.security {
            Some(sec) => {
                tools::call_tool_secured(&params.name, args, &self.providers, sec).await
            }
            // Unsecured path (tests) - no policy or category filter.
            None => tools::call_tool(&params.name, args, &self.providers).await,
        };
        // API_VERSIONING 搂Version Metadata - every tools/call result
        // carries server identity in `_meta`.
        result.map(|mut r| {
            r.meta = Some(rmcp::model::MetaObject(
                serde_json::json!({
                    "server": "ultranix-mcp",
                    "serverVersion": env!("CARGO_PKG_VERSION"),
                    "toolSurfaceVersion": "2.0",
                    "protocolVersion": context
                        .peer
                        .peer_info()
                        .map(|i| i.protocol_version.to_string()),
                })
                .as_object()
                .unwrap()
                .clone(),
            ));
            CallToolResponse::Complete(r)
        })
    }
}
