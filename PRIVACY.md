# Privacy Policy

**Last updated**: 2026 - **Policy version**: 1.3.0
**Status**: Implemented - describes the data handling of shipped ultranix-mcp
v1.4.1.

## Overview

ultranix-mcp is a **local-first**desktop automation server. It runs on your
machine, under your user session, and - by default - makes **zero outbound
network calls**. It exists to let an AI client see and drive your desktop;
everything it learns stays on the host unless you explicitly configure an
integration.

**The short version:**no analytics, no crash telemetry, no cloud sync, no
third-party SDKs phoning home - unless you turn one on.

---

## Local-First Guarantees

1. **No default egress.**The server opens no outbound connections and
   creates no listening socket during normal operation. It communicates
   only over stdio with the MCP client that spawned it.
2. **No hidden persistence.**Every artifact the server writes lives under
   `~/.ultranix-mcp/`. There is no state anywhere else except temporary
   screenshot files under `/tmp` (created via `mktemp`, mode `0600`, deleted
   after use).
3. **No covert channels.**Screenshot pixel data is returned to the MCP client
   that requested it and is otherwise never transmitted, logged, or persisted.

---

## Data Inventory

### What exists, where it lives, and how long it stays

| Data | Contents | Location | At-rest protection | Retention |
| ---- | -------- | -------- | ------------------ | --------- |
| **Screenshots**| Raw frame data requested by capture tools | In-memory; `/tmp` only if a tool needs a file | `mktemp` + `0600` + explicit cleanup | Lifetime of the request |
| **Capture scratch**| Single-shot frame dirs used by capture helpers (`grim`/`slurp`) | `~/.ultranix-mcp/captures/` (or `0700` `/tmp` dir fallback) | Server-owned `0700` dirs; frames opened `0600`/`O_NOFOLLOW` | **Scratch only** - unlinked after the call |
| **Clipboard contents**(v1.2.0) | Whatever `clipboard_get` reads; payload given to `clipboard_set` | In-memory (returned to client) / helper stdin | Text-only, ≤1 MiB; never written to disk by the server | Lifetime of the request |
| **Plugin manifests**(v1.2.0) | Declarative tool-macro JSON you (or your agent) install | `~/.ultranix-mcp/plugins/*.json` | State dir `0700`; read-only scan per call | Until deleted |
| **ONNX models**| Local vision/inference models | `~/.ultranix-mcp/models/` | SHA-256-verified at download | Until deleted |

### Notes on the sensitive items

- **Screenshots are the crown jewels.**Frame data is processed in memory and
  returned directly to the requesting client. A file under `/tmp` is only
  created when an external pinned helper (e.g. `grim`) requires a
  path argument - it is then created via `mktemp` with mode `0600` and
  removed after the call completes.
- **No capture tool persists frames.**`screenshot`/`color_at` frames live
  only in memory (or a `0600` temp file deleted after the call).
  `~/.ultranix-mcp/captures/` is a scratch directory for single-shot
  capture frames, unlinked after use - nothing accumulates there.
  (`screen_record` and `screen_stream` were removed; they were the only
  capture tools that wrote kept output.)
- **Clipboard reads surface ambient exposure.**`clipboard_get` returns
  whatever the session clipboard already holds - frequently copied secrets -
  to the requesting client. The server does not persist clipboard contents;
  treat them as sensitive.

---

## What Is NEVER Collected or Transmitted

-  Screen contents, window titles, or a11y-tree text - sent anywhere other
  than the requesting MCP client
-  Keystroke content beyond what an explicit `type_text` call was given
-  Microphone, camera, or any sensor data
-  Contact lists, browser history, or file contents outside an explicit tool
  call's arguments
-  Device fingerprinting, install IDs, or usage analytics
-  Any telemetry to us - there is no "ultranix cloud" to send it to

---

## Third-Party / Network Interactions

| Interaction | When | Destination | Opt-out |
| ----------- | ---- | ----------- | ------- |
| ONNX model download | **Once**, on first use of a vision tool | Model host (checksum-pinned) | Place models manually in `~/.ultranix-mcp/models/` - no download occurs |
| Everything else | - | **None**| - | There is no update checker, no license phone-home, no feature-flag service.

---

## Your Rights & Controls

### Access

There is no server-side action history or audit log to export. The only
persistent data the server writes is downloaded ONNX models and any
plugin manifests you install - all under `~/.ultranix-mcp/`.

```bash
ls ~/.ultranix-mcp/captures/     # capture scratch dir (frames unlinked after use)
ls ~/.ultranix-mcp/models/       # downloaded ONNX models
ls ~/.ultranix-mcp/plugins/      # plugin tool-macro manifests (v1.2.0)
```

### Erasure

```bash
rm -rf ~/.ultranix-mcp/models/      # downloaded ONNX models
rm -rf ~/.ultranix-mcp/captures/    # capture scratch dir (safe to clear)
rm -rf ~/.ultranix-mcp/plugins/     # plugin tool-macro manifests (v1.2.0)
```

Deleting the entire `~/.ultranix-mcp/` directory returns the host to a
pre-install data state.

### Restriction of processing

The server keeps no action history and writes no audit log, so there is no
server-side record of tool invocations to restrict or disable - the only
history that exists is whatever your MCP client chooses to retain on its side.

### Portability

Plugin manifests are JSON - plain text, importable anywhere. There is no
encrypted server-side store to export.

---

## Honest Caveats

- **Wayland gives screenshot data to any app the compositor authorizes.**Once
  wlr-screencopy captures pixels for an authorized client, they are as exposed
  as your compositor allows - which is a session-policy decision, not ours.
- **The MCP client sees what you let it see.**Privacy ends at the trust
  boundary of whichever AI client you connect; this policy governs the server,
  not your client's upstream behavior.
- **Full-disk encryption is on you.**We recommend LUKS on CachyOS; without it,
  `/tmp` artifacts and swap can leak what `0600` permissions cannot.

---

## Compliance Posture

Designed against GDPR principles (data minimization, local storage, consent
for optional telemetry) and Privacy-by-Design. Because all processing is local
and no data controller relationship with us exists, most regulatory transfer
concerns do not apply to default operation.

**Open source transparency**: every collection claim in this document is
verifiable in the source tree.

---

*Questions about this policy: open a GitHub issue (non-sensitive) - for
sensitive matters use the security channel in SECURITY.md.*
