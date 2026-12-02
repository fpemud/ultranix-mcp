# Threat Model - ultranix-mcp

**Version**: 1.4.0 - **Status**: Implemented (describes the shipped v1.4.0
system; mitigations marked *post-v1* are roadmap)
**Scope**: ultranix-mcp as deployed on its target environment - a single-user
Wayland/Hyprland desktop on CachyOS (v1.2.0 detection additionally covers
sway/Wayfire/river/KDE/GNOME sessions; v1.3.0 adds the runtime policy
layer; v1.4.0 adds the Wayfire `wayfire-ipc`, river `riverctl` (since
removed), and GNOME `gnome-shell` Window Calls window rungs), consumed by
a local or SSH-tunneled MCP client.

This is the security design document of record. It names the attackers we
design against, maps STRIDE threats onto every component, dissects the
Linux-specific surfaces that generic MCP threat models miss, and - most
importantly - says plainly what we do **not**protect against.

---

## 1. System Overview

```
                ┌────────────────────────────────────────────────┐
                │              MCP client (AI agent)             │
                └───────┬──────────────────────────────┬─────────┘
                   stdio│
                        │
                ┌───────v────────────────────────────────────────┐
                │                 ultranix-mcp                   │
                │  ┌──────────────────────────────────────────┐  │
                │  │ Defense-in-depth pipeline                │  │
                │  │ policy -> sanitize                        │  │
                │  └──────────────────────────────────────────┘  │
                │  ┌──────────┐ ┌──────────┐ ┌───────────────┐   │
                │  │ capture  │ │  input   │ │  observation  │   │
                │  │ backends │ │ backends │ │   backends    │   │
                │  └──────────┘ └──────────┘ └───────────────┘   │
                └───────┬───────────────┬────────────────┬───────┘
                        │               │                │
        ┌───────────────v───┐  ┌────────v─────────┐  ┌───v──────────────┐
        │  Wayland/Hyprland │  │  session input   │  │  session buses   │
        │  wlr-screencopy   │  │  wlr virtual inp │  │  AT-SPI2, IPC sock│
        └───────────────────┘  └──────────────────┘  └──────────────────┘
                        │               │                │
                ┌───────v───────────────v────────────────v───────┐
                │        ~/.ultranix-mcp/  (reserved)           │
                │  no persistent model/plugin storage           │
                └────────────────────────────────────────────────┘
```

### Trust boundaries

| Boundary | Crosses when... | Consequence if violated |
| -------- | ------------- | ----------------------- |
| **TB-1: Client ↔ server**| stdio spawned by the MCP client | Attacker issues tool calls |
| **TB-2: Server ↔ compositor**| Wayland protocols invoked | Input injected, pixels captured |
| **TB-3: Server ↔ filesystem**| `~/.ultranix-mcp/`, `/tmp` touched | Screenshots read |
| **TB-4: Server ↔ session buses**| AT-SPI2, Hyprland/IPC sockets | Window contents/input observable by bus peers | **Core assumption**: the interactive session user and the machine's physical
owner are the same person, and that person trusts the AI client they
configured. ultranix-mcp hardens the *path between* client and desktop; it does
not arbitrate whether a legitimate client's *intent* is good.

---

## 2. Threat Actors

| Actor | Capability | Motivation | In scope? |
| ----- | ---------- | ---------- | --------- |
| **Malicious / compromised MCP client**| Owns the stdio channel; issues arbitrary tool calls | Data exfiltration via screenshots/a11y tree; destructive input | Primary |
| **Prompt-injection-driven misuse**| Indirect: content the agent reads (web page, doc) steers its tool calls | Same as above, unwitting client | Primary |
| **Local unprivileged process**| Same UID or other local UID; can reach session buses, `/tmp`, procfs, and shared state files | Steal screenshots, inject input via session buses | Primary |
| **Supply-chain compromise**| Malicious crate, model file, or build-time dep | RCE inside the server process | Primary |
| **Root / kernel adversary**| Owns the box | - | Out of scope: nothing in userspace defends root |
| **Malicious compositor / distro**| Owns the display server | - | Out of scope: we *are* its client |
| **Physical attacker**| Unlocked session or cold disk | - | Partially: disk encryption and `0600` files raise the bar | ---

## 3. STRIDE Analysis per Component

### 3.1 Transport - stdio

