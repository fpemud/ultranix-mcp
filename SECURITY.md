# Security Policy

**Project**: ultranix-mcp - Rust MCP server for Linux desktop automation (Wayland/Hyprland, CachyOS)
**Status**: Implemented (v1.4.0) - this document describes the shipped security design. Where the implementation still lags this document (called out inline), the gap is tracked as a defect or roadmap item.

ultranix-mcp grants AI agents the ability to see the screen and inject input on a
live desktop session. That is an inherently high-privilege capability. This
document covers (1) the vulnerability reporting policy, (2) the security
architecture, and (3) a hardening checklist for deployers. The detailed attack
surface analysis lives in [docs/THREAT_MODEL.md](docs/THREAT_MODEL.md).

---

## Supported Versions

| Version | Supported |
| ------- | --------- |
| 1.x | - security fixes ship as patch releases on `main` |
| 0.1.x-0.5.x (pre-stable) | - upgrade to 1.x |
| forks | | The project does not maintain backport branches. Security fixes are
released as new patch versions; operators are expected to upgrade.

---

## Reporting a Vulnerability

**Please DO NOT report security vulnerabilities through public GitHub issues,
public Discord channels, or PR descriptions.**

### Private reporting channel

1. **GitHub Security Advisories**(preferred):
   `https://github.com/jxoesneon/ultranix-mcp/security/advisories/new`
2. **Email fallback**: security contact listed in `Cargo.toml` `authors` field
   (pending assignment). If no contact is listed yet, use GitHub
   Security Advisories only.

### What to include

- Affected version / commit
- Description of the vulnerability and its security impact
- Steps to reproduce (a minimal MCP client script is ideal)
- Whether exploitation requires stdio access, a malicious MCP client, or
  local user access
- Suggested mitigation, if any

### Response SLA

| Stage | Commitment |
| ----- | ---------- |
| Acknowledgment | Within **48 hours**|
| Triage & severity assessment | Within **7 days**(CVSS 3.1 scored) |
| Fix - Critical (RCE-equivalent: auth bypass, policy escape) | Within **14 days**|
| Fix - High/Medium | Within **30 days**|
| Fix - Low | Next regular release | ### Disclosure process

1. Reporter is kept informed at each stage above.
2. Fix is developed privately, released as a patch version with a generic
   changelog entry.
3. A GitHub Security Advisory (GHSA) is published **7 days after**the patch
   release, crediting the reporter unless anonymity is requested.
4. If a fix slips past SLA, the reporter may disclose independently; we will not
   contest good-faith disclosure after SLA expiry.

There is currently **no bug bounty program**. Reporters are credited in the
GHSA and release notes.

---

## Security Architecture

ultranix-mcp is built in Rust 2024 on the `rmcp` SDK. Every tool invocation
passes through a fixed defense-in-depth pipeline. No layer is trusted to be
sufficient on its own.

### Transport

**stdio only.** There is no HTTP listener. The client spawns the process and
owns its stdin/stdout. Any party able to attach to stdio already executes code
as the user; authentication would add no boundary.

### Request pipeline (every tool call)

```
runtime policy (readonly/allow/deny)
    -> shell-metacharacter sanitization
```

| Layer | Control | Failure mode |
| ----- | ------- | ------------ |
| Runtime policy | `--readonly` non-mutating preset, `--allow-tools`/`--deny-tools` per-tool lists | Reject + `denial_reason` (`readonly_mode`/`not_in_tool_list`) |
| Sanitization | Strip/reject shell metacharacters in any argument | Reject + `SanitizationRejected` | #### Pinned-binary spawn

Provider-internal helpers are resolved to their **absolute path at startup
and pinned**- a hijacked `PATH` cannot redirect execution. `kdotool`
(KDE window rung) and `riverctl` (river
window rung, v1.4.0) are spawned only by provider code, with scrubbed
environments and bounded execution. The clipboard is in-process
(`wl-clipboard-rs`) - no helper binary. There is **no external
command-execution surface**: no caller-visible shell-out.

### Backend privilege posture

Input injection and capture use the least-privileged backend available, in this
preference order:

