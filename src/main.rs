//! ultranix-mcp entrypoint - transport selection, provider bootstrap,
//! stderr tracing (stdout is reserved for MCP JSON-RPC).

use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::prelude::*;

use ultranix_mcp::backend::detect::{SessionInfo, detect_providers};
use ultranix_mcp::providers::Providers;
use ultranix_mcp::security::SecurityContext;
use ultranix_mcp::security::audit::HMAC_SECRET_ENV;
use ultranix_mcp::server::UltraNixServer;
use ultranix_mcp::state::StateDir;

#[derive(Debug, Clone, ValueEnum)]
enum Transport {
    Stdio,
    Http,
}

#[derive(Debug, Parser)]
#[command(
    name = "ultranix-mcp",
    version,
    about = "Linux desktop automation MCP server"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,

    /// Transport to serve.
    #[arg(long, value_enum, default_value_t = Transport::Stdio)]
    transport: Transport,

    /// Alias for `--transport stdio`.
    #[arg(long, conflicts_with = "transport")]
    stdio: bool,

    /// Restrict the advertised tool surface to these categories
    /// (comma-separated: mouse,keyboard,vision,automation,admin,clipboard).
    #[arg(long, value_delimiter = ',')]
    category: Vec<String>,

    /// HTTP bind address (only with --transport http).
    #[arg(long, env = "ULTRANIX_MCP_BIND", default_value = "127.0.0.1:3010")]
    bind: String,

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

    /// Path to a TOML policy file defining named roles and per-key
    /// mappings (`~/.config/ultranix-mcp/policy.toml` is the default
    /// when this flag is omitted and the file exists). An explicitly
    /// named file that is missing or malformed aborts startup -
    /// fail-closed.
    #[arg(long)]
    policy: Option<PathBuf>,

    /// Force mock providers regardless of detected backends (testing).
    #[arg(long)]
    mock: bool,
}

#[derive(Debug, Subcommand)]
enum Cmd {
    /// Print a fresh `uxcp_*` API key (store it via
    /// ULTRANIX_MCP_API_KEY or a file under ~/.ultranix-mcp/api-keys/).
    Keygen,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();

    if let Some(Cmd::Keygen) = cli.command {
        println!("{}", ultranix_mcp::security::auth::keygen());
        return Ok(());
    }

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
    let keys_configured = !policy.keys.is_empty();
    if keys_configured {
        let default = &policy.default_role;
        if !default.readonly && default.allow_tools.is_none() && default.deny_tools.is_empty() {
            tracing::warn!(
                "policy keys map is configured but default_role is unrestricted - unmapped keys get the full tool surface"
            );
        }
    }
    security.set_policy(policy);
    let session_id = ultranix_mcp::security::consent::new_session_id();

    let server = UltraNixServer::new(providers, cli.category).with_security(security, session_id);

    let use_stdio = cli.stdio || matches!(cli.transport, Transport::Stdio);
    let auth_disabled = std::env::var_os(ultranix_mcp::security::auth::ENV_DISABLE_AUTH)
        .map(|v| ultranix_mcp::security::auth::is_truthy(&v))
        .unwrap_or(false);
    if keys_configured && (use_stdio || auth_disabled) {
        tracing::warn!(
            "policy keys map is configured but per-key scoping will never resolve - caller identity is absent on stdio and when auth is disabled"
        );
    }
    if use_stdio {
        server.serve_stdio().await
    } else {
        server.serve_http(&cli.bind).await
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_defaults_to_stdio() {
        let cli = Cli::try_parse_from(["ultranix-mcp"]).unwrap();
        assert!(cli.command.is_none());
        assert!(matches!(cli.transport, Transport::Stdio));
        assert!(!cli.stdio);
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
    fn cli_parses_transport_and_categories() {
        let cli = Cli::try_parse_from([
            "ultranix-mcp",
            "--transport",
            "http",
            "--bind",
            "0.0.0.0:9999",
            "--category",
            "mouse,keyboard",
            "--allow-destructive",
        ])
        .unwrap();
        assert!(matches!(cli.transport, Transport::Http));
        assert_eq!(cli.bind, "0.0.0.0:9999");
        assert_eq!(cli.category, vec!["mouse", "keyboard"]);
        assert!(cli.allow_destructive);
    }

    #[test]
    fn cli_stdio_flag_conflicts_with_transport() {
        // `--stdio --transport http` is contradictory -> clap error.
        assert!(Cli::try_parse_from(["ultranix-mcp", "--stdio", "--transport", "http"]).is_err());
        // `--stdio --transport stdio` is also a conflict (explicit
        // `--transport` collides with the alias flag regardless of value).
        assert!(Cli::try_parse_from(["ultranix-mcp", "--stdio", "--transport", "stdio"]).is_err());
        assert!(Cli::try_parse_from(["ultranix-mcp", "--stdio"]).is_ok());
    }

    #[test]
    fn cli_keygen_subcommand() {
        let cli = Cli::try_parse_from(["ultranix-mcp", "keygen"]).unwrap();
        assert!(matches!(cli.command, Some(Cmd::Keygen)));
        assert!(Cli::try_parse_from(["ultranix-mcp", "bogus"]).is_err());
    }

}
