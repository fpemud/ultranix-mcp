# Threat Model - ultranix-mcp

**Version**: 1.4.0 - **Status**: Implemented (describes the shipped v1.4.0
system; mitigations marked *post-v1* are roadmap)
**Scope**: ultranix-mcp as deployed on its target environment - a single-user
Wayland/Hyprland desktop on CachyOS (v1.2.0 detection additionally covers
sway/Wayfire/river/KDE/GNOME sessions; v1.3.0 adds the runtime policy
layer; v1.4.0 adds the Wayfire `wayfire-ipc`, river `riverctl`, and GNOME
`gnome-shell` Window Calls window rungs,
and plugin-exposed dynamic tools), consumed by a local or SSH-tunneled MCP
client.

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
        │  wlr-screencopy   │  │  wlr virtual inp │  │  AT-SPI2, hyprctl│
        └───────────────────┘  └──────────────────┘  └──────────────────┘
                        │               │                │
                ┌───────v───────────────v────────────────v───────┐
                │        ~/.ultranix-mcp/  (storage)             │
                │  models/ - plugins/*.json                      │
                │  captures/ (screenshot/grim scratch frames)    │
                └────────────────────────────────────────────────┘
```

### Trust boundaries

| Boundary | Crosses when... | Consequence if violated |
| -------- | ------------- | ----------------------- |
| **TB-1: Client ↔ server**| stdio spawned by the MCP client | Attacker issues tool calls |
| **TB-2: Server ↔ compositor**| Wayland protocols invoked | Input injected, pixels captured |
| **TB-3: Server ↔ filesystem**| `~/.ultranix-mcp/`, `/tmp` touched | Screenshots read |
| **TB-4: Server ↔ session buses**| AT-SPI2, hyprctl socket | Window contents/input observable by bus peers | **Core assumption**: the interactive session user and the machine's physical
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
| Tampering | Argument smuggling past sanitization (e.g. unicode tricks, `\n` injection into `hyprctl dispatch`) | Metacharacter denylist + per-tool arg validators; args passed as `exec` argv, never a shell string | Medium - parser bugs are the classic failure |
| Repudiation | "The AI did it" | No durable per-call record - repudiation is not prevented | **Accepted** |
| Information disclosure | Secret-bearing tool output/error strings returned to the caller | Caller is the trusted boundary (TB-1); output is not persisted | Medium |
| DoS | Legit-looking calls at max rate starve the desktop (e.g. screenshot loop) | Capture tools carry their own latency cost; bounded read buffers | Medium |
| EoP | Provider-internal pinned-binary misuse | Provider-internal helpers resolved to absolute paths and pinned at startup; spawned only by provider code with scrubbed environments | Low - residual is semantic misuse of *allowed* args, §4.13, §6 R-2 | ### 3.5 Backends - capture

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
| Info. disclosure | hyprctl IPC socket readable/abused by session peers (same class: sway's `$SWAYSOCK` since v1.2.0; Wayfire's `$WAYFIRE_SOCKET` and GNOME's Window Calls D-Bus object since v1.4.0) | Socket lives in `$XDG_RUNTIME_DIR` (0700); we don't weaken it. `riverctl` reaches the same class through a pinned subprocess, not a socket. GNOME's rung deliberately avoids `org.gnome.Shell.Eval` (arbitrary JS); the Window Calls extension exposes a fixed window verb set | Medium |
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

### 4.4 hyprctl IPC socket exposure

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
`org.gnome.Shell.Eval`, the arbitrary-JS primitive). `riverctl` differs in
shape but not class: a pinned provider-internal subprocess rather than a
socket (§4.13).

**Mitigations.**

- Never forward the socket into sandboxes/containers; document against it.
- `hyprctl` is used by `WindowProvider` **in-process over the IPC socket**
  and constrained to a closed dispatch set: read subcommands (`clients`,
  `activewindow`, `monitors`, `workspaces`) plus `dispatch` restricted to
  `focuswindow`, `movewindow`, `resizewindow`, `workspace`,
  `movetoworkspace`. **`dispatch exec` and `exec-once` are never issued** -
  the free-form command string that made hyprctl the sharpest primitive is
  unreachable. The residual is semantic: `dispatch workspace` can still
  shuffle windows on an injected agent's behalf (§6 R-2).

### 4.5 Wayland screenshot consent UX

**Risk.**wlr-screencopy has no per-capture prompt - compositor policy decides
which clients may capture. There is no "consent per screenshot" on Hyprland
today.

**Honest position.**On the target platform, an authorized ultranix-mcp can
screenshot at will. The mitigation is *who is authorized* (TB-1), not consent
UX. Documented, not overclaimed.

### 4.6 `/tmp` screenshot leakage

**Risk.**Tools like `grim` write to a path. A predictable filename in
world-readable `/tmp` lets any local UID steal frames (CVE-classic:
`/tmp/screenshot.png` squatting).

**Mitigations.**

- `mktemp`-style unique creation, mode `0600`, under the captures root.
- TOCTOU hardening per TOOLS.md *Capture Output Writes*: capture output is
  written inside a fresh `mktemp`-dir under `~/.ultranix-mcp/captures/`
  (preferred) or `/tmp`, opened with `O_NOFOLLOW` at mode `0600` - the
  unpredictable directory plus the no-follow open closes the
  check-then-write symlink-swap race.
- Explicit `remove_file` after the tool returns; cleanup also on error paths.
- systemd `PrivateTmp=yes` recommended - makes `/tmp` per-service outright.
- Capture paths are never caller-chosen: the server supplies a path inside
  a fresh server-owned `0700` dir, so a capture tool cannot be turned into
  a dotfile-overwrite or persistence vector.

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

### 4.9 Plugin tool-macros (v1.2.0) - declarative, not code

**Risk.**`<state-root>/plugins/*.json` manifests define named macros an
agent can run by `plugin_run`. A tampered or hostile manifest could chain
semantically-powerful tools into a single call - laundering several
mutating actions behind one innocuous name.

**Mitigations.**

- Manifests are **data, not code**: a plugin is an ordered list of
  catalog-tool calls with `${param}` templating. There is no eval, no
  shell, no new binary on the path - a plugin can reach nothing that is
  not already a registered tool.
- Validation is strict: `name` `^[a-z][a-z0-9-]{0,63}$` and must not
  collide with a catalog tool name; semver-ish `version`; typed params
  (`string`/`number`/`boolean`, ≤64); 1-32 steps; `step.tool` must be a
  real catalog tool and **`plugin_*` steps are rejected**- plugins cannot
  compose into unbounded recursion.
- **Per-step secured dispatch**: each step re-enters the normal tool
  pipeline - the runtime policy check applies per step. Policy for
  `plugin_run` does **not**authorize a step the caller's role would deny;
  a step's JSON-RPC error (e.g. `-32018`/`-32019`) passes through
  annotated with `plugin`/`step`/`step_tool` so the operator sees *which*
  step was denied.
- Scanning is read-only and fresh on every call - no cached manifest can
  go stale-evil between calls; `plugin_reload` surfaces loaded-vs-skipped
  diagnostics so rejected manifests are visible, not silent.
- The manifest directory lives under the `0700` state root - writing a
  plugin requires the same-UID filesystem access that already grants
  `~/.ultranix-mcp/` access.

**Residual.**Medium: a same-UID attacker can already edit the manifest
dir, and a *valid* manifest still chains semantically-powerful tools -
bounded by per-step policy, same residual class as §6 R-2.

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
| Tampered ONNX model | SHA-256 checksum verified post-download before first load; models live in `~/.ultranix-mcp/models/` `0700`-protected |
| Build-tooling compromise | Reproducible-build aspirations; CI provenance via release workflow attestation (target state) |
| rmcp/protocol-level vuln | Track upstream advisories; transport-layer fuzzing in test plan | ### 4.13 Pinned-binary abuse and PATH hijacking

Pinning alone is not a bound on *what the binary will do with its
arguments*. Each provider-internal helper was audited for its sharpest
reachable primitive:

- **`hyprctl dispatch exec` / `exec-once`**- a free-form command string
  executed by the compositor as the session user. Left unconstrained this
  is arbitrary code execution via a helper (§4.4). **Never issued**:
  `dispatch` accepts only
  `focuswindow|movewindow|resizewindow|workspace|movetoworkspace`.
- **`busctl` / `gdbus`**- generic D-Bus clients. A call could invoke e.g.
  the systemd manager's `StartTransientUnit` with an arbitrary `ExecStart`
  - arbitrary exec again, plus unrestricted reads of any bus-exported API.
  **Never used**: AT-SPI2 and GNOME Shell IPC happen in-process via `zbus`
  against known interfaces, never through a general-purpose D-Bus CLI.
- **`wl-clipboard-rs` (in-process, manager-gated) / `kdotool`** -
  the clipboard speaks `ext-data-control-v1`/`wlr-data-control` in-process
  and registers only while a clipboard manager is running (the manager owns
  and persists the selection; without it the tools report
  `ProviderUnavailable`);
  `kdotool` is pinned at startup for the KDE window rung
  (`KdotoolWindow`), provider-internal only. Clipboard
  payloads travel over stdin (never argv), helpers run with a scrubbed
  environment and bounded execution; `kdotool` dispatches are built from
  a closed action set (`kwinscript` arbitrary-JS is unreachable) and
  window ids are shape-validated before reuse.
- **`riverctl`**(v1.4.0) - same pin-only posture for the river window
  rung (`RiverWindow`): startup-pinned absolute path, scrubbed env,
  bounded wait. `RiverWindow`'s dispatch
  layer maps to a closed verb set (`close`, relative
  `move <dir> <delta>`, `resize <axis> <delta>`); the rest of riverctl's
  surface (`spawn`, `send-layout-command`, etc.) is unreachable. At the
  tool surface, `window_control` reaches the focused view via
  `window:"focused"`/an omitted selector and the relative `dx,dy`/`dw,dh`
  params; `get_windows`/`get_active_window` still report unavailable
  (no list IPC).
- **PATH hijacking**- if pinned binaries were invoked by bare name, a
  writable directory earlier in `PATH` (or a modified environment) could
  substitute a trojaned `hyprctl`. **All pinned binaries are resolved
  to absolute paths at startup**; `PATH` is consulted once at
  resolution time and never again, so post-start hijack is impossible.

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
  (`readonly_mode` / `not_in_tool_list`). Plugin steps re-enter the same
  check - no dispatch path bypasses it.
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

### 4.16 Plugin-exposed dynamic tools (v1.4.0)

**Risk.**A manifest `tool` section registers a plugin as a first-class
`tools/list` entry under its own name - an attacker who can write
`plugins/*.json` (§4.9, R-14) could advertise an innocuous-looking tool
name that agents call directly, laundering the macro behind a
catalog-looking entry.

**Mitigations.**

- **No new code-execution surface**: an exposed call is exactly
  `plugin_run{name, params}` through `call_tool_secured` - declarative
  JSON steps, `plugin_*` recursion still rejected, per-step policy
  unchanged.
- **Dual policy gate**: the exposed tool's *own name* must pass the
  caller's role allow/deny **and**the role must allow `plugin_run`; a
  `readonly` role denies them (`-32018`), an allowlist that omits the
  name denies `-32019`, and a role denying `plugin_run` never sees them.
  They inherit `plugin_run`'s `admin` category for `--category`
  filtering.
- Names must clear the tool grammar `^[a-z][a-z0-9_]{0,63}$` and cannot
  collide with the catalog or a sibling plugin's claim - no
  shadowing/spoofing of real tools; losing claims surface in
  `plugin_reload` diagnostics.
- The write precondition is the same-UID state-dir access already covered
  by R-14.

**Residual.**Medium - same class as R-14: the *name* is new attack
surface (a convincing tool name invites calls), but every mitigation
that bounds `plugin_run` bounds the exposed alias identically.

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
    B3 --> B3b["hyprctl socket -> blocked cross-UID, open same-UID"]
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
| **R-14**| Same-UID attacker writes a hostile `plugins/*.json` manifest chaining semantically-powerful tools under one innocuous name | Medium | Requires the same-UID state-dir access; manifests are data (no code exec), `plugin_*` recursion is rejected, and every step re-enters policy - but a *valid* macro can still chain real tools | Keep `~/.ultranix-mcp/` `0700` (default); review `plugin_reload` diagnostics |
| **R-15**| `clipboard_get` exfiltrates clipboard-held secrets to an authorized/injected client | Medium | Ambient same-session readability of the clipboard (consistent with `screenshot`) | Treat clipboard contents as sensitive |
| **R-17**| Same-UID attacker publishes a `plugins/*.json` with a `tool` section whose innocent-looking name lures agents into calling the macro directly (v1.4.0) | Medium | Same precondition and bounds as R-14 - the exposed name is policy-gateable like any tool (deny it or `plugin_run` to block the whole class), adds no code-exec surface, and every step still re-enters policy | Review `plugin_reload` diagnostics for unexpected `tool` claims; deny-list suspicious exposed names; keep `~/.ultranix-mcp/` `0700` | ### Explicitly out of scope

- Root/kernel adversaries, malicious compositor, physical access with an
  unlocked session, hardware/firmware attacks, and anything the OS's own DAC
  already permits the session user.

---

## 7. Security Invariants (testable claims)

The following MUST hold in implementation and are candidates for CI tests:

1. No tool executes a command on behalf of a caller - there is **no
   external command-execution surface**. Provider-internal helpers
   (`kdotool`, `riverctl`, `grim`, `slurp`,
   `hyprctl`) are resolved to absolute paths at startup and pinned;
   only provider code spawns them, with scrubbed environments and
   bounded execution. The clipboard is fully in-process
   (`wl-clipboard-rs`) - no helper binary and no extra spawn at all.
2. Temp screenshot files are created inside a fresh `mktemp`-dir
   (`~/.ultranix-mcp/captures/` preferred, `/tmp` fallback), opened
   `O_NOFOLLOW` at mode `0600`, and unlinked after use (including error
   paths).
3. `~/.ultranix-mcp/` is created `0700`; key material is never persisted by
   the server.
4. `plugin_run` never escapes the security pipeline: manifests are
   declarative JSON (no code execution), `plugin_*` steps are rejected at
   validation, and every step re-enters dispatch under the runtime
   policy. The same holds for
   plugin-exposed tools (v1.4.0): calling one is `plugin_run` under a
   different name, and policy must pass for *both* the tool's own name
   and `plugin_run`.
5. Capture tools write only beneath a fresh server-owned `0700` scratch
   dir under the captures root (or `/tmp` fallback), opened `O_NOFOLLOW`
   at `0600`, and unlinked after use - no caller-chosen path is ever
   written.
6. Every `tools/call` - including plugin steps - passes the runtime policy
   check **before**provider lookup or side effects; a denied tool is
   absent from that caller's `tools/list` and returns `-32018`/`-32019`
   with a `denial_reason` in the error `data`.
7. Under a `readonly` role the effective allow set never exceeds the
   observational preset ∪ `allow_tools`, and `deny_tools` always wins
   over both.

---

*Review cadence: this document is re-validated at every minor release and
after any security-relevant architecture change.*