| STRIDE | Threat | Mitigation | Residual |
| ------ | ------ | ---------- | -------- |
| Spoofing | Another local process impersonates the server to the client (or vice versa) via socket/path substitution | None at protocol level - stdio trust is inherited from process-spawn semantics | **Accepted**: spawning as the user is the boundary |
| Tampering | Man-in-the-middle on the pipe | Not possible without ptrace-level access, which already implies code execution as the user | Accepted |
| Repudiation | Client denies tool calls it issued | No durable per-call record at the transport - the stdio pipe leaves no trace | **Accepted** |
| Information disclosure | Sibling processes sniff stdio | Same-UID sniffing requires ptrace/debug perms; different UID cannot | Low |
| DoS | Client floods stdin | rmcp framing + bounded read buffers; worst case is a busy local process | Low |
| EoP | None - server runs as the invoking user; no privilege to escalate into | N/A | - |

There is no HTTP transport, no listener, and no API-key/rate-limit layer.
Remote use spawns the binary over SSH; see [HEADLESS_AUTH.md](HEADLESS_AUTH.md).

### 3.4 Tools / request pipeline

| STRIDE | Threat | Mitigation | Residual |
| ------ | ------ | ---------- | -------- |
| Spoofing | Tool call forged as "system" | No privileged tool identity; all calls equal through the pipeline | - |
| Tampering | Argument smuggling past sanitization (e.g. unicode tricks, `\n` injection into an IPC dispatch request) | Metacharacter denylist + per-tool arg validators; fixed dispatcher set, never a shell string | Medium - parser bugs are the classic failure |
| Repudiation | "The AI did it" | No durable per-call record - repudiation is not prevented | **Accepted** |
| Information disclosure | Secret-bearing tool output/error strings returned to the caller | Caller is the trusted boundary (TB-1); output is not persisted | Medium |
| DoS | Legit-looking calls at max rate starve the desktop (e.g. screenshot loop) | Capture tools carry their own latency cost; bounded read buffers | Medium |
| EoP | Compositor-IPC primitive misuse | No binaries are spawned; IPC dispatch sets are closed and exec-capable verbs are never issued | Low - residual is semantic misuse of *allowed* actions, §4.13, §6 R-2 | ### 3.5 Backends - capture

| STRIDE | Threat | Mitigation | Residual |
| ------ | ------ | ---------- | -------- |
| Info. disclosure | wlr-screencopy gives full-screen pixels to any compositor-authorized client - including captured sensitive windows | Backend preference order; captured data stays in memory | Medium - compositor policy is the real gate | ### 3.6 Backends - input

| STRIDE | Threat | Mitigation | Residual |
| ------ | ------ | ---------- | -------- |
| EoP (de facto) | wlr virtual input is session-scoped physical-equivalent: can type at `sudo` prompts, polkit dialogs, screen lockers | `zwlr_virtual_pointer_v1` + virtual-keyboard are compositor-sandboxed, session-scoped and need no root; the compositor is the gate (§4.1) | Medium-High at TB-1 |
| Tampering | Injected keystrokes reorder/drop | Protocol-level; compositor virtual input is reliable | Low | ### 3.7 Backends - observation & control