1. **Wayland-native virtual input**(`zwlr_virtual_pointer_v1` + virtual
   keyboard protocol) - compositor-sandboxed, runs as the session user,
   **no root, no extra group membership**. It is the only input backend:
   sessions without these protocols get `ProviderUnavailable`. See
   [docs/THREAT_MODEL.md](docs/THREAT_MODEL.md#4-linux-specific-attack-surfaces-detailed).

Screen capture uses **wlr-screencopy**where the compositor supports it, falling
back to the pinned `grim`/`slurp` helpers. Compositor control goes
through the **hyprctl IPC socket**(or **sway's `$SWAYSOCK`**on sway
sessions, v1.2.0+; **Wayfire's `$WAYFIRE_SOCKET`**`ipc`/`ipc-rules`
plugins, the pinned **`riverctl`**subprocess on river - a
focused-view-only rung: no window-list IPC exists, so
`get_windows`/`get_active_window` return `isError` results while
`window_control` drives the focused view (and `riverctl` is
provider-internal) - and GNOME's **Window Calls**
extension object on
session D-Bus, all
v1.4.0+; `org.gnome.Shell.Eval` is deliberately never used) and **AT-SPI2**
for the accessibility tree.

### Storage

| Artifact | Location | Protection |
| -------- | -------- | ---------- |
| Plugin manifests | `~/.ultranix-mcp/plugins/*.json` | Declarative tool-macros (no code); strict validation; state dir `0700`; fresh read-only scan per call. A `tool` section (v1.4.0) registers the plugin as a `tools/list` entry - calls route through `plugin_run`'s secured dispatch with dual policy (the tool's own name **and**`plugin_run` must be allowed) |
| Capture scratch | `~/.ultranix-mcp/captures/` (or `0700` `/tmp` dir fallback) | Server-owned `0700` dirs; single-shot frames opened `0600`/`O_NOFOLLOW`, unlinked after use |
| Screenshots | In-memory; tmp files only when required | `mktemp` + mode `0600` + explicit cleanup |
| ONNX models | `~/.ultranix-mcp/models/` | SHA-256 checksum verified at download | ### Supply chain

- `Cargo.lock` committed; releases built with `--locked`.
- `cargo audit` and `cargo deny` in CI; advisories gate release.
- Dependencies pinned to exact versions; new dependencies require review.
- Vendored/downloaded ONNX models verified against published SHA-256 checksums
  before first use.

---

## Hardening Checklist for Deployers

**Transport & secrets**

- [ ] Remember that stdio is deliberately unauthenticated: the MCP client
  that spawns the process is fully trusted. Only configure clients you trust.

**Process isolation**

- [ ] Runs under a dedicated, unprivileged service user - **not**root, and
  ideally not the interactive login user (so a compromised MCP client cannot
  silently read unrelated user files through tool path arguments)
- [ ] `~/.ultranix-mcp/` mode `0700`
- [ ] systemd hardening recommended: `NoNewPrivileges=yes`,
  `ProtectSystem=strict`, `ProtectHome=read-only` (with `ReadWritePaths=` for
  the data dir), `PrivateTmp=yes`
- [ ] Wayland virtual input needs no udev rule, extra group, or kernel-level
  input path; sessions without the wlr protocols answer
  `ProviderUnavailable`.

**Exposure surface**

- [ ] hyprctl IPC socket (`$XDG_RUNTIME_DIR/hypr/`) not forwarded, not shared
  into containers, not chmod'd beyond session-user access

**Operations**

- [ ] `cargo audit` run on every upgrade
- [ ] Full-disk encryption (e.g., LUKS) enabled - swap and tmp files are
  outside the server's control

---

## Known Limitations (honest assessment)

- **A fully authorized client can drive the whole desktop.**The runtime
  access-control policy bounds but does not eliminate this risk: a
  prompt-injected but trusted agent is inside the trust boundary.
- **stdio is deliberately unauthenticated.**This is correct for the local
  threat model but means any process running as the user that can launch or
  ptrace the server can use it.
- **Input is compositor-scoped, not kernel-trusted.**The wlr virtual input
  backend injects only into the Wayland session; there is no uinput path and
  no fallback that bypasses the compositor.
- **AT-SPI2 exposes the a11y tree to the session bus.**Any local application
  on the same bus can read window contents; ultranix-mcp does not add a
  boundary there, it inherits the existing one.
---

**Last updated**: 2026 - Policy version 1.4.0
