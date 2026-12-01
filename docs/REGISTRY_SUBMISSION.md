# Registry Submission Packet

Ready-to-paste listings for the major MCP registries and package channels.
Copy each section to the corresponding registry's "Add server / Submit" form.
All six phases shipped at **v1.0.0**, the post-v1 backlog wave
(damage-driven capture, OCR cache) landed at
**v1.1.0**, and the breadth wave (clipboard tools, plugin tool-macros,
bounded `screen_record`, sway/Wayfire/river/KDE/GNOME detection + the
`sway-ipc` window provider, per-backend cargo features, history v2) landed
at **v1.2.0**, and the policy-and-governance wave (runtime `policy.toml`
access control with per-key role scoping, `--readonly`/`--allow-tools`/
`--deny-tools`, `-32018`/`-32019` denials, audit-log HMAC signing)
landed at **v1.3.0**, and the reach wave
(Wayfire/river/GNOME window rungs, `screen_stream` live capture,
plugin-exposed dynamic tools, the OCI image pipeline + `-bin` package)
landed at **v1.4.0**- the package/channel rows
below mark which submissions are still pending.

**Date:**2026-09-16
**Maintainer:**jxoesneon (`https://github.com/jxoesneon`)
**Repo:**`https://github.com/jxoesneon/ultranix-mcp`
**License:**ISC

---

## Universal one-liner

```
ultranix-mcp - Enterprise-grade, secure Linux desktop automation for AI
agents (mouse, keyboard, screen/OCR/vision + bounded & live rolling
capture, AT-SPI2 UI
tree, Hyprland/sway/Wayfire/GNOME window control, clipboard tools, plugin
tool-macros,
browser DOM) via the Model Context Protocol. Rust + tokio + rmcp.
SOC2-ready posture: audit logging, consent gate, input sanitization, and
AES-256-GCM-encrypted action history.
```

---

## Package naming

| Channel | Name | Status |
| --- | --- | --- |
| crates.io | `ultranix-mcp` | publish pending (`cargo install ultranix-mcp`) |
| AUR | `ultranix-mcp` (source build), `ultranix-mcp-bin` (prebuilt binary), `ultranix-mcp-git` (`main` HEAD) | PKGBUILDs shipped under `packaging/`; submission pending - see [PACKAGING.md](PACKAGING.md) |
| GitHub Releases | `ultranix-mcp` (per-arch tarballs) | every tag (`release.yml`) |
| OCI image | `ghcr.io/jxoesneon/ultranix-mcp` | shipped at v1.4.0 - root `Dockerfile` + `.github/workflows/oci.yml` publish on `v*` tags and `workflow_dispatch`; the committed `server.json` points its single `packages[]` entry at `ghcr.io/jxoesneon/ultranix-mcp:1.4.0`; the image remains for the **documented degraded mode**(headless/CI use only; the native install is primary - see [PACKAGING.md](PACKAGING.md) §1) |
| Nix flake | `github:jxoesneon/ultranix-mcp` | `flake.nix` shipped at v1.2.0 - **unverified**(never evaluated; see [PACKAGING.md](PACKAGING.md) §4) | ## Install commands (documented in README)

```bash
# crates.io
cargo install ultranix-mcp

# AUR (Arch / Manjaro) - prebuilt binary, source build, or git HEAD
paru -S ultranix-mcp-bin        # or: ultranix-mcp / ultranix-mcp-git

# From source
git clone https://github.com/jxoesneon/ultranix-mcp
cd ultranix-mcp && cargo build --release

# Run - stdio (MCP client spawns the process)
ultranix-mcp
```

## Environment variables (referenced by every listing)

| Variable | Purpose | Default |
| --- | --- | --- |
| `ULTRANIX_MCP_HISTORY_SECRET` | AES-256-GCM secret for `~/.ultranix-mcp/history.json` | per-install generated at first run |
| `ULTRANIX_MCP_AUDIT_SECRET` | Optional HMAC-SHA256 signing of every `audit.jsonl` line (v1.3.0) - enable on a fresh/rotated log; pre-secret unsigned lines fail verification | unset |

## Runtime requirements (must appear in listings)

