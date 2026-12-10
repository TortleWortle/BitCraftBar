//! Minimap overlay maths (user request: draw the prospecting area over
//! the game's minimap, top right, locked north up). The game's minimap is
//! a circle centered on the player; the overlay needs its scale (pixels
//! per small tile), which changes with the minimap's zoom (buttons or
//! scroll, which the app can't see). Calibrated on request (user's flow):
//! the overlay shows a marker on the minimap, the player clicks it (the
//! click goes through to the game, which walks there), and where they stop
//! is that spot: click distance (px) / distance walked (tiles) = scale.
//! The relay's movement destination is only the next step (~3.3 tiles
//! ahead, checked live), so the stop is what counts.

/// A calibration in progress.
#[derive(Clone, Debug, PartialEq)]
pub struct Calibration {
    pub user_id: String,
    /// The marker to click: pixels from the minimap's center, x right, y
    /// down.
    pub marker: (f64, f64),
    /// Clicked, waiting for the walk to end.
    pub click: Option<PendingClick>,
    /// The last walk didn't match the click (shown, marker shown again).
    pub failed: bool,
}

/// Marker spot for the n-th try (another spot each time, in case one
/// isn't walkable): 55% out from the center, a quarter turn further.
pub fn marker_offset(radius: f64, attempt: u32) -> (f64, f64) {
    let angle = std::f64::consts::FRAC_PI_4 + std::f64::consts::FRAC_PI_2 * attempt as f64;
    (0.55 * radius * angle.cos(), -0.55 * radius * angle.sin())
}

/// A click on the marker hits within this many pixels of it.
pub const MARKER_HIT: f64 = 16.0;

/// A click on the minimap, waiting for the player to walk there.
#[derive(Clone, Debug, PartialEq)]
pub struct PendingClick {
    pub at: f64,
    /// Pixels from the minimap's center, x right, y down.
    pub offset: (f64, f64),
    /// Player position at the click (small tiles).
    pub start: (f64, f64),
}

/// A click is dropped when no walk to it finished in this time.
pub const CLICK_EXPIRES: f64 = 120.0;
/// Standing still this long after walking = arrived (position updates
/// come ~1/s while walking, sometimes 2s apart).
pub const ARRIVED_AFTER: f64 = 3.0;
const MIN_TRAVEL: f64 = 8.0;
const MIN_CLICK_PX: f64 = 10.0;
/// Walked this far off the clicked direction: not that click's walk.
const MAX_ANGLE_OFF: f64 = 0.3;

/// The scale a finished walk gives: click distance / distance walked,
/// when the walk went the way of the click (north up: screen up = north).
pub fn measure(click: &PendingClick, stop: (f64, f64)) -> Option<f64> {
    let travel = (stop.0 - click.start.0, stop.1 - click.start.1);
    let walked = travel.0.hypot(travel.1);
    let (cx, cz) = (click.offset.0, -click.offset.1);
    let px = cx.hypot(cz);
    if walked < MIN_TRAVEL || px < MIN_CLICK_PX {
        return None;
    }
    let off = (travel.1.atan2(travel.0) - cz.atan2(cx)).rem_euclid(std::f64::consts::TAU);
    let off = off.min(std::f64::consts::TAU - off);
    (off <= MAX_ANGLE_OFF).then_some(px / walked)
}

/// Where a calibration stands after the marker was clicked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Progress {
    /// Not clicked yet, or still walking.
    Waiting,
    /// Arrived: the measured scale.
    Done(f64),
    /// Arrived somewhere else (or never walked): show the marker again.
    Failed,
}

/// `moved_at` = the player's last position change, `here` = where they
/// are now.
pub fn progress(click: Option<&PendingClick>, moved_at: Option<f64>, here: Option<(f64, f64)>, now: f64) -> Progress {
    let Some(click) = click else { return Progress::Waiting };
    let walked = moved_at.is_some_and(|t| t > click.at);
    match (walked, moved_at, here) {
        (true, Some(t), Some(here)) if now - t >= ARRIVED_AFTER => match measure(click, here) {
            Some(scale) => Progress::Done(scale),
            None => Progress::Failed,
        },
        _ if now - click.at > CLICK_EXPIRES => Progress::Failed,
        _ => Progress::Waiting,
    }
}

