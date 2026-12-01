# ADR 0010: Runtime Access-Control Policy

- **Status:**Accepted
- **Date:**v1.3.0 wave
- **Deciders:**ultranix-mcp maintainers
- **Related:**SECURITY.md, docs/API_VERSIONING.md "Runtime Policy"

## Context

The server ships with a coarse `--category` capability cap and no per-call
governance gate. Operators need finer control over what a client may do:

- Read-only clients that only expose observation tools.
- Per-tool allow/deny lists for least-privilege client roles.

The enterprise/governance surface (consent gate, audit log, encrypted
history, TOML policy file, per-key scoping) was **removed in a later
release**; the runtime access-control policy is the product's security
surface and is CLI-driven only.

## Decision

- A single default `Role` is resolved once at startup from the CLI flags
  `--readonly`, `--allow-tools=...`, `--deny-tools=...`, and applies to
  every stdio caller. There is **no policy file** and **no per-key
  scoping** (the server is stdio-only; the Unix account is the trust
  boundary).
- A `Role` contains:
  - `readonly: bool` - shortcut that allows only the non-mutating tool set.
  - `allow_tools: Option<HashSet<String>>` - explicit allowlist.
  - `deny_tools: HashSet<String>` - explicit denylist.
- Evaluation order for a tool under the default role:
  1. If tool is in `deny_tools` -> deny (deny always wins).
  2. If `readonly` -> allow only when the tool is in the readonly preset
     **or**in `allow_tools` - the allowlist *unions* with the preset, so
     operators can opt individual mutating tools back in; otherwise deny.
  3. If `allow_tools` is `Some` (and `readonly` is false) and tool is not
     in it -> deny.
  4. Otherwise allow.
- Readonly allowlist (non-mutating catalog, 15 tools): `screenshot`,
  `screen_info`, `color_at`, `get_ui_tree`, `get_focused_element`,
  `find_element`, `find_text_on_screen`, `find_icon`,
  `wait_for_ui_element`, `sleep`, `mouse_get_position`, `get_windows`,
  `get_active_window`, `plugin_list`, `plugin_run`. The preset is strictly
  observation-only; the excluded tools are denied because they mutate or
  disclose state: all mouse/keyboard input, `invoke_element` (performs
  AT-SPI actions - equivalent to input), `screen_highlight` (draws a
  visible overlay), `set_spatial_focus` (writes process-global state),
  `clipboard_get` and
  `clipboard_set`/`clipboard_clear` (clipboard contents), `plugin_reload`
  (server-state mutation), `window_control`, `mouse_move_path`.
- Policy is applied in both `tools/list` (so the advertised surface matches
  the caller's role) and `tools/call` (so a forged `tools/call` request for
  a hidden tool is denied). The denial is returned as `data.denial_reason`
  alongside `data.kind` (`ReadOnlyMode`/`NotInToolList`, codes
  `-32018`/`-32019`).
- Plugin re-entry (`plugin_run` step dispatch) re-enters the policy check
  for every step under the same default role.

## Consequences

- Least-privilege roles are configured by the client or launcher.
- Read-only mode makes it safe to expose the server to less-trusted clients.
- The deny/readonly/allow precedence is simple and fail-closed: any ambiguity
  resolves to deny.
- Plugin re-entry (`plugin_run` step dispatch) uses the same default role,
  so policy applies to plugin steps too.
- There is no fleet config file and no per-key scoping; policy is
  per-process via CLI flags.