| STRIDE | Threat | Mitigation | Residual |
| ------ | ------ | ---------- | -------- |
| Info. disclosure | **AT-SPI2 a11y tree is readable by ANY process on the session bus**- window titles, text fields, sometimes values | None available at our layer; it is the designed bus trust model. Documented loudly, §4.3 | **High, inherited**|
| Info. disclosure | Hyprland IPC socket readable/abused by session peers (same class: sway's `$SWAYSOCK`; Wayfire's `$WAYFIRE_SOCKET`; GNOME's Window Calls D-Bus object) | Socket lives in `$XDG_RUNTIME_DIR` (0700); we don't weaken it. River uses the shared `wlr-toplevel` protocol only - no control socket. GNOME's rung deliberately avoids `org.gnome.Shell.Eval` (arbitrary JS); the Window Calls extension exposes a fixed window verb set | Medium |
### 3.8 Storage

| STRIDE | Threat | Mitigation | Residual |
| ------ | ------ | ---------- | -------- |
| Info. disclosure | `/tmp` screenshot residue | `mktemp` + `0600` + deterministic cleanup; `PrivateTmp=yes` under systemd recommended | Low |
| EoP | State-dir contents read by same-UID peers | `~/.ultranix-mcp/` mode `0700` | Low at rest; captures are the main artifact | ---

## 4. Linux-Specific Attack Surfaces (detailed)

### 4.1 uinput removed - no input fallback outside wlr

uinput was removed in the Wayland-only refactor: the server no longer
opens `/dev/uinput`, ships no udev rule, and has no kernel-input path.
The only input backend is the compositor-sandboxed wlr virtual pointer and
keyboard; sessions without those protocols get no input backend at all
(`ProviderUnavailable`). This removes the `/dev/uinput`
*physical-keyboard-equivalence* edge that uinput created - a same-session
uinput peer could type at `sudo` prompts and polkit dialogs with no gate.

### 4.2 Consent-dialog surfaces

Capture and input involve no desktop consent dialog, so there is no
dialog to spoof or self-approve. The current surface has **no consent
gate**: tools allowed by the runtime access-control policy execute
directly, and the only consent-equivalent boundary is that policy
(`--readonly`/`--allow-tools`/`--deny-tools`), not a per-call challenge.

### 4.3 AT-SPI2 accessibility bus - read access by design

**Risk.**On the session bus, the AT-SPI2 tree is readable by any local
application: window titles, focused element, text content, and - depending on
the toolkit - **editable field values**. This is the platform's trust model;
ultranix-mcp inherits it, it does not create it.

**Consequence.**Enabling a11y tools means accepting that *any* same-session
process can read what ultranix-mcp reads. Conversely, ultranix-mcp's a11y
reads are no more dangerous than the ambient exposure - but they make the
exposure *easy to exfiltrate through an MCP client*.

**Mitigations.**

- a11y-reading tools are individually restrictable; a paranoid deployment can
  refuse them via config.
- Document: do not run untrusted GUI apps in the same session if the a11y
  tree contents matter. (This is generic Linux advice we cannot fix.)

### 4.4 Hyprland IPC socket exposure

**Risk.**`$XDG_RUNTIME_DIR/hypr/<sig>/.socket.sock` accepts commands -
`dispatch exec`, `keyword`, window rules - from any process that can open it.
Permissions are session-user-only by default, but: containers/flatpaks with
`$XDG_RUNTIME_DIR` bind-mounted, or sloppy socket sharing, widen that.
sway's `$SWAYSOCK` (v1.2.0 `SwayWindow`) is the same exposure class - a
session-scoped, user-owned command socket; the same "never forward into
sandboxes" guidance applies. v1.4.0 adds two more members of the class:
Wayfire's `$WAYFIRE_SOCKET` (`wayfire-ipc` - a command socket in
`$XDG_RUNTIME_DIR`) and GNOME's Window Calls D-Bus object (`gnome-shell` -
session-bus exposure; it deliberately does **not**use
`org.gnome.Shell.Eval`, the arbitrary-JS primitive). River uses the shared
`wlr-toplevel` protocol only; the former `riverctl` subprocess rung has
been removed.

**Mitigations.**

- Never forward the socket into sandboxes/containers; document against it.
- Hyprland IPC is used **in-process** by `WindowProvider` and the
  cursor/monitor read helpers, constrained to a closed request set:
  `j/clients`, `j/activewindow`, `j/cursorpos`, `j/monitors`,
  `j/workspaces` plus `dispatch` restricted to `focuswindow`,
  `movewindow`, `resizewindow`, `workspace`, `movetoworkspace`.
  **`dispatch exec` and `exec-once` are never issued** - the free-form
  command string that made `hyprctl` the sharpest primitive is unreachable.
  The residual is semantic: `dispatch workspace` can still shuffle windows
  on an injected agent's behalf (§6 R-2).

### 4.5 Wayland screenshot consent UX

**Risk.**wlr-screencopy has no per-capture prompt - compositor policy decides
which clients may capture. There is no "consent per screenshot" on Hyprland
today.

**Honest position.**On the target platform, an authorized ultranix-mcp can
screenshot at will. The mitigation is *who is authorized* (TB-1), not consent
UX. Documented, not overclaimed.

### 4.6 `/tmp` screenshot leakage

**Risk.**A capture helper that writes to a predictable path lets a local UID
squat `/tmp/screenshot.png` and steal frames (CVE-classic).

**Mitigations.**

- No capture helper exists: frames are copied in-process via `wlr-screencopy`.
- The SHM pool is an anonymous, unlinked temp file; there is no path for a
  caller or a same-UID attacker to choose or pre-place.
- Frame bytes are decoded in memory and returned directly to the caller.
- systemd `PrivateTmp=yes` remains recommended as defense in depth.

### 4.8 Clipboard tools (v1.2.0) - read exposure & write exposure

