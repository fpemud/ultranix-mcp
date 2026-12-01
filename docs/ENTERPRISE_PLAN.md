# ultranix-mcp - Enterprise & Governance Plan

> **Status: superseded.**The enterprise/governance features described by the
> previous revision of this document were **removed in this release** and are
> no longer part of the product.

The removed features are:

- Audit log (`<state>/logs/audit.jsonl`, `ULTRANIX_MCP_AUDIT_SECRET`,
  HMAC-SHA256 signing)
- Encrypted action history (`<state>/history.json`, `UNXHIST2` framed
  append log, `ULTRANIX_MCP_HISTORY_SECRET`)
- Destructive-action consent gate (`consent_token`, `-32015
  ConsentRequired`)
- Command/path whitelist (`system_command`, `validate_command`,
  `WhitelistError`, path constraints)
- CLI flags `--allow-destructive` and `--policy` / `--policy-file`
  (`policy.toml`, per-key role scoping)

The **runtime access-control policy** remains the product's security surface:
the default `Role` with `readonly` / `allow_tools` / `deny_tools`, applied to
every stdio caller via the kept CLI flags `--readonly`, `--allow-tools`, and
`--deny-tools`. There is no file loading and no per-key scoping. Input
sanitization and the internal pinned-binary spawn are also retained.

See [README.md](../README.md) and [SECURITY.md](../SECURITY.md) for the
current security model, and
[ADR 0010](adr/0010-policy-controls.md) for the policy design.
