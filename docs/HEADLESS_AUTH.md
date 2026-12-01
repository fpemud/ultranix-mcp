# Headless & Remote Operation - ultranix-mcp

**Status**: describes the stdio-only build. There is no HTTP transport, no
API key, and no listener.

## 1. Why stdio has no authentication

The MCP client *spawns* `ultranix-mcp` and owns its stdin/stdout pipes. The
server runs as the spawning user with no elevated privilege. Anyone able to
attach to those pipes already has the stronger capability of executing code
as that user, so an API key would only authenticate a caller that already
holds superset access. The trust boundary is the Unix account itself.

This does **not** make a malicious prompt-injected agent harmless: the
transport is unauthenticated, but the tool pipeline (sanitization, command
and path whitelists, consent gate, audit, encrypted history) still applies to
every call.

## 2. Remote operation

There is no port to forward. To drive a desktop on another host, configure
the MCP client to launch the binary over SSH, with the remote session
environment inherited by that process:

```json
{
  "mcpServers": {
    "ultranix": {
      "command": "ssh",
      "args": ["-T", "user@desktop-host", "ultranix-mcp"]
    }
  }
}
```

Requirements:

- The remote login shell must have `WAYLAND_DISPLAY`, `XDG_RUNTIME_DIR`, the
  compositor socket, and the session D-Bus address available to the spawned
  process. A plain non-login SSH session often does not.
- `ssh -X`/`ssh -Y` forward X11, not Wayland, and add reverse exposure; they
  are not useful here.
- Secrets belong in the remote process environment (for example via
  `~/.config/environment.d/` or the SSH client's `SendEnv`/`SetEnv`), not in
  the MCP client config.

## 3. Local client (simplest and strongest)

```json
{
  "mcpServers": {
    "ultranix": {
      "command": "/usr/bin/ultranix-mcp",
      "args": ["--category=mouse,keyboard,vision"]
    }
  }
}
```

No key, no port, no tunnel - the process-spawn boundary is the security model.

## 4. Headless hosts

"Headless" means no display variables, not necessarily no desktop:

| Deployment | Session | Provider ladders |
| ---------- | ------- | ---------------- |
| Headless wlroots compositor (`WLR_BACKENDS=headless`) with a Wayland socket | `Wayland` | Full |
| Bare SSH shell / container / seatless systemd user manager | `Headless` | Empty - every provider-backed tool returns `-32010 ProviderUnavailable` |

On a truly headless host the server core still works: `sleep`, action
history, plugins, and `system_command` dispatch (its whitelisted helpers fail
at exec time without a display). See [HEADLESS.md](HEADLESS.md) for headless
compositor recipes.

## 5. Checklist

- [ ] Prefer local stdio; for remote use, spawn the binary over SSH rather
      than exposing a service port.
- [ ] Ensure the spawned process inherits the graphical session environment.
- [ ] Keep audit records enabled; on an unattended but logged-in session the
      audit log is the only witness to injected input.
- [ ] Unattended-but-logged-in sessions are high risk: injected input can
      interact with a lock screen.

*See also: [HEADLESS.md](HEADLESS.md), [THREAT_MODEL.md](THREAT_MODEL.md),
[SECURITY.md](../SECURITY.md).*
