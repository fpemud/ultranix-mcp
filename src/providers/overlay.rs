//! On-screen highlight overlay via `zwlr_layer_shell_v1`
//! (wlr-layer-shell-unstable-v1) - in-process, no external binaries.
//!
//! Connects to `$WAYLAND_DISPLAY`, binds `wl_compositor` + `wl_shm` + the
//! layer shell, and draws a short-lived translucent rectangle on the
//! `overlay` layer. The surface gets an **empty input region**so clicks
//! pass straight through - the highlight is purely visual feedback and
//! never affects capture or input.
//!
//! Stateless like [`wlr_capture`](crate::providers::wlr_capture): every
//! `highlight` call opens a short-lived Wayland connection, which keeps
//! the provider `Send + Sync` without holding protocol objects across
//! awaits.

use std::fs::File;
use std::io::Write;
use std::os::fd::{AsFd, AsRawFd};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use async_trait::async_trait;
use wayland_client::protocol::{
    wl_buffer::WlBuffer, wl_compositor::WlCompositor, wl_output, wl_pointer, wl_region::WlRegion,
    wl_registry, wl_seat, wl_shm, wl_shm_pool::WlShmPool, wl_surface::WlSurface,
};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{self, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self, ZwlrLayerSurfaceV1},
};

use crate::control::ControlState;
use crate::traits::{Banner, OverlayProvider, Rect};

/// In-process wlr-layer-shell highlight backend.
///
/// Construction only probes: `WAYLAND_DISPLAY` must resolve and the
/// compositor must advertise `zwlr_layer_shell_v1`, `wl_compositor` and
/// `wl_shm`.
pub struct Overlay {
    _private: (),
}

impl Overlay {
    /// Probe the session for layer-shell support. Returns `None` on
    /// headless sessions and on compositors without
    /// `zwlr_layer_shell_v1` - `screen_highlight` then reports
    /// `ProviderUnavailable` rather than silently no-oping.
    pub fn new() -> Option<Self> {
        std::env::var_os("WAYLAND_DISPLAY")?;
        probe().ok()?;
        Some(Self { _private: () })
    }
}

/// Per-connection protocol state. Created fresh for every highlight/probe
/// so all dispatch happens synchronously inside one `EventQueue`.
#[derive(Default)]
struct State {
    compositor: Option<WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    layer_shell: Option<ZwlrLayerShellV1>,
    outputs: Vec<wl_output::WlOutput>,
    output_info: Vec<OutputInfo>,

    // ---- layer surface state ----
    configured: bool,
    closed: bool,

    // ---- interactive STOP banner: seat + pointer ----
    seat: Option<wl_seat::WlSeat>,
    pointer: Option<wl_pointer::WlPointer>,
    /// Pointer position in surface-local logical coordinates.
    ptr_x: f64,
    ptr_y: f64,
    /// Set by the pointer handler when the STOP / RESUME button region is
    /// clicked; the loop routes it to STOP or RESUME by `ctl.is_stopped()`.
    button_clicked: bool,
    /// Surface-local hit rect of the STOP / RESUME button.
    button_rect: Option<(i32, i32, i32, i32)>,
}

#[derive(Clone, Default)]
struct OutputInfo {
    x: i32,
    y: i32,
    /// Current-mode pixel size; divided by `scale` for logical units.
    width: i32,
    height: i32,
    scale: i32,
}

