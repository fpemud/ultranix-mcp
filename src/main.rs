//! ultranix-mcp entrypoint - stdio transport, provider bootstrap,
//! stderr tracing (stdout is reserved for MCP JSON-RPC).

use std::path::PathBuf;

use clap::Parser;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::prelude::*;

use ultranix_mcp::backend::detect::{SessionInfo, detect_providers};
use ultranix_mcp::providers::Providers;
use ultranix_mcp::security::SecurityContext;
use ultranix_mcp::security::audit::HMAC_SECRET_ENV;
use ultranix_mcp::server::UltraNixServer;
use ultranix_mcp::state::StateDir;

#[derive(Debug, Parser)]
#[command(
    name = "ultranix-mcp",
    version,
    about = "Linux desktop automation MCP server"
)]
struct Cli {
    /// Restrict the advertised tool surface to these categories
    /// (comma-separated: mouse,keyboard,vision,automation,admin,clipboard).
    #[arg(long, value_delimiter = ',')]
    category: Vec<String>,

    /// Bypass the destructive-tool consent gate (operator opt-out;
    /// every gated call is still audited, stamped "consent: bypassed").
    #[arg(long)]
    allow_destructive: bool,

    /// Read-only mode: advertise and allow only the non-mutating
    /// observation catalog (applies to the default role). Input,
    /// window-control, system command, clipboard writes, and plugin_run
    /// are denied with `denial_reason=readonly_mode`.
    #[arg(long)]
    readonly: bool,

    /// Comma-separated list of tools the default role is explicitly
    /// allowed to call. Replaces the policy file's default-role
    /// allowlist (under `--readonly` it merges into the union of the
    /// readonly preset and the file allowlist); every unlisted tool is
    /// denied. Scopes to the default role only - named roles in a
    /// policy file are unaffected.
    #[arg(long, value_delimiter = ',')]
    allow_tools: Vec<String>,

    /// Comma-separated list of tools explicitly denied to the default
    /// role even if a category or allowlist would otherwise permit them.
    /// Scopes to the default role only.
    #[arg(long, value_delimiter = ',')]
    deny_tools: Vec<String>,

    /// Path to a TOML policy file defining named roles
    /// (`~/.config/ultranix-mcp/policy.toml` is the default when this
    /// flag is omitted and the file exists). An explicitly named file
    /// that is missing or malformed aborts startup - fail-closed.
    #[arg(long)]
    policy: Option<PathBuf>,

    /// Force mock providers regardless of detected backends (testing).
    #[arg(long)]
    mock: bool,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();

    // stdout is the JSON-RPC channel on stdio - diagnostics go to stderr.
    let base = tracing_subscriber::registry()
        .with(
            EnvFilter::try_from_env("ULTRANIX_MCP_LOG_LEVEL")
                .unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with(tracing_subscriber::fmt::layer().with_writer(std::io::stderr));

    base.init();

    let state = StateDir::bootstrap()?;
    tracing::info!(data_dir = %state.root().display(), "ultranix-mcp starting");

    if cli.allow_destructive {
        tracing::warn!("--allow-destructive: consent gate bypassed (audited)");
    }

    let session = SessionInfo::detect();
    let providers = if cli.mock {
        Providers::all_mocks()
    } else {
        detect_providers(&session)
    };

    let audit_secret = std::env::var(HMAC_SECRET_ENV)
        .ok()
        .filter(|s| !s.trim().is_empty());
    let mut security = SecurityContext::new(state.root(), cli.allow_destructive)?
        .with_audit_secret(audit_secret);
    let default_policy_path = dirs::config_dir()
        .map(|p| p.join("ultranix-mcp").join("policy.toml"))
        .filter(|p| p.is_file());
    let policy = ultranix_mcp::security::policy::Policy::from_file_and_cli(
        cli.policy.as_deref().or(default_policy_path.as_deref()),
        cli.readonly,
        &cli.allow_tools,
        &cli.deny_tools,
    )?;
    // Surface the silent-degradation cases the operator cannot otherwise see.
    let cli_flags_scoped =
        cli.readonly || !cli.allow_tools.is_empty() || !cli.deny_tools.is_empty();
    if cli_flags_scoped && !policy.roles.is_empty() {
        tracing::warn!(
            "CLI policy flags scope to default_role only; named roles in the policy file are unaffected"
        );
    }
    if !policy.keys.is_empty() {
        tracing::warn!(
            "policy keys map is configured but per-key scoping is unavailable on stdio - every caller uses default_role"
        );
    }
    security.set_policy(policy);
    let session_id = ultranix_mcp::security::consent::new_session_id();

    let server = UltraNixServer::new(providers, cli.category).with_security(security, session_id);
    server.serve_stdio().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_defaults_to_stdio() {
        let cli = Cli::try_parse_from(["ultranix-mcp"]).unwrap();
        assert!(cli.category.is_empty());
        assert!(!cli.allow_destructive);
        assert!(!cli.mock);
        assert!(!cli.readonly);
        assert!(cli.allow_tools.is_empty());
        assert!(cli.deny_tools.is_empty());
        assert!(cli.policy.is_none());
    }

    #[test]
    fn cli_parses_policy_flags() {
        let cli = Cli::try_parse_from([
            "ultranix-mcp",
            "--readonly",
            "--allow-tools",
            "screenshot,get_windows",
            "--deny-tools",
            "plugin_run",
            "--policy",
            "/tmp/policy.toml",
        ])
        .unwrap();
        assert!(cli.readonly);
        assert_eq!(cli.allow_tools, vec!["screenshot", "get_windows"]);
        assert_eq!(cli.deny_tools, vec!["plugin_run"]);
        assert_eq!(
            cli.policy.as_deref(),
            Some(std::path::Path::new("/tmp/policy.toml"))
        );
    }

    #[test]
    fn cli_parses_categories() {
        let cli = Cli::try_parse_from([
            "ultranix-mcp",
            "--category",
            "mouse,keyboard",
            "--allow-destructive",
        ])
        .unwrap();
        assert_eq!(cli.category, vec!["mouse", "keyboard"]);
        assert!(cli.allow_destructive);
    }

    #[test]
    fn cli_rejects_http_flags() {
        for args in [
            vec!["--transport", "http"],
            vec!["--transport", "stdio"],
            vec!["--stdio"],
            vec!["--bind", "127.0.0.1:3010"],
            vec!["keygen"],
        ] {
            assert!(
                Cli::try_parse_from(std::iter::once("ultranix-mcp").chain(args)).is_err(),
                "removed HTTP flag accepted: {args:?}"
            );
        }
    }
}