- Linux, Wayland session; **Hyprland**for full functionality (other wlroots
  sessions get sway `sway-ipc`, Wayfire `wayfire-ipc` (v1.4.0), river the
  focused-view-only `riverctl` rung (v1.4.0), shared `wlr-toplevel`, and
  `grim`/`slurp` capture; KDE `kdotool`, GNOME the Window Calls Shell
  extension (`gnome-shell`, v1.4.0 - extension install required); KDE/GNOME
  Wayland have no capture/input backend)
- Optional: AT-SPI2 enabled for `get_ui_tree`/`find_element`;
  `wl-clipboard` (`wl-copy`/`wl-paste`) for the
  clipboard tools; `riverctl` (ships with river) for the river window
  rung
- No Node/Python dependency - single static Rust binary

---

## 1. Official MCP Registry (`registry.modelcontextprotocol.io`)

**Required metadata**(per the registry's `server.json` schema):

- `name`: `io.github.jxoesneon/ultranix-mcp` (reverse-DNS, GitHub-namespaced)
- `description`: one line, ≤ 100 chars
- `version`: must equal the release tag being published
- `packages[]`: at least one installable package reference

**`server.json`**(committed at `server.json` in repo root - schema
2025-12-11; passes `mcp-publisher validate`; published via
`mcp-publisher` on each tag. First published 2026-09-16 for v1.4.0):

```json
{
  "$schema": "https://static.modelcontextprotocol.io/schemas/2025-12-11/server.schema.json",
  "name": "io.github.jxoesneon/ultranix-mcp",
  "description": "Secure Linux desktop automation - input, screen/OCR/vision, AT-SPI2 UI tree, window, clipboard",
  "version": "1.4.0",
  "title": "ultranix-mcp",
  "repository": {
    "url": "https://github.com/jxoesneon/ultranix-mcp",
    "source": "github"
  },
  "websiteUrl": "https://github.com/jxoesneon/ultranix-mcp",
  "packages": [
    {
      "registryType": "oci",
      "identifier": "ghcr.io/jxoesneon/ultranix-mcp:1.4.0",
      "transport": { "type": "stdio" },
      "runtimeHint": "docker",
      "environmentVariables": [
        { "name": "ULTRANIX_MCP_HISTORY_SECRET", "description": "AES-256-GCM secret for encrypted action history (per-install generated if unset)", "isRequired": false, "isSecret": true },
        { "name": "ULTRANIX_MCP_AUDIT_SECRET", "description": "Optional HMAC-SHA256 signing secret for audit.jsonl lines (tamper evidence for SIEM ingestion)", "isRequired": false, "isSecret": true }
      ]
    }
  ],
  "remotes": [],
  "keywords": ["mcp", "linux", "wayland", "hyprland", "automation", "accessibility", "ocr", "computer-use", "rust"]
}
```

Notes for the submission PR:

- crates.io is not a `registryType` the official registry accepts today; the
  OCI package is the canonical installable, with `cargo install` documented
  in the README and description.
- The OCI/`docker` `runtimeHint` is the **documented degraded container
  mode**(`docs/ARCHITECTURE.md` Deployment Architecture, PACKAGING.md §1):
  it requires bind-mounting `$XDG_RUNTIME_DIR` and the session bus, and
  yields `None` capture/input providers. The **native install is
  primary** (crates.io/AUR); the image exists for headless tooling and CI
  smoke tests only - do not present it as a production topology in any
  listing.
- `transport.type` is `stdio`; there is no remote endpoint or listener.
- Version in `server.json` MUST equal the git tag. `server.json` is
  validated with `mcp-publisher validate` before registry submission (there
  is no automated CI gate - re-check `version`, `identifier`, and
  `packages[].version` against the tag by hand).

---

## 2. mcp.so

- **Name:**ultranix-mcp
- **Description:**Secure Linux desktop automation MCP server: mouse,
  keyboard, screenshots + bounded/live screen capture, OCR + vision finding,
  AT-SPI2 UI tree, Hyprland/sway/Wayfire/GNOME window control, clipboard
  tools, plugin
  tool-macros, browser DOM queries. Enterprise controls (audit, rate
  limit, sanitization, encrypted action history, consent gate) built in.
- **Repo:**`https://github.com/jxoesneon/ultranix-mcp`
- **Tags:**`linux`, `wayland`, `hyprland`, `automation`, `vision`, `ocr`

---

## 3. awesome-mcp-servers (PR entry)

Append under **Desktop Automation**:

```markdown
- [jxoesneon/ultranix-mcp](https://github.com/jxoesneon/ultranix-mcp)    - Secure Linux desktop automation for AI agents: mouse/keyboard injection, screenshots + bounded/live capture, OCR + OWL-ViT visual search, AT-SPI2 UI tree, Hyprland/sway/Wayfire/GNOME window control, clipboard tools, plugin macros, and browser DOM queries. Rust + rmcp; stdio transport.
```

Emoji legend compliance:  Rust,  Linux,  local/self-hosted. Entry is
alphabetised and one line, per the list's contributing rules.

---

## 4. Glama.ai

- **Name:**ultranix-mcp
- **Description:**Enterprise-grade, secure Linux desktop automation for AI
  agents (mouse, keyboard, screen/OCR/vision, window & UI control).
- **GitHub:**`https://github.com/jxoesneon/ultranix-mcp`
- **Language:**Rust
- **Runtime:**native binary (cargo / AUR)
- **Transports:**stdio
- **License:**ISC
- **Topics:**`mcp-server`, `linux`, `wayland`, `hyprland`, `automation`,
  `accessibility`, `computer-use`

---

## 5. PulseMCP

- **Name:**ultranix-mcp
- **Category:**Desktop Automation / Linux
- **URL:**`https://github.com/jxoesneon/ultranix-mcp`
- **Description:**Desktop automation + visual intelligence for Linux via
  MCP. Native mouse/keyboard/screen control on Wayland/Hyprland, OCR and
  open-vocabulary icon finding (ONNX), AT-SPI2 UI-tree access.
  Security-first: audit logging, input
  sanitization, AES-256-GCM-encrypted action history. Single
  Rust binary; stdio transport; crates.io and AUR packages.
- **Tags:**`linux`, `wayland`, `automation`, `ocr`, `vision`, `computer-use`

---

## 6. Smithery.ai

- **Name:**ultranix-mcp
- **Category:**Desktop / OS Automation
- **Description:**Enterprise-grade Linux desktop automation for AI agents.
- **Install:**`cargo install ultranix-mcp` (the client spawns the binary over stdio)
- **Env vars:**`ULTRANIX_MCP_HISTORY_SECRET`,
  `ULTRANIX_MCP_AUDIT_SECRET` (opt-in)
- **Repo:**`https://github.com/jxoesneon/ultranix-mcp`

---

## Submission checklist

- [x] `README.md` leads with security posture + tool summary table; links to
  `docs/TOOLS.md`, `docs/API_VERSIONING.md`, `SECURITY.md`
- [x] `docs/TOOLS.md` complete for every shipped tool (this repo)
- [x] `SECURITY.md` and `LICENSE` (ISC) present
- [x] `server.json` committed at repo root; `mcp-publisher validate` passes;
  version matches the release tag
- [x] `Cargo.toml` metadata complete: `description`, `license = "ISC"`,
  `repository`, `keywords = ["mcp", "linux", "automation", "wayland", "hyprland"]`,
  `categories = ["command-line-utilities"]`
- [x] Release tag + notes published (`v1.4.0`)
- [x] `cargo publish` run for `ultranix-mcp` (v1.4.0 live on crates.io).
  AUR `ultranix-mcp-bin` submission is **blocked externally**: AUR account
  registration is paused (503, anti-abuse measure - no retry queue;
  announcements on aur-general). `.SRCINFO` files ship under `packaging/`
  for when registration reopens.
- [x] GitHub topics set: `mcp`, `mcp-server`, `linux`, `wayland`, `hyprland`,
  `automation`, `ocr`, `computer-use`, `rust`
- [x] `assets/icon.png` (512×512) present + advertised via `server.json`
  `icons` (lands on the registry at the next version publish - the registry
  rejects re-publishing an existing version)
- [x] Official MCP registry: `io.github.jxoesneon/ultranix-mcp` v1.4.0
  published 2026-09-16 (`status: active`). AUR pending the pause above.