**Risk.**`clipboard_get` returns whatever the session clipboard holds -
which routinely includes copied credentials, tokens, and private text -
to any caller that clears TB-1. `clipboard_set`/`clipboard_clear` can
poison or destroy the user's clipboard state (e.g. swapping a copied
address for an attacker's).

**Mitigations.**

- Text-first contract: only text MIME payloads cross the provider
  boundary; `mime: "list"` enumerates offered types without pulling
  binary blobs - image/binary data stays inside the helper process.
- `clipboard_set` payload capped at 1 MiB UTF-8; fed to the serving
  child over stdin, never argv (the payload does not appear in
  `/proc/*/cmdline` of the child).
- `clipboard_set`/`clipboard_clear` overwrite or clear the clipboard
  directly; `clipboard_get` is a read, matching the read-tools policy: the
  exposure is the ambient same-session readability of the clipboard.
- Helpers are startup-pinned absolute binaries spawned with a scrubbed
  environment and bounded execution; they are provider-internal.

**Residual.**Medium: an authorized/injected client can read clipboard
contents and exfiltrate them through its own channel - the same residual
class as `screenshot` (§6 R-2).

### 4.9 Plugin tool-macros (v1.2.0) - removed

`plugin_list`/`plugin_run`/`plugin_reload` (v1.2.0) and the v1.4.0
manifest `tool` dynamic registration were a declarative tool-macro
surface and have been **removed** from the product: the declarative
orchestration belongs in a dedicated cross-MCP orchestrator, not the
automation server. Their mitigations (manifests as data not code, strict
validation, per-step secured dispatch, read-only fresh scans under the
`0700` state root) governed a plugin store that no longer exists; the
runtime access-control policy in §4.14 and the general input-sanitization
rules still apply to the remaining tools.

### 4.10 Bounded `screen_record` output (v1.2.0) - removed

`screen_record` (v1.2.0) was a bounded disk-recording tool and has been
**removed** from the product. Its output discipline (a fresh server-owned
`rec-<ulid>` `0700` dir, hard 600-frame / 512 MiB caps, never a
caller-chosen path) governed recording dirs that no longer exist; the
general capture-output rules in §4.6 still apply to the remaining capture
tools.

### 4.11 Prompt-injection abusing `type_text` and input tools

**Scenario.**The agent reads a malicious page/doc; embedded instructions
steer it to `type_text` credentials into a phishing field, attempt a
mutating tool call (e.g. `window_control`), or
screenshot-then-describe secrets.

**Mitigations (defense in depth, partial by nature).**

- The runtime access-control policy (`--readonly`/`--allow-tools`/
  `--deny-tools`) bounds *what* calls a given role can make, but `type_text`
  and the input/window tools remain semantically powerful. **Policy ≠
  intent filter.**
- Operator-side recommendations (outside our control): run agents with
  human-in-the-loop confirmation for input tools; scope client permissions.

**Residual: HIGH.**This is the dominant real-world risk and is stated as such
in §6 R-2. No technical control at our layer distinguishes a legitimate
instruction from an injected one when both arrive over an authenticated
channel.

### 4.12 Supply chain

| Vector | Mitigation |
| ------ | ---------- |
| Malicious/vulnerable crate | `Cargo.lock` committed, `--locked` builds, `cargo audit` + `cargo deny` in CI gating release |
| Dependency confusion / typosquat | Exact-version pinning; new deps require review; prefer crates with >1 maintainer |
| Tampered ONNX model | Models are system-installed by the distro package (manifest checksum); the server reads `/usr/share/*-onnx-models/` read-only and never fetches them |
| Build-tooling compromise | Reproducible-build aspirations; CI provenance via release workflow attestation (target state) |
| rmcp/protocol-level vuln | Track upstream advisories; transport-layer fuzzing in test plan | ### 4.13 Provider primitive hardening

The pinned-binary whitelist is empty - no provider spawns a child. Each
remaining privileged primitive was audited for its sharpest reachable
capability:

- **Hyprland `dispatch exec` / `exec-once`**- a free-form command string
  executed by the compositor as the session user. Left unconstrained this
  is arbitrary code execution through the IPC socket (§4.4). **Never issued**:
  `dispatch` accepts only
  `focuswindow|movewindow|resizewindow|workspace|movetoworkspace`.
