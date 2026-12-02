//! Pure cursor-glide geometry: minimum-jerk easing and rectangle
//! routing, ported from steel-hand's `input.py` (`glide_path`,
//! `route_around`, `polyline_path`, `segment_hits_rect`) and adapted to
//! pixel coordinates.
//!
//! All functions are pure and operate on `(x, y)` pixel points and
//! `[x0, y0, x1, y1]` rects so they are trivially unit-testable. The
//! [`glide_path`] returns a human-like eased polyline with a small
//! sideways arc; [`routed_path`] detours around obstacles when the
//! straight line would cross them.

/// Minimum-jerk easing `0..=1 -> 0..=1` (zero velocity/acceleration at
/// both ends).
pub fn min_jerk(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * t * (10.0 - 15.0 * t + 6.0 * t * t)
}

/// Does the segment `p0 -> p1` intersect the rect `[x0, y0, x1, y1]`
/// (grown by `pad`)? Liang-Barsky, no allocation.
pub fn segment_hits_rect(p0: (f64, f64), p1: (f64, f64), r: [f64; 4], pad: f64) -> bool {
    let (x0, y0, x1, y1) = (r[0] - pad, r[1] - pad, r[2] + pad, r[3] + pad);
    let (dx, dy) = (p1.0 - p0.0, p1.1 - p0.1);
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (p, q) in [
        (-dx, p0.0 - x0),
        (dx, x1 - p0.0),
        (-dy, p0.1 - y0),
        (dy, y1 - p0.1),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return false;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                if t > t1 {
                    return false;
                }
                t0 = t0.max(t);
            } else {
                if t < t0 {
                    return false;
                }
                t1 = t1.min(t);
            }
        }
    }
    t0 <= t1
}

fn point_in_rect(p: (f64, f64), r: [f64; 4], pad: f64) -> bool {
    p.0 >= r[0] - pad && p.0 <= r[2] + pad && p.1 >= r[1] - pad && p.1 <= r[3] + pad
}

fn path_clear(pts: &[(f64, f64)], rects: &[[f64; 4]], pad: f64) -> bool {
    !pts.windows(2).any(|w| {
        rects
            .iter()
            .any(|r| segment_hits_rect(w[0], w[1], *r, pad))
    })
}

fn path_len(pts: &[(f64, f64)]) -> f64 {
    pts.windows(2)
        .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
        .sum()
}

/// Point at arc-length fraction `f` (`0..=1`) along `pts`.
pub fn polyline_at(pts: &[(f64, f64)], f: f64) -> (f64, f64) {
    let total = path_len(pts);
    if total <= f64::EPSILON {
        return *pts.last().expect("polyline has a point");
    }
    let mut d = f.clamp(0.0, 1.0) * total;
    for (i, w) in pts.windows(2).enumerate() {
        let seg = ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt();
        if d <= seg || i == pts.len() - 2 {
            let k = if seg > f64::EPSILON { (d / seg).min(1.0) } else { 1.0 };
            return (w[0].0 + (w[1].0 - w[0].0) * k, w[0].1 + (w[1].1 - w[0].1) * k);
        }
        d -= seg;
    }
    *pts.last().expect("polyline has a point")
}

/// A polyline `start -> end` that keeps clear of every `rect`
/// (`[x0, y0, x1, y1]`), detouring via grown rect corners when needed.
/// Returns `None` when an endpoint is inside a rect or no detour exists.
pub fn route_around(
    start: (f64, f64),
    end: (f64, f64),
    rects: &[[f64; 4]],
    margin: f64,
) -> Option<Vec<(f64, f64)>> {
    let rects: Vec<[f64; 4]> = rects
        .iter()
        .copied()
        .filter(|r| r[2] > r[0] && r[3] > r[1])
        .collect();
    if rects
        .iter()
        .any(|r| point_in_rect(start, *r, 0.0) || point_in_rect(end, *r, 0.0))
    {
        return None;
    }
    let direct = vec![start, end];
    if path_clear(&direct, &rects, 0.0) {
        return Some(direct);
    }
    let mut corners: Vec<(f64, f64)> = Vec::new();
    for r in &rects {
        for cx in [r[0] - margin, r[2] + margin] {
            for cy in [r[1] - margin, r[3] + margin] {
                corners.push((cx, cy));
            }
        }
    }
    // Single-corner detours first, then two-corner ones; keep the
    // shortest clear route.
    let mut best: Option<(f64, Vec<(f64, f64)>)> = None;
    let mut cands: Vec<Vec<(f64, f64)>> =
        corners.iter().map(|&c| vec![start, c, end]).collect();
    for (i, a) in corners.iter().enumerate() {
        for b in corners.iter().skip(i + 1) {
            cands.push(vec![start, *a, *b, end]);
        }
    }
    for pts in cands {
        if path_clear(&pts, &rects, 0.0) {
            let len = path_len(&pts);
            if best.as_ref().is_none_or(|(bl, _)| len < *bl) {
                best = Some((len, pts));
            }
        }
    }
    best.map(|(_, pts)| pts)
}

