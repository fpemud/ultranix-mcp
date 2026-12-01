# API Key Management - retired

`ultranix-mcp` is now **stdio-only**. The HTTP transport, `uxcp_*` API keys,
`ULTRANIX_MCP_API_KEY*`, `ULTRANIX_MCP_DISABLE_AUTH`, `ULTRANIX_MCP_BIND`,
`--transport`, `--bind`, and the `keygen` subcommand have been removed.

There is no network listener and no client credential to manage. The client
that spawns the process owns its stdin/stdout, and the Unix account is the
trust boundary. See [HEADLESS_AUTH.md](HEADLESS_AUTH.md) for local and
remote-stdio operation, and [SECURITY.md](../SECURITY.md) for the tool-call
security pipeline.

Secrets that still apply:

- `ULTRANIX_MCP_HISTORY_SECRET` - AES-256-GCM key for action history.
- `ULTRANIX_MCP_AUDIT_SECRET` - optional HMAC for audit records.