- **`busctl` / `gdbus`**- generic D-Bus clients. A call could invoke e.g.
  the systemd manager's `StartTransientUnit` with an arbitrary `ExecStart`
  - arbitrary exec again, plus unrestricted reads of any bus-exported API.
  **Never used**: AT-SPI2 and GNOME Shell IPC happen in-process via `zbus`
  against known interfaces, never through a general-purpose D-Bus CLI.
- **`wl-clipboard-rs` / `kdotool` library** -
  the clipboard speaks `ext-data-control-v1`/`wlr-data-control` in-process;
  the selection is served by a background thread in the MCP process and is
  lost when it exits (no manager gate). `kdotool` 0.3.0 is used as a
  library with CLI features disabled; only `get_active_window_info()` is
  reachable, so its KWin-scripting JavaScript is fixed inside the crate
  and arbitrary JS is never exposed to callers. Window ids from any
  backend are shape-validated before reuse.
- **`riverctl`**- removed entirely with its focused-view `close`/`move`/
  `resize` verbs. River now exposes only the shared `wlr-toplevel`
  protocol, which has no arbitrary-command primitive.
- **PATH hijacking**- no external helper is invoked by bare name and the
  pinned-binary set is empty, so there is no `PATH`-resolution surface to
  hijack.

**Residual.**Pinning denies the *exec-capable* arguments; it does
not judge intent. An injected agent can still move windows, focus attacker
chosen targets, and drive input - bounded by the runtime policy, but real
(§6 R-2).

### 4.14 Runtime policy layer (v1.3.0) - least-privilege enforcement

**Risk.**A stdio client is inside the process-spawn trust boundary and sees
the full tool catalog. A scoped-down profile for a read-only observer, or
a "no input tools" configuration for an untrusted agent, requires the
operator to configure `--readonly`/`--allow-tools`/`--deny-tools`.

**Mitigations.**

- A single **default `Role`** - resolved from the
  `--readonly` / `--allow-tools=` / `--deny-tools=` CLI flags - applies to
  every `tools/list` and `tools/call` for every stdio caller
  (`readonly` preset ∪ `allow_tools`, minus `deny_tools` - deny always
  wins). There is **no policy file and no per-key scoping**: the flags are
  the whole policy surface. `tools/list` is *filtered*, so a denied tool is
  neither advertised nor callable by name-guessing.
- The policy check runs **before**provider lookup or any side effect;
  denials return `-32018`/`-32019` with a `denial_reason`
  (`readonly_mode` / `not_in_tool_list`). No dispatch path bypasses it.
- There is no per-client credential to scope: every stdio session resolves
  through the same default role.
- **Union semantics can surprise**: under a `readonly` role, an
  `allow_tools` entry *opts a mutating tool back in* - the union is
  documented and deliberate, but an operator who expects `readonly` to be
  a hard ceiling will be surprised. Deny lists are the hard ceiling.

### 4.15 `screen_stream` rolling capture (v1.4.0) - removed

`screen_stream` (v1.4.0) was a continuous live-capture tool and has been
**removed** from the product, together with its rolling-window disk
capture and the `notify` server-initiated per-frame notification path. It
posed the same disk-fill / frame-exfiltration class as a `screenshot`
loop (R-2, R-10) but more convenient; the removal eliminates the
background-task surface entirely. The remaining capture tools write only
scratch frames unlinked after use (§4.6).

### 4.16 Plugin-exposed dynamic tools (v1.4.0) - removed

The v1.4.0 manifest `tool` section registered a plugin as a first-class
`tools/list` entry under its own name and has been **removed** with the
plugin surface (see §4.9). Its dual-policy gate, grammar/collision
validation, and same-UID state-dir write precondition governed dynamic
names that no longer exist; the runtime access-control policy (§4.14)
still applies to every remaining catalog tool.

---

## 5. Attack Trees - Top 3 Scenarios

### Scenario A: Prompt injection -> destructive/exfiltrating tool calls

```mermaid
graph TD
    A[Goal: Agent performs attacker-chosen actions] --> A1[Inject via content the agent reads]
    A --> A2[Compromise the MCP client itself]
    A1 --> A1a["Malicious web page / doc / email<br>with embedded instructions"]
    A1 --> A1b["Poisoned tool output<br>previous screenshot, a11y text"]
    A1a --> B[Agent issues tool calls]
    A1b --> B
    A2 --> B
    B --> C1["type_text into focused field<br>e.g. typed credentials, shell cmd"]
    B --> C2["mutating tool call<br>window_control, clipboard_set"]
    B --> C3["screenshot -> exfiltrate pixels<br>via client channel"]
    C1 --> D1{{"Mitigation: none semantic -<br>policy only - RESIDUAL HIGH"}}
    C2 --> D2{{"Mitigation: runtime policy bounds<br>which tools a role may call"}}
    C3 --> D3{{"Mitigation: capture is authorized<br>- RESIDUAL HIGH"}}
```