/// Eased, human-like glide `start -> end`: minimum-jerk progress along
/// the line plus a small sideways arc (sin-shaped, zero at both ends).
/// Returns `(x, y)` points (excluding the start). `steps` is the sample
/// count (>= 2); `arc` is the sideways bulge in pixels.
pub fn glide_points(
    start: (f64, f64),
    end: (f64, f64),
    steps: usize,
    arc: f64,
) -> Vec<(f64, f64)> {
    let (x0, y0) = start;
    let (x1, y1) = end;
    let (dx, dy) = (x1 - x0, y1 - y0);
    let dist = dx.hypot(dy);
    if dist < 1e-6 {
        return vec![end];
    }
    let steps = steps.max(2);
    // Perpendicular unit vector, deterministic side (a "wrist arc").
    let (mut px, mut py) = (-dy / dist, dx / dist);
    if py < 0.0 {
        px = -px;
        py = -py;
    }
    let mut out = Vec::with_capacity(steps);
    for i in 1..=steps {
        let t = i as f64 / steps as f64;
        let e = min_jerk(t);
        let off = arc * (std::f64::consts::PI * e).sin();
        out.push((x0 + dx * e + px * off, y0 + dy * e + py * off));
    }
    if let Some(last) = out.last_mut() {
        *last = (x1, y1);
    }
    out
}

/// Eased motion along `pts` (a routed polyline), minimum-jerk timed.
/// Returns `(x, y)` points excluding the start.
pub fn polyline_points(pts: &[(f64, f64)], steps: usize) -> Vec<(f64, f64)> {
    let steps = steps.max(2);
    (1..=steps)
        .map(|i| polyline_at(pts, min_jerk(i as f64 / steps as f64)))
        .collect()
}

/// Full glide: route around obstacles if needed, then ease. Returns the
/// waypoints (excluding the start). Falls back to the eased straight
/// line when routing finds no clear detour.
pub fn routed_glide(
    start: (f64, f64),
    end: (f64, f64),
    obstacles: &[[f64; 4]],
    steps: usize,
    margin: f64,
    arc: f64,
) -> Vec<(f64, f64)> {
    if let Some(route) = route_around(start, end, obstacles, margin)
        && route.len() > 2
    {
        return polyline_points(&route, steps);
    }
    glide_points(start, end, steps, arc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn min_jerk_ends_are_fixed() {
        assert!((min_jerk(0.0)).abs() < 1e-12);
        assert!((min_jerk(1.0) - 1.0).abs() < 1e-12);
        // Symmetric S-curve: exactly half at t=0.5.
        assert!((min_jerk(0.5) - 0.5).abs() < 1e-9);
        assert!(min_jerk(0.25) < min_jerk(0.5));
    }

    #[test]
    fn straight_segment_avoids_rect() {
        // Horizontal line at y=100 crossing a rect [0,80,200,120].
        assert!(segment_hits_rect((0.0, 100.0), (300.0, 100.0), [0.0, 80.0, 200.0, 120.0], 0.0));
        // Same line but the rect is far above.
        assert!(!segment_hits_rect((0.0, 100.0), (300.0, 100.0), [0.0, 0.0, 200.0, 40.0], 0.0));
    }

    #[test]
    fn route_around_detours() {
        // Rect dead-centre on the straight line.
        let route = route_around((0.0, 0.0), (200.0, 0.0), &[[80.0, -50.0, 120.0, 50.0]], 10.0)
            .expect("a detour exists");
        assert!(route.len() >= 3);
        // No waypoint lands inside the *original* rect (corners are offset
        // by the margin, so the route clears it with room to spare).
        for p in &route {
            assert!(!point_in_rect(*p, [80.0, -50.0, 120.0, 50.0], 0.0), "waypoint {p:?} inside rect");
        }
        assert_eq!(*route.first().unwrap(), (0.0, 0.0));
        assert_eq!(*route.last().unwrap(), (200.0, 0.0));
    }

    #[test]
    fn route_around_straight_when_clear() {
        let route = route_around((0.0, 0.0), (200.0, 0.0), &[[80.0, 200.0, 120.0, 300.0]], 10.0)
            .expect("clear path");
        assert_eq!(route, vec![(0.0, 0.0), (200.0, 0.0)]);
    }

    #[test]
    fn glide_ends_at_target() {
        let pts = glide_points((10.0, 20.0), (210.0, 220.0), 30, 4.0);
        assert_eq!(*pts.last().unwrap(), (210.0, 220.0));
        assert_eq!(pts.len(), 30);
        // Progress is monotonic in x (arc is perpendicular, small).
        for w in pts.windows(2) {
            assert!(w[1].0 >= w[0].0 - 0.5, "x must not go backwards");
        }
    }

    #[test]
    fn polyline_at_fractions() {
        let pts = vec![(0.0, 0.0), (100.0, 0.0), (100.0, 100.0)];
        let mid = polyline_at(&pts, 0.5);
        assert!((mid.0 - 100.0).abs() < 0.01);
        assert!((mid.1 - 0.0).abs() < 0.01);
        let end = polyline_at(&pts, 1.0);
        assert_eq!(end, (100.0, 100.0));
    }

    #[test]
    fn routed_glide_falls_back_to_line() {
        // No obstacles: the eased line, no detour.
        let pts = routed_glide((0.0, 0.0), (100.0, 0.0), &[], 20, 10.0, 2.0);
        assert_eq!(*pts.last().unwrap(), (100.0, 0.0));
    }
}