/// A polygon (any shape) cut to a circle (approximated by a 48-gon;
/// Sutherland–Hodgman, the clip shape is convex).
pub fn clip_to_circle(points: &[(f64, f64)], center: (f64, f64), radius: f64) -> Vec<(f64, f64)> {
    const SIDES: usize = 48;
    let edge = |i: usize| {
        let a = std::f64::consts::TAU * i as f64 / SIDES as f64;
        (center.0 + radius * a.cos(), center.1 + radius * a.sin())
    };
    let mut out = points.to_vec();
    for i in 0..SIDES {
        if out.is_empty() {
            break;
        }
        let (a, b) = (edge(i), edge(i + 1));
        // Inside = left of a→b (the 48-gon goes counter-clockwise).
        let side = |p: (f64, f64)| (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
        let cross = |p: (f64, f64), q: (f64, f64)| {
            let (sp, sq) = (side(p), side(q));
            let t = sp / (sp - sq);
            (p.0 + t * (q.0 - p.0), p.1 + t * (q.1 - p.1))
        };
        let input = std::mem::take(&mut out);
        for (j, &p) in input.iter().enumerate() {
            let q = input[(j + 1) % input.len()];
            match (side(p) >= 0.0, side(q) >= 0.0) {
                (true, true) => out.push(q),
                (true, false) => out.push(cross(p, q)),
                (false, true) => {
                    out.push(cross(p, q));
                    out.push(q);
                }
                (false, false) => {}
            }
        }
    }
    out
}

/// A piece of the rim as a polygon (screen pixels, y down): `span`
/// radians wide around `angle` (atan2(dz, dx): 0 = east = right, north =
/// up), from `radius` inward by `width`. The slayer layer's "partial
/// border" toward something off the minimap.
/// The part of segment a–b inside the circle, or None (traderun route
/// lines).
pub fn clip_segment(a: (f64, f64), b: (f64, f64), center: (f64, f64), radius: f64) -> Option<((f64, f64), (f64, f64))> {
    let (dx, dz) = (b.0 - a.0, b.1 - a.1);
    let (fx, fz) = (a.0 - center.0, a.1 - center.1);
    let qa = dx * dx + dz * dz;
    if qa == 0.0 {
        return (fx * fx + fz * fz <= radius * radius).then_some((a, b));
    }
    let qb = 2.0 * (fx * dx + fz * dz);
    let qc = fx * fx + fz * fz - radius * radius;
    let disc = qb * qb - 4.0 * qa * qc;
    if disc <= 0.0 {
        return None;
    }
    let root = disc.sqrt();
    let t0 = ((-qb - root) / (2.0 * qa)).max(0.0);
    let t1 = ((-qb + root) / (2.0 * qa)).min(1.0);
    (t0 < t1).then(|| ((a.0 + dx * t0, a.1 + dz * t0), (a.0 + dx * t1, a.1 + dz * t1)))
}

pub fn rim_arc(center: (f64, f64), radius: f64, angle: f64, span: f64, width: f64) -> Vec<(f64, f64)> {
    const STEPS: usize = 12;
    let at = |a: f64, r: f64| (center.0 + r * a.cos(), center.1 - r * a.sin());
    let angles: Vec<f64> = (0..=STEPS).map(|i| angle - span / 2.0 + span * i as f64 / STEPS as f64).collect();
    let mut points: Vec<(f64, f64)> = angles.iter().map(|&a| at(a, radius)).collect();
    points.extend(angles.iter().rev().map(|&a| at(a, radius - width)));
    points
}

/// Where to center a `w` × `h` label (px) just inside a circle of
/// `radius` around `center`, toward `angle` (radians, 0 = east, π/2 =
/// north, screen y down): pulled in by the box's half extent along that
/// direction, so it touches the rim's inside at any angle.
pub fn label_center(center: (f64, f64), radius: f64, angle: f64, (w, h): (f64, f64)) -> (f64, f64) {
    let (c, s) = (angle.cos(), angle.sin());
    let r = radius - (c.abs() * w + s.abs() * h) / 2.0;
    (center.0 + r * c, center.1 - r * s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_sit_inside_the_rim() {
        // East: pulled in by half the width; north: by half the height.
        assert_eq!(label_center((100.0, 100.0), 50.0, 0.0, (40.0, 20.0)), (130.0, 100.0));
        let (x, y) = label_center((100.0, 100.0), 50.0, std::f64::consts::FRAC_PI_2, (40.0, 20.0));
        assert!((x - 100.0).abs() < 1e-9 && (y - 60.0).abs() < 1e-9);
    }

    #[test]
    fn rim_arc_hugs_the_edge() {
        // North: the top of the circle (screen y up).
        let arc = rim_arc((100.0, 100.0), 50.0, std::f64::consts::FRAC_PI_2, 0.4, 4.0);
        assert_eq!(arc.len(), 26);
        assert!(arc.iter().all(|p| p.1 < 100.0 - 45.0 && (p.0 - 100.0).abs() < 11.0), "{arc:?}");
        let r: Vec<f64> = arc.iter().map(|p| (p.0 - 100.0).hypot(p.1 - 100.0)).collect();
        assert!(r.iter().all(|r| (46.0 - 1e-9..=50.0 + 1e-9).contains(r)));
    }

    #[test]
    fn markers_move_around() {
        let (x, y) = marker_offset(100.0, 0);
        assert!(x > 30.0 && y < -30.0, "up-right: {x} {y}");
        let (x, y) = marker_offset(100.0, 1);
        assert!(x < -30.0 && y < -30.0, "up-left: {x} {y}");
        assert!((x.hypot(y) - 55.0).abs() < 1e-9);
    }

    #[test]
    fn measures_a_click_and_walk() {
        // Clicked 60px up-right of center, walked 30 tiles north-east.
        let click = PendingClick { at: 0.0, offset: (42.43, -42.43), start: (100.0, 100.0) };
        let s = measure(&click, (121.21, 121.21)).unwrap();
        assert!((s - 2.0).abs() < 0.01, "{s}");
        // Walked somewhere else (south-east), too short, or a click on
        // the player.
        assert_eq!(measure(&click, (121.0, 79.0)), None);
        assert_eq!(measure(&click, (103.0, 103.0)), None);
        assert_eq!(measure(&PendingClick { offset: (3.0, 0.0), ..click }, (130.0, 100.0)), None);
    }

    #[test]
    fn calibration_progress() {
        let click = PendingClick { at: 100.0, offset: (0.0, -60.0), start: (0.0, 0.0) };
        assert_eq!(progress(None, Some(50.0), Some((0.0, 0.0)), 200.0), Progress::Waiting);
        // Still walking (moved 1s ago), then arrived 30 tiles north: 2px/tile.
        assert_eq!(progress(Some(&click), Some(110.0), Some((0.0, 20.0)), 111.0), Progress::Waiting);
        assert_eq!(progress(Some(&click), Some(110.0), Some((0.0, 30.0)), 114.0), Progress::Done(2.0));
        // Walked east instead; never walked (expired).
        assert_eq!(progress(Some(&click), Some(110.0), Some((30.0, 0.0)), 114.0), Progress::Failed);
        assert_eq!(progress(Some(&click), Some(90.0), Some((0.0, 0.0)), 150.0), Progress::Waiting);
        assert_eq!(progress(Some(&click), Some(90.0), Some((0.0, 0.0)), 100.0 + CLICK_EXPIRES + 1.0), Progress::Failed);
    }

    #[test]
    fn clips_to_the_circle() {
        // A square bigger than the circle becomes (about) the circle.
        let square = [(-2.0, -2.0), (2.0, -2.0), (2.0, 2.0), (-2.0, 2.0)];
        let c = clip_to_circle(&square, (0.0, 0.0), 1.0);
        assert!(c.len() >= 48);
        assert!(c.iter().all(|p| p.0.hypot(p.1) <= 1.0 + 1e-9));
        // Inside: unchanged; outside: gone.
        let small = [(0.1, 0.1), (0.2, 0.1), (0.2, 0.2)];
        assert_eq!(clip_to_circle(&small, (0.0, 0.0), 1.0).len(), 3);
        assert!(clip_to_circle(&[(5.0, 5.0), (6.0, 5.0), (6.0, 6.0)], (0.0, 0.0), 1.0).is_empty());
    }

    #[test]
    fn segments_clipped_to_the_circle() {
        let c = (0.0, 0.0);
        // Inside: unchanged.
        assert_eq!(clip_segment((-1.0, 0.0), (1.0, 0.0), c, 10.0), Some(((-1.0, 0.0), (1.0, 0.0))));
        // Through: cut at the rim.
        let (a, b) = clip_segment((-20.0, 0.0), (20.0, 0.0), c, 10.0).unwrap();
        assert!((a.0 + 10.0).abs() < 1e-9 && (b.0 - 10.0).abs() < 1e-9);
        // Outside.
        assert_eq!(clip_segment((-20.0, 15.0), (20.0, 15.0), c, 10.0), None);
        assert_eq!(clip_segment((15.0, 0.0), (20.0, 0.0), c, 10.0), None);
    }
}