### Scenario B: Local unprivileged process -> steal data or hijack control

```mermaid
graph TD
    A[Goal: Local process gains screen data or input control] --> B2["Read artifacts directly"]
    A --> B3["Abuse shared session surfaces"]
    B2 --> B2a["/tmp screenshot -> mktemp+0600 blocks"]
    B2 --> B2b["~/.ultranix-mcp -> 0700 blocks cross-UID"]
    B2 --> B2c["same-UID read -> INHERITED, not blocked"]
    B3 --> B3a["AT-SPI2 tree read -> platform trust, HIGH"]
    B3 --> B3b["Hyprland IPC socket -> blocked cross-UID, open same-UID"]
```

### Scenario C: remote misuse

There is no remote listener or credential to compromise. A remote attacker
would first have to compromise the client-side SSH session or the MCP client
itself (TB-1); the tool pipeline then bounds what can be done.

---

## 6. Residual Risk Register

Risks we knowingly accept after mitigation. **This register is the honest
bottom line.**

| ID | Risk | Severity | Why it remains | Operator recourse |
| -- | ---- | -------- | -------------- | ----------------- |
| **R-2**| Trusted-but-injected agent abuses semantically-powerful tools (`type_text`, permitted `dispatch` set, screenshot exfil) | **High**| The runtime policy bounds *which* tools a role may call, but does not judge *intent*; distinguishing injected intent is unsolved | Human-in-the-loop confirmation in the client; scope client permissions |
| **R-7**| wlr virtual input is session-scoped physical-equivalent - it can reach privileged prompts (sudo/polkit) | Medium-High | Compositor-sandboxed, no root; the compositor and the trusted-session assumption are the gate | Trusted-session deployment only |
| **R-10**| Compositor-level screenshot is consent-free on Hyprland | Medium | wlr-screencopy has no per-capture prompt | Platform limitation; control is at TB-1 |
| **R-11**| Supply-chain compromise despite pinning/audit | Low-Medium | Audit catches *known* CVEs, not zero-day malicious releases | `cargo deny` sources; minimal dep tree; checksum-pinned models |
| **R-13**| `invoke_element` and pointer-class UI-interaction tools can activate privileged dialogs (polkit "Authenticate", `systemd-ask-password`) | Medium-High | UI-interaction tools are physical-input-equivalent - the same residual class as any input injector (R-7) | Trusted-session deployment only; prefer the compositor-scoped Wayland virtual-input backend |
| **R-15**| `clipboard_get` exfiltrates clipboard-held secrets to an authorized/injected client | Medium | Ambient same-session readability of the clipboard (consistent with `screenshot`) | Treat clipboard contents as sensitive |

### Explicitly out of scope

- Root/kernel adversaries, malicious compositor, physical access with an
  unlocked session, hardware/firmware attacks, and anything the OS's own DAC
  already permits the session user.

---

## 7. Security Invariants (testable claims)

The following MUST hold in implementation and are candidates for CI tests:

1. No tool executes a command on behalf of a caller - there is **no
   external command-execution surface** and the pinned-binary whitelist is
   empty. Every capability is in-process: Wayland protocols, Hyprland IPC
   socket, `kdotool` library, D-Bus via `zbus`/`atspi`. Capture
   (`wlr-screencopy`) and clipboard (`wl-clipboard-rs`) spawn no helper.
2. Screenshots live only in memory plus an anonymous unlinked SHM backing
   file; no capture path is created on disk.
3. `~/.ultranix-mcp/` is created `0700`; key material is never persisted by
   the server.
4. Capture tools never write to a caller-chosen path; the only file
   backing a frame is an anonymous, unlinked SHM temp file.
5. Every `tools/call` passes the runtime policy
   check **before**provider lookup or side effects; a denied tool is
   absent from that caller's `tools/list` and returns `-32018`/`-32019`
   with a `denial_reason` in the error `data`.
6. Under a `readonly` role the effective allow set never exceeds the
   observational preset ∪ `allow_tools`, and `deny_tools` always wins
   over both.

---

*Review cadence: this document is re-validated at every minor release and
after any security-relevant architecture change.*
