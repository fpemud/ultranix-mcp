//! ultranix-mcp entrypoint - stdio transport, provider bootstrap,
//! stderr tracing (stdout is reserved for MCP JSON-RPC).

use clap::Parser;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::prelude::*;

use ultranix_mcp::backend::detect::{SessionInfo, detect_providers};
use ultranix_mcp::providers::Providers;
use ultranix_mcp::security::SecurityContext;
use ultranix_mcp::security::policy::Policy;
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

    /// Read-only mode: advertise and allow only the non-mutating
    /// observation catalog (applies to the default role). Input,
    /// window-control, clipboard writes, and plugin_run are denied with
    /// `denial_reason=readonly_mode`.
    #[arg(long)]
    readonly: bool,

    /// Comma-separated list of tools the default role is explicitly
    /// allowed to call. Under `--readonly` it merges into the union of
    /// the readonly preset and the list; every unlisted tool is denied.
    #[arg(long, value_delimiter = ',')]
    allow_tools: Vec<String>,

    /// Comma-separated list of tools explicitly denied to the default
    /// role even if a category or allowlist would otherwise permit them.
    #[arg(long, value_delimiter = ',')]
    deny_tools: Vec<String>,

    /// Force mock providers regardless of detected backends (testing).
    #[arg(long)]
    mock: bool,

    /// Internal: serve the clipboard payload on stdin until another client
    /// takes the selection. Used by the clipboard backend's self-reexec.
    #[arg(long, hide = true)]
    clipboard_daemon: bool,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();

    // Clipboard child: no logging/state bootstrap - stdout is the parent's
    // readiness pipe and must stay clean.
    if cli.clipboard_daemon {
        return ultranix_mcp::providers::clipboard::serve_clipboard_stdin();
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

    let session = SessionInfo::detect();
    let providers = if cli.mock {
        Providers::all_mocks()
    } else {
        detect_providers(&session)
    };

    let policy = Policy::from_cli(cli.readonly, &cli.allow_tools, &cli.deny_tools);
    let security = SecurityContext::new(policy);

    let server = UltraNixServer::new(providers, cli.category).with_security(security);
    server.serve_stdio().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_defaults_to_stdio() {
        let cli = Cli::try_parse_from(["ultranix-mcp"]).unwrap();
        assert!(cli.category.is_empty());
        assert!(!cli.mock);
        assert!(!cli.readonly);
        assert!(cli.allow_tools.is_empty());
        assert!(cli.deny_tools.is_empty());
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
        ])
        .unwrap();
        assert!(cli.readonly);
        assert_eq!(cli.allow_tools, vec!["screenshot", "get_windows"]);
        assert_eq!(cli.deny_tools, vec!["plugin_run"]);
    }

    #[test]
    fn cli_parses_categories() {
        let cli = Cli::try_parse_from(["ultranix-mcp", "--category", "mouse,keyboard"]).unwrap();
        assert_eq!(cli.category, vec!["mouse", "keyboard"]);
    }

    #[test]
    fn cli_rejects_removed_flags() {
        for args in [
            vec!["--transport", "http"],
            vec!["--transport", "stdio"],
            vec!["--stdio"],
            vec!["--bind", "127.0.0.1:3010"],
            vec!["keygen"],
            vec!["--allow-destructive"],
            vec!["--policy", "/tmp/policy.toml"],
        ] {
            assert!(
                Cli::try_parse_from(std::iter::once("ultranix-mcp").chain(args.iter().copied()))
                    .is_err(),
                "removed flag accepted: {args:?}"
            );
        }
    }
}