// ---------------------------------------------------------------------------
// Dispatch impls
// ---------------------------------------------------------------------------

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_compositor" => {
                    state.compositor = Some(registry.bind(name, version.min(4), qh, ()));
                }
                "wl_shm" => {
                    state.shm = Some(registry.bind(name, version.min(1), qh, ()));
                }
                "zwlr_layer_shell_v1" => {
                    // v4 covers everything used (shell destroy is since
                    // v3, keyboard-interactivity enum since v4).
                    state.layer_shell = Some(registry.bind(name, version.min(4), qh, ()));
                }
                "wl_output" => {
                    let idx = state.output_info.len();
                    let out: wl_output::WlOutput = registry.bind(name, version.min(4), qh, idx);
                    state.outputs.push(out);
                    state.output_info.push(OutputInfo {
                        scale: 1,
                        ..OutputInfo::default()
                    });
                }
                "wl_seat" => {
                    // v7 covers every capability event used (pointer).
                    state.seat = Some(registry.bind(name, version.min(7), qh, ()));
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<wl_output::WlOutput, usize> for State {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(info) = state.output_info.get_mut(*idx) else {
            return;
        };
        match event {
            wl_output::Event::Geometry { x, y, .. } => {
                info.x = x;
                info.y = y;
            }
            wl_output::Event::Mode {
                flags,
                width,
                height,
                ..
            } => {
                let current = flags
                    .into_result()
                    .map(|f| f.contains(wl_output::Mode::Current))
                    .unwrap_or(false);
                if current || info.width == 0 {
                    info.width = width;
                    info.height = height;
                }
            }
            wl_output::Event::Scale { factor } => info.scale = factor,
            _ => {}
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, ()> for State {
    fn event(
        state: &mut Self,
        layer_surface: &ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            // `configure` MUST be acked before the next commit or the
            // compositor kills the client (wlr-layer-shell error
            // invalid_surface_state). The size it dictates is advisory
            // for our fixed-geometry use - we keep our own.
            zwlr_layer_surface_v1::Event::Configure { serial, .. } => {
                layer_surface.ack_configure(serial);
                state.configured = true;
            }
            zwlr_layer_surface_v1::Event::Closed => state.closed = true,
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities { capabilities } = event {
            let caps = capabilities
                .into_result()
                .unwrap_or(wl_seat::Capability::empty());
            if caps.contains(wl_seat::Capability::Pointer) && state.pointer.is_none() {
                state.pointer = Some(seat.get_pointer(qh, ()));
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter {
                surface_x, surface_y, ..
            } => {
                state.ptr_x = surface_x;
                state.ptr_y = surface_y;
            }
            wl_pointer::Event::Motion {
                surface_x, surface_y, ..
            } => {
                state.ptr_x = surface_x;
                state.ptr_y = surface_y;
            }
            wl_pointer::Event::Button { state: btn, .. } => {
                if matches!(btn.into_result(), Ok(wl_pointer::ButtonState::Pressed)) {
                    let (x, y) = (state.ptr_x.round() as i32, state.ptr_y.round() as i32);
                    if state
                        .button_rect
                        .is_some_and(|r| in_rect(x, y, r))
                    {
                        state.button_clicked = true;
                    }
                }
            }
            _ => {}
        }
    }
}

// Event-emitting interfaces get explicit swallow-everything impls -
// `delegate_noop!` is not safe on objects that can receive events
// (wl_shm `format`, wl_surface `enter`/`leave`, wl_buffer `release`).
impl Dispatch<wl_shm::WlShm, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_shm::WlShm,
        _: wl_shm::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSurface, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlSurface,
        _: wayland_client::protocol::wl_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlBuffer, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlBuffer,
        _: wayland_client::protocol::wl_buffer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

// Event-free interfaces only: compositor, region, shm pool, and the
// layer-shell manager itself emit nothing.
delegate_noop!(State: WlCompositor);
delegate_noop!(State: WlRegion);
delegate_noop!(State: WlShmPool);
delegate_noop!(State: ZwlrLayerShellV1);

// ---------------------------------------------------------------------------
// Blocking protocol plumbing
// ---------------------------------------------------------------------------

/// Connect and perform the initial registry roundtrip.
fn connect() -> Result<(wayland_client::EventQueue<State>, State)> {
    let conn = Connection::connect_to_env().context("connect to WAYLAND_DISPLAY")?;
    let mut queue = conn.new_event_queue();
    let qh = queue.handle();
    let mut state = State::default();
    conn.display().get_registry(&qh, ());
    queue.roundtrip(&mut state).context("registry roundtrip")?;
    Ok((queue, state))
}

/// `new()` probe: globals only, no surface.
fn probe() -> Result<()> {
    let (_queue, state) = connect()?;
    if state.compositor.is_none() {
        bail!("wl_compositor not advertised");
    }
    if state.shm.is_none() {
        bail!("wl_shm not advertised");
    }
    if state.layer_shell.is_none() {
        bail!("zwlr_layer_shell_v1 not advertised");
    }
    Ok(())
}

/// Pick the `wl_output` whose logical rect contains `rect`'s centre and
/// return it with the top-left margin relative to that output. Falls
/// back to `None` (the compositor chooses) with the raw coordinates when
/// no output geometry matches - e.g. a compositor that never reports it.
fn pick_output(state: &State, rect: &Rect) -> (Option<wl_output::WlOutput>, i32, i32) {
    match pick_output_idx(&state.output_info, rect) {
        Some((i, mx, my)) => (Some(state.outputs[i].clone()), mx, my),
        None => (None, rect.x.max(0), rect.y.max(0)),
    }
}

/// Pure core of [`pick_output`]: index into `infos` of the output whose
/// logical rect (pixel size ÷ scale) contains `rect`'s centre, plus the
/// clamped top-left margin. `None` when no output matches.
fn pick_output_idx(infos: &[OutputInfo], rect: &Rect) -> Option<(usize, i32, i32)> {
    let cx = rect.x + rect.w / 2;
    let cy = rect.y + rect.h / 2;
    for (i, info) in infos.iter().enumerate() {
        let scale = info.scale.max(1);
        let w = info.width / scale;
        let h = info.height / scale;
        if w <= 0 || h <= 0 {
            continue;
        }
        if cx >= info.x && cx < info.x + w && cy >= info.y && cy < info.y + h {
            return Some((i, (rect.x - info.x).max(0), (rect.y - info.y).max(0)));
        }
    }
    None
}

/// Fill `buf` (w*h*4 bytes) with a translucent fill + opaque border in
/// premultiplied ARGB8888 - `wl_shm::Format::Argb8888` is mandatory in
/// every compositor and the byte order is little-endian 0xAARRGGBB.
fn paint_highlight(buf: &mut [u8], w: u32, h: u32) {
    /// rgba 0x3399ff66 - accent blue at ~40 % alpha.
    const FILL: (u8, u8, u8, u8) = (0x33, 0x99, 0xFF, 0x66);
    /// Same hue, fully opaque, for the edge.
    const EDGE: (u8, u8, u8, u8) = (0x33, 0x99, 0xFF, 0xFF);
    let fill = premul_argb(FILL).to_le_bytes();
    let edge = premul_argb(EDGE).to_le_bytes();
    // ~6 % of the short side as border, 1-6 px, never more than half
    // the rect (a 1×1 highlight is a solid edge pixel).
    let border = (w.min(h) / 16).clamp(1, 6).min(w.min(h).div_ceil(2));
    for y in 0..h {
        for x in 0..w {
            let px = if x < border || y < border || x >= w - border || y >= h - border {
                edge
            } else {
                fill
            };
            let i = ((y * w + x) * 4) as usize;
            buf[i..i + 4].copy_from_slice(&px);
        }
    }
}

/// (r, g, b, a) -> premultiplied `0xAARRGGBB` (wl_shm ARGB8888 requires
/// premultiplied alpha).
fn premul_argb((r, g, b, a): (u8, u8, u8, u8)) -> u32 {
    let p = |c: u8| (u32::from(c) * u32::from(a) + 127) / 255;
    (u32::from(a) << 24) | (p(r) << 16) | (p(g) << 8) | p(b)
}

/// Is pixel `(x, y)` inside a `w`×`h` rounded rectangle of corner
/// radius `r` (top-left origin, inclusive edges)?
fn in_rounded(x: i32, y: i32, w: i32, h: i32, r: i32) -> bool {
    let r = r.max(1).min(w.min(h) / 2);
    let cx = x.clamp(r, w - 1 - r);
    let cy = y.clamp(r, h - 1 - r);
    let dx = x - cx;
    let dy = y - cy;
    dx * dx + dy * dy <= r * r
}

/// Is `(x, y)` inside `(rx, ry, rw, rh)` (top-left origin, inclusive)?
fn in_rect(x: i32, y: i32, r: (i32, i32, i32, i32)) -> bool {
    let (rx, ry, rw, rh) = r;
    x >= rx && x < rx + rw && y >= ry && y < ry + rh
}

/// Fill `buf` (w*h*4) with a translucent rounded pill (`bg`) and the
/// centred `text` glyphs in `fg`. `bg`/`fg` are premultiplied ARGB.
fn paint_banner(buf: &mut [u8], w: u32, h: u32, text: &str, scale: i32, bg: u32, fg: u32) {
    let (wi, hi) = (w as i32, h as i32);
    let radius = 4 * scale;
    for y in 0..hi {
        for x in 0..wi {
            if !in_rounded(x, y, wi, hi, radius) {
                continue;
            }
            let i = ((y as u32 * w + x as u32) * 4) as usize;
            buf[i..i + 4].copy_from_slice(&bg.to_le_bytes());
        }
    }
    let tw = crate::providers::font5x7::text_width(text) * scale;
    let ox = (wi - tw) / 2;
    let oy = (hi - crate::providers::font5x7::CELL_H * scale) / 2;
    crate::providers::font5x7::paint_text(buf, w, h, text, ox, oy, scale, fg);
}

/// Fill `buf` (w*h*4) with the interactive STOP banner: a translucent
/// rounded pill (`bg`), the label glyphs in `fg`, and a rounded button at
/// `btn_rect` (`(x, y, w, h)`) in `btn_bg` with its label centred in
/// `btn_fg`. `scale` sizes every glyph. `bg`/`fg`/`btn_bg`/`btn_fg` are
/// premultiplied ARGB.
#[allow(clippy::too_many_arguments)]
fn paint_stop_banner(
    buf: &mut [u8],
    w: u32,
    h: u32,
    text: &str,
    btn: &str,
    scale: i32,
    bg: u32,
    fg: u32,
    btn_bg: u32,
    btn_fg: u32,
    btn_rect: (i32, i32, i32, i32),
) {
    let (wi, hi) = (w as i32, h as i32);
    let radius = 4 * scale;
    for y in 0..hi {
        for x in 0..wi {
            if !in_rounded(x, y, wi, hi, radius) {
                continue;
            }
            let i = ((y as u32 * w + x as u32) * 4) as usize;
            buf[i..i + 4].copy_from_slice(&bg.to_le_bytes());
        }
    }
    let (bx, by, bw, bh) = btn_rect;
    // Centre the label in the region left of the button so a long label
    // never overlaps the button (banner strip layout: label | button).
    let tw = crate::providers::font5x7::text_width(text) * scale;
    let ox = ((bx - tw) / 2).max(0);
    let oy = (hi - crate::providers::font5x7::CELL_H * scale) / 2;
    crate::providers::font5x7::paint_text(buf, w, h, text, ox, oy, scale, fg);

    for y in by..by + bh {
        for x in bx..bx + bw {
            if !in_rounded(x - bx, y - by, bw, bh, radius) {
                continue;
            }
            let i = ((y as u32 * w + x as u32) * 4) as usize;
            buf[i..i + 4].copy_from_slice(&btn_bg.to_le_bytes());
        }
    }
    let bt = crate::providers::font5x7::text_width(btn) * scale;
    let box_ = bx + (bw - bt) / 2;
    let boy = by + (bh - crate::providers::font5x7::CELL_H * scale) / 2;
    crate::providers::font5x7::paint_text(buf, w, h, btn, box_, boy, scale, btn_fg);
}

/// SHM buffer holding painted pixels (`paint` fills the w*h*4 region).
fn make_buffer(
    shm: &wl_shm::WlShm,
    w: u32,
    h: u32,
    qh: &QueueHandle<State>,
    paint: &dyn Fn(&mut [u8], u32, u32),
) -> Result<(File, WlShmPool, WlBuffer)> {
    let stride = w * 4;
    let size = u64::from(stride) * u64::from(h);
    let mut file = tempfile::tempfile().context("create shm pool file")?;
    file.set_len(size).context("size shm pool file")?;
    let mut pixels = vec![0u8; size as usize];
    paint(&mut pixels, w, h);
    file.write_all(&pixels).context("paint shm pool")?;
    let pool = shm.create_pool(file.as_fd(), size as i32, qh, ());
    let buffer = pool.create_buffer(
        0,
        w as i32,
        h as i32,
        stride as i32,
        wl_shm::Format::Argb8888,
        qh,
        (),
    );
    Ok((file, pool, buffer))
}

/// Create a top-left-anchored overlay layer surface of `w`×`h` logical
/// pixels at output-relative margin `(mx, my)`, and wait for the
/// compositor's first `configure`. Returns the surface, layer surface and
/// input region (teardown order: buffer, layer_surface, surface, region).
///
/// `interactive` selects the input region: `false` (highlight / text
/// banner) gives an empty region so clicks pass straight through;
/// `true` (the STOP banner) makes the whole surface swallow pointer
/// input - clicks on the surface never reach the app underneath, which is
/// how the human's pointer is isolated while the AI works. Keyboard
/// interactivity stays `None` either way: grabbing the keyboard would also
/// swallow the AI's virtual-keyboard events (wlroots routes real and
/// virtual input identically), so the human's keyboard is never grabbed.
#[allow(clippy::too_many_arguments)]
fn create_layer_surface(
    compositor: &WlCompositor,
    layer_shell: &ZwlrLayerShellV1,
    queue: &mut wayland_client::EventQueue<State>,
    state: &mut State,
    output: Option<&wl_output::WlOutput>,
    mx: i32,
    my: i32,
    w: u32,
    h: u32,
    name: &str,
    interactive: bool,
) -> Result<(WlSurface, ZwlrLayerSurfaceV1, WlRegion)> {
    let qh = queue.handle();
    let surface = compositor.create_surface(&qh, ());
    // Interactive banners swallow pointer input across the whole surface;
    // everything else is click-through (empty input region).
    let region = compositor.create_region(&qh, ());
    if interactive {
        region.add(0, 0, w as i32, h as i32);
    }
    surface.set_input_region(Some(&region));

    let layer_surface = layer_shell.get_layer_surface(
        &surface,
        output,
        zwlr_layer_shell_v1::Layer::Overlay,
        name.to_string(),
        &qh,
        (),
    );
    layer_surface
        .set_anchor(zwlr_layer_surface_v1::Anchor::Top | zwlr_layer_surface_v1::Anchor::Left);
    layer_surface.set_margin(my, 0, 0, mx);
    layer_surface.set_size(w, h);
    layer_surface.set_exclusive_zone(-1);
    layer_surface.set_keyboard_interactivity(zwlr_layer_surface_v1::KeyboardInteractivity::None);
    // Initial commit: the compositor must answer with `configure` before
    // the surface may attach a buffer.
    surface.commit();

    let configure_deadline = Instant::now() + Duration::from_secs(5);
    while !(state.configured || state.closed) && Instant::now() < configure_deadline {
        queue
            .roundtrip(state)
            .context("layer-surface configure")?;
    }
    Ok((surface, layer_surface, region))
}

/// Hold a committed layer surface visible for `duration_ms`, then
/// return the surfaces for the caller to destroy in order. Polls the
/// socket so the wait wakes early on `closed`.
fn hold_visible(
    surface: &WlSurface,
    buffer: &WlBuffer,
    queue: &mut wayland_client::EventQueue<State>,
    state: &mut State,
    w: u32,
    h: u32,
    duration_ms: u64,
) -> Result<()> {
    surface.attach(Some(buffer), 0, 0);
    surface.damage(0, 0, w as i32, h as i32);
    surface.commit();
    queue.flush().context("flush overlay commit")?;

    let show_until = Instant::now() + Duration::from_millis(duration_ms);
    while !state.closed {
        let remaining = show_until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        queue
            .dispatch_pending(state)
            .context("dispatch pending overlay events")?;
        if state.closed {
            break;
        }
        let Some(guard) = queue.prepare_read() else {
            // Events already queued - loop dispatches them above.
            continue;
        };
        let fd = guard.connection_fd();
        let mut pfd = libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let timeout = remaining.as_millis().clamp(1, i32::MAX as u128) as i32;
        // SAFETY: `pfd` is a live stack struct and the fd borrows from
        // the connection, which outlives this poll.
        let n = unsafe { libc::poll(&mut pfd, 1, timeout) };
        if n > 0 && pfd.revents & libc::POLLIN != 0 {
            guard.read().context("read wayland events")?;
        } else if n > 0 && pfd.revents & (libc::POLLERR | libc::POLLHUP) != 0 {
            bail!("wayland socket closed mid-overlay");
        }
        // n == 0 -> this poll slice timed out; the loop head re-checks
        // the deadline. Dropping the guard cancels the read prep.
    }
    Ok(())
}

/// Full synchronous highlight. Must run off the async executor
/// (`spawn_blocking`) since it performs blocking roundtrips and a
/// timed event-loop wait.
fn highlight_blocking(rect: Rect, duration_ms: u64) -> Result<()> {
    let (mut queue, mut state) = connect()?;
    let compositor = state
        .compositor
        .clone()
        .ok_or_else(|| anyhow!("wl_compositor unavailable"))?;
    let layer_shell = state
        .layer_shell
        .clone()
        .ok_or_else(|| anyhow!("zwlr_layer_shell_v1 unavailable"))?;
    let shm = state
        .shm
        .clone()
        .ok_or_else(|| anyhow!("wl_shm unavailable"))?;

    // Second roundtrip: wl_output geometry arrives after the binds above.
    queue
        .roundtrip(&mut state)
        .context("output geometry roundtrip")?;

    let (output, mx, my) = pick_output(&state, &rect);
    // Defense in depth: the tool layer caps w/h at 16384; without it a
    // caller could force a w*h*4-byte SHM allocation (stride also
    // overflows u32 above w > 2³⁰).
    let w = rect.w.clamp(1, 16_384) as u32;
    let h = rect.h.clamp(1, 16_384) as u32;
    let (surface, layer_surface, region) = create_layer_surface(
        &compositor,
        &layer_shell,
        &mut queue,
        &mut state,
        output.as_ref(),
        mx,
        my,
        w,
        h,
        "ultranix-highlight",
        false,
    )?;
    if state.closed {
        // Compositor dismissed the surface before first configure -
        // clean exit per the tool contract.
        return Ok(());
    }
    if !state.configured {
        bail!("layer surface timed out waiting for configure");
    }

    let qh = queue.handle();
    let (_file, _pool, buffer) = make_buffer(&shm, w, h, &qh, &|buf, w, h| {
        paint_highlight(buf, w, h)
    })?;
    hold_visible(&surface, &buffer, &mut queue, &mut state, w, h, duration_ms)?;

    // Orderly teardown; dropping the connection reaps anything left.
    buffer.destroy();
    layer_surface.destroy();
    surface.destroy();
    region.destroy();
    if layer_shell.version() >= 3 {
        layer_shell.destroy();
    }
    Ok(())
}

/// Full synchronous text banner. Must run off the async executor
/// (`spawn_blocking`) since it performs blocking roundtrips and a
/// timed event-loop wait.
fn banner_blocking(banner: &Banner) -> Result<()> {
    let (mut queue, mut state) = connect()?;
    let compositor = state
        .compositor
        .clone()
        .ok_or_else(|| anyhow!("wl_compositor unavailable"))?;
    let layer_shell = state
        .layer_shell
        .clone()
        .ok_or_else(|| anyhow!("zwlr_layer_shell_v1 unavailable"))?;
    let shm = state
        .shm
        .clone()
        .ok_or_else(|| anyhow!("wl_shm unavailable"))?;

    // Second roundtrip: wl_output geometry arrives after the binds above.
    queue
        .roundtrip(&mut state)
        .context("output geometry roundtrip")?;

    let scale = banner.scale.clamp(1, 8) as i32;
    let text_w = crate::providers::font5x7::text_width(&banner.text) * scale;
    let pad_x = 10 * scale;
    let pad_y = 8 * scale;
    let w = (text_w + 2 * pad_x).clamp(1, 16_384);
    let h = (crate::providers::font5x7::CELL_H * scale + 2 * pad_y).clamp(1, 16_384);

    let (output, mx, my) = match (banner.x, banner.y) {
        (Some(x), Some(y)) => {
            let rect = Rect { x, y, w, h };
            pick_output(&state, &rect)
        }
        // No position: top-centre of the first output (8 px down).
        _ => match state.output_info.first() {
            Some(info) if !state.outputs.is_empty() => {
                let os = info.scale.max(1);
                let ow = info.width / os;
                let mx = ((ow - w) / 2).max(0);
                (Some(state.outputs[0].clone()), mx, 8 * scale)
            }
            _ => (None, 0, 8 * scale),
        },
    };

    let (surface, layer_surface, region) = create_layer_surface(
        &compositor,
        &layer_shell,
        &mut queue,
        &mut state,
        output.as_ref(),
        mx,
        my,
        w as u32,
        h as u32,
        "ultranix-banner",
        false,
    )?;
    if state.closed {
        return Ok(());
    }
    if !state.configured {
        bail!("layer surface timed out waiting for configure");
    }

    let bg = premul_argb(banner.bg);
    let fg = premul_argb(banner.fg);
    let text = banner.text.clone();
    let qh = queue.handle();
    let (_file, _pool, buffer) =
        make_buffer(&shm, w as u32, h as u32, &qh, &move |buf, w, h| {
            paint_banner(buf, w, h, &text, scale, bg, fg)
        })?;
    hold_visible(
        &surface,
        &buffer,
        &mut queue,
        &mut state,
        w as u32,
        h as u32,
        banner.duration_ms,
    )?;

    buffer.destroy();
    layer_surface.destroy();
    surface.destroy();
    region.destroy();
    if layer_shell.version() >= 3 {
        layer_shell.destroy();
    }
    Ok(())
}

/// Full synchronous interactive STOP banner. Must run off the async
/// executor (`spawn_blocking`): it performs blocking roundtrips and a
/// timed event-loop wait. Loops until control ends (`control stop`, the
/// idle timeout) or the surface is dismissed; the human STOP / RESUME
/// clicks are routed through `ctl`.
fn stop_banner_blocking(ctl: Arc<ControlState>) -> Result<()> {
    let (mut queue, mut state) = connect()?;
    let compositor = state
        .compositor
        .clone()
        .ok_or_else(|| anyhow!("wl_compositor unavailable"))?;
    let layer_shell = state
        .layer_shell
        .clone()
        .ok_or_else(|| anyhow!("zwlr_layer_shell_v1 unavailable"))?;
    let shm = state
        .shm
        .clone()
        .ok_or_else(|| anyhow!("wl_shm unavailable"))?;

    // Roundtrips: seat capabilities -> pointer bind, then output geometry.
    queue
        .roundtrip(&mut state)
        .context("seat capabilities roundtrip")?;
    queue
        .roundtrip(&mut state)
        .context("output geometry roundtrip")?;

    let grab = ctl.is_grab();
    let scale = 2i32;
    let label = if grab {
        "AI IS CONTROLLING - HUMAN INPUT LOCKED"
    } else {
        "AI IS CONTROLLING THIS COMPUTER"
    };

    let pad_x = 12 * scale;
    let pad_y = 8 * scale;
    let btn_pad = 8 * scale;
    let gap = 10 * scale;
    let label_w = crate::providers::font5x7::text_width(label) * scale;
    // The same button renders STOP while armed and RESUME while stopped;
    // size it for the wider label so neither overflows.
    let btn_label_w = crate::providers::font5x7::text_width("STOP")
        .max(crate::providers::font5x7::text_width("RESUME"));
    let btn_w = btn_label_w * scale + 2 * btn_pad;
    let btn_h = crate::providers::font5x7::CELL_H * scale;

    let (w, h, mx, my, output) = if grab {
        // Freeze mode: the banner covers the whole first output, so its
        // input region swallows pointer input everywhere (the AI's virtual
        // pointer too - documented in docs/TOOLS.md).
        let info = state.output_info.first().cloned().unwrap_or_default();
        let os = info.scale.max(1);
        let ow = (info.width / os).max(1);
        let oh = (info.height / os).max(1);
        (ow, oh, 0, 0, state.outputs.first().cloned())
    } else {
        let w = pad_x * 2 + label_w + gap + btn_w;
        let h = btn_h + 2 * pad_y;
        let (out, mx, my) = match state.output_info.first().cloned() {
            Some(info) if !state.outputs.is_empty() => {
                let os = info.scale.max(1);
                let ow = info.width / os;
                let mx = ((ow - w) / 2).max(0);
                (Some(state.outputs[0].clone()), mx, 8 * scale)
            }
            _ => (None, 0, 8 * scale),
        };
        (w, h, mx, my, out)
    };

    let (surface, layer_surface, region) = create_layer_surface(
        &compositor,
        &layer_shell,
        &mut queue,
        &mut state,
        output.as_ref(),
        mx,
        my,
        w as u32,
        h as u32,
        "ultranix-stop",
        true,
    )?;
    if state.closed {
        return Ok(());
    }
    if !state.configured {
        bail!("layer surface timed out waiting for configure");
    }

    let btn_x = if grab {
        (w - btn_w - pad_x).max(0)
    } else {
        pad_x + label_w + gap
    };
    let btn_rect = (btn_x, pad_y, btn_w, btn_h);
    state.button_rect = Some(btn_rect);

    let qh = queue.handle();
    let mut current: Option<(File, WlShmPool, WlBuffer)> = None;
    let mut rendered_stopped: Option<bool> = None;

    loop {
        let stopped = ctl.is_stopped();
        // Control ended cleanly (and no stop pending) -> exit.
        if !ctl.is_active() && !stopped {
            break;
        }
        // Control active but idle for too long -> fade the indicator out.
        if ctl.is_active() && !stopped && ctl.idle_expired() {
            ctl.deactivate();
            break;
        }
        // Re-render only when the stopped/armed state actually changed.
        if rendered_stopped != Some(stopped) {
            let (text, btn) = if stopped {
                ("STOPPED BY YOU", "RESUME")
            } else {
                (label, "STOP")
            };
            let (bg, fg, bbg, bfg) = if stopped {
                (
                    premul_argb((0x3a, 0x10, 0x10, 0xdd)),
                    premul_argb((0xff, 0xd7, 0xd7, 0xff)),
                    premul_argb((0x2e, 0xa0, 0x43, 0xff)),
                    premul_argb((0xff, 0xff, 0xff, 0xff)),
                )
            } else {
                (
                    premul_argb((0x1a, 0x1a, 0x22, 0xcc)),
                    premul_argb((0xee, 0xf2, 0xff, 0xff)),
                    premul_argb((0xd9, 0x3b, 0x3b, 0xff)),
                    premul_argb((0xff, 0xff, 0xff, 0xff)),
                )
            };
            let (file, pool, buffer) = make_buffer(&shm, w as u32, h as u32, &qh, &move |buf, w, h| {
                paint_stop_banner(buf, w, h, text, btn, scale, bg, fg, bbg, bfg, btn_rect);
            })?;
            surface.attach(Some(&buffer), 0, 0);
            surface.damage(0, 0, w, h);
            surface.commit();
            queue.flush().context("flush stop banner")?;
            if let Some((_, _, old)) = current.take() {
                old.destroy();
            }
            current = Some((file, pool, buffer));
            rendered_stopped = Some(stopped);
        }

        queue
            .dispatch_pending(&mut state)
            .context("dispatch stop banner events")?;
        if state.closed {
            break;
        }
        if state.button_clicked {
            // Route by the *current* armed/stopped state: the same button
            // is STOP while armed, RESUME while stopped.
            if ctl.is_stopped() {
                ctl.resume();
            } else {
                ctl.engage_stop();
            }
            state.button_clicked = false;
        }

        // Short poll so the loop stays responsive to clicks and to the
        // idle/control-end conditions checked at the top.
        let Some(guard) = queue.prepare_read() else {
            continue;
        };
        let fd = guard.connection_fd();
        let mut pfd = libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `pfd` is a live stack struct and the fd borrows from the
        // connection, which outlives this poll.
        let n = unsafe { libc::poll(&mut pfd, 1, 100) };
        if n > 0 && pfd.revents & libc::POLLIN != 0 {
            guard.read().context("read wayland events")?;
        } else if n > 0 && pfd.revents & (libc::POLLERR | libc::POLLHUP) != 0 {
            bail!("wayland socket closed mid-stop-banner");
        }
    }

    if let Some((_, _, buffer)) = current.take() {
        buffer.destroy();
    }
    layer_surface.destroy();
    surface.destroy();
    region.destroy();
    if layer_shell.version() >= 3 {
        layer_shell.destroy();
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// OverlayProvider
// ---------------------------------------------------------------------------

#[async_trait]
impl OverlayProvider for Overlay {
    async fn highlight(&self, rect: Rect, duration_ms: u64) -> Result<()> {
        tokio::task::spawn_blocking(move || highlight_blocking(rect, duration_ms))
            .await
            .context("layer-shell overlay task")?
    }

    async fn banner(&self, banner: Banner) -> Result<()> {
        tokio::task::spawn_blocking(move || banner_blocking(&banner))
            .await
            .context("layer-shell banner task")?
    }

    async fn stop_banner(&self, ctl: Arc<ControlState>) -> Result<()> {
        tokio::task::spawn_blocking(move || stop_banner_blocking(ctl))
            .await
            .context("layer-shell stop banner task")?
    }
}

// ---------------------------------------------------------------------------
// Tests - paint math and the probe only. `highlight_blocking` never runs
// in automated tests; the live smoke test is opt-in.
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn premul_argb_multiplies_channels() {
        // Opaque pixels pass through unchanged.
        assert_eq!(premul_argb((0x33, 0x99, 0xFF, 0xFF)), 0xFF3399FF);
        // Fully transparent collapses to zero.
        assert_eq!(premul_argb((0xFF, 0xFF, 0xFF, 0x00)), 0);
        // Alpha is preserved verbatim in the high byte.
        assert_eq!(premul_argb((0x33, 0x99, 0xFF, 0x66)) >> 24, 0x66);
        // Premultiplied blue channel: 0xFF * 0x66/255 ≈ 0x66.
        assert_eq!(premul_argb((0x33, 0x99, 0xFF, 0x66)) & 0xFF, 0x66);
    }

    #[test]
    fn paint_highlight_draws_edge_and_fill() {
        let (w, h) = (32u32, 24u32);
        let mut buf = vec![0u8; (w * h * 4) as usize];
        paint_highlight(&mut buf, w, h);
        let px = |x: u32, y: u32| -> u32 {
            let i = ((y * w + x) * 4) as usize;
            u32::from_le_bytes(buf[i..i + 4].try_into().unwrap())
        };
        // Corner + mid-edge: opaque border.
        assert_eq!(px(0, 0) >> 24, 0xFF);
        assert_eq!(px(w / 2, 0) >> 24, 0xFF);
        // Centre: translucent fill.
        assert_eq!(px(w / 2, h / 2) >> 24, 0x66);
        // Fill keeps the accent hue ordering (b > g > r).
        let c = px(w / 2, h / 2);
        assert!((c & 0xFF) > ((c >> 8) & 0xFF) && ((c >> 8) & 0xFF) > ((c >> 16) & 0xFF));
    }

    #[test]
    fn paint_highlight_tiny_rect_is_all_edge() {
        let mut buf = vec![0u8; 4];
        paint_highlight(&mut buf, 1, 1);
        assert_eq!(u32::from_le_bytes(buf.try_into().unwrap()) >> 24, 0xFF);
    }

    #[test]
    fn in_rect_hit_testing() {
        let r = (10, 20, 50, 30);
        assert!(in_rect(10, 20, r)); // top-left inclusive
        assert!(in_rect(59, 49, r)); // bottom-right exclusive
        assert!(!in_rect(60, 20, r));
        assert!(!in_rect(10, 50, r));
        assert!(!in_rect(5, 25, r));
    }

    #[test]
    fn paint_stop_banner_draws_button_and_text() {
        let (w, h, scale) = (400u32, 80u32, 2i32);
        let btn_rect = (300, 12, 80, 40);
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let (bg, fg, bbg, bfg) = (
            premul_argb((0x1a, 0x1a, 0x22, 0xcc)),
            premul_argb((0xee, 0xf2, 0xff, 0xff)),
            premul_argb((0xd9, 0x3b, 0x3b, 0xff)),
            premul_argb((0xff, 0xff, 0xff, 0xff)),
        );
        paint_stop_banner(
            &mut buf,
            w,
            h,
            "AI IS CONTROLLING",
            "STOP",
            scale,
            bg,
            fg,
            bbg,
            bfg,
            btn_rect,
        );
        let px = |x: u32, y: u32| -> u32 {
            let i = ((y * w + x) * 4) as usize;
            u32::from_le_bytes(buf[i..i + 4].try_into().unwrap())
        };
        // Button body (inside the pill but off the centred STOP label) is
        // the red background: premul_argb((0xd9,0x3b,0x3b,0xff)) = 0xFFD93B3B
        // (AARRGGBB) -> alpha 0xFF, red channel 0xD9.
        assert_eq!(px(305, 45) >> 24, 0xFF);
        assert_eq!((px(305, 45) >> 16) & 0xFF, 0xD9);
        // Label area (left of the button) is the pill background.
        assert_eq!(px(20, 40) >> 24, 0xCC);
        // Outside the rounded pill (corner) stays transparent.
        assert_eq!(px(0, 0), 0);
    }

    // ---- output selection (pure geometry over OutputInfo) -------------

    fn out(x: i32, y: i32, width: i32, height: i32, scale: i32) -> OutputInfo {
        OutputInfo {
            x,
            y,
            width,
            height,
            scale,
        }
    }

    #[test]
    fn pick_output_idx_finds_containing_output() {
        let infos = vec![out(0, 0, 1920, 1080, 1), out(1920, 0, 2560, 1440, 1)];
        // Rect centred on the second output -> index 1, margin relative
        // to that output's origin.
        let r = Rect {
            x: 2000,
            y: 100,
            w: 200,
            h: 100,
        };
        assert_eq!(pick_output_idx(&infos, &r), Some((1, 80, 100)));
        // First output.
        let r = Rect {
            x: 10,
            y: 10,
            w: 20,
            h: 20,
        };
        assert_eq!(pick_output_idx(&infos, &r), Some((0, 10, 10)));
    }

    #[test]
    fn pick_output_idx_applies_scale_to_logical_size() {
        // A 3840x2160 output at scale 2 occupies 1920x1080 logical units.
        let infos = vec![out(0, 0, 3840, 2160, 2)];
        let inside = Rect {
            x: 1000,
            y: 500,
            w: 10,
            h: 10,
        };
        assert_eq!(pick_output_idx(&infos, &inside), Some((0, 1000, 500)));
        // Centre beyond the logical extent -> no output.
        let outside = Rect {
            x: 2000,
            y: 500,
            w: 10,
            h: 10,
        };
        assert_eq!(pick_output_idx(&infos, &outside), None);
        // A bogus scale ≤ 0 is treated as 1 rather than dividing by zero.
        let infos = vec![out(0, 0, 100, 100, 0)];
        let r = Rect {
            x: 50,
            y: 50,
            w: 4,
            h: 4,
        };
        assert_eq!(pick_output_idx(&infos, &r), Some((0, 50, 50)));
    }

    #[test]
    fn pick_output_idx_skips_degenerate_and_misses() {
        // An output that never reported a mode (0x0) cannot contain a
        // point - the later real output still wins.
        let infos = vec![out(0, 0, 0, 0, 1), out(500, 0, 800, 600, 1)];
        let r = Rect {
            x: 600,
            y: 10,
            w: 10,
            h: 10,
        };
        assert_eq!(pick_output_idx(&infos, &r), Some((1, 100, 10)));

        // Centre outside every output -> compositor chooses (None).
        let infos = vec![out(0, 0, 100, 100, 1)];
        let r = Rect {
            x: -200,
            y: -200,
            w: 10,
            h: 10,
        };
        assert_eq!(pick_output_idx(&infos, &r), None);
        assert!(pick_output_idx(&[], &r).is_none());
    }

    #[test]
    fn pick_output_idx_clamps_negative_margins() {
        // Rect straddling the left/top edge of its containing output:
        // the top-left margin is clamped to 0, never negative.
        let infos = vec![out(100, 100, 800, 600, 1)];
        let r = Rect {
            x: 50,
            y: 50,
            w: 200,
            h: 200,
        };
        // centre = (150,150) inside the output; raw margins -50 -> 0.
        assert_eq!(pick_output_idx(&infos, &r), Some((0, 0, 0)));
    }

    /// Probe-only: `new()` must report `None` when there is no Wayland
    /// session, and must never panic.
    #[test]
    fn new_is_none_without_wayland_display() {
        if std::env::var_os("WAYLAND_DISPLAY").is_none() {
            assert!(Overlay::new().is_none());
        }
    }

    /// Live compositor smoke test - opt-in via
    /// `ULTRANIX_MCP_LIVE_TESTS`, never part of `cargo test` runs.
    #[test]
    #[ignore = "requires a live wlr-layer-shell compositor"]
    fn live_highlight_smoke() {
        if std::env::var_os("ULTRANIX_MCP_LIVE_TESTS").is_none() {
            return;
        }
        let Some(_o) = Overlay::new() else {
            return; // no layer-shell compositor in this env
        };
        highlight_blocking(
            Rect {
                x: 40,
                y: 40,
                w: 200,
                h: 100,
            },
            300,
        )
        .unwrap();
    }
}
