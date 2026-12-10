//! Prospecting (user request: "show the estimated location" of the next
//! step). The relay can't see where the steps are (`crumb_trail_state` is
//! private), but every prospecting ping stores the distance to the next
//! step and the pointer's angle range (`prospecting_state`). Both are
//! measured from where the player stood when pinging, so that position +
//! distance along the middle of the range is the estimate. Checked live
//! against 11 uncovered steps (5 kinds of search): 1.4–5.2 small tiles off,
//! well inside the 10–12 tile radius a step is found in.

/// The character's current search (relay `prospecting_state` +
/// `prospecting_desc` name + `crumb_trail_exposed_state`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Prospect {
    /// The search's trail (`crumb_trail_entity_id`): one per search.
    pub trail: String,
    /// Catalog name, e.g. "Argent Ore Prospecting".
    pub name: String,
    /// Steps uncovered so far, and in total.
    pub completed: i64,
    pub total: i64,
    /// Last ping (Unix seconds).
    pub pinged_at: f64,
    /// Where the player stood at the last ping (small tiles); None when
    /// unknown (pinged before the app started and moved since).
    pub origin: Option<(f64, f64)>,
    /// Distance from the ping to the next step (small tiles) and the
    /// pointer's angle range (radians, `last >= first`).
    pub distance: f64,
    pub angles: (f64, f64),
    /// Estimated next step, small hex tiles (x, z); None without `origin`.
    pub target: Option<(f64, f64)>,
    /// Steps already uncovered (small tiles), in order.
    pub found: Vec<(f64, f64)>,
    /// The ping fields (`origin` … `target`) are from an earlier ping of
    /// the same step: the last ping's position isn't known
    /// (`keep_located`).
    pub earlier_ping: bool,
}

/// Where the next step can be (the minimap's overlay): `distance ±
/// DISTANCE_SLACK` from the ping, within the pointer's angle range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub origin: (f64, f64),
    pub near: f64,
    pub far: f64,
    pub angles: (f64, f64),
}

/// Live, the given distance was up to ~4.4 tiles off.
pub const DISTANCE_SLACK: f64 = 5.0;
/// A step is uncovered within this many small tiles of it (catalog
/// `bread_crumb_radius`: 10–12).
pub const FIND_RADIUS: f64 = 11.0;
/// Searches with one angle (no range): drawn this wide (radians) either
/// side.
const SINGLE_ANGLE_SPREAD: f64 = 0.1;

/// A search not pinged for this long is assumed abandoned (whether the
/// relay deletes the row then is unverified).
pub const STALE_AFTER: f64 = 15.0 * 60.0;

/// Closer than this (small tiles) the step should uncover: it's found
/// within 10–12 tiles, and the estimate is a few tiles off.
const HERE_WITHIN: f64 = 6.0;

impl Prospect {
    /// The overlay area; None without the ping position.
    pub fn area(&self) -> Option<Area> {
        let origin = self.origin?;
        let (a, b) = self.angles;
        let angles = if b - a < 1e-6 { (a - SINGLE_ANGLE_SPREAD, b + SINGLE_ANGLE_SPREAD) } else { (a, b) };
        Some(Area {
            origin,
            near: (self.distance - DISTANCE_SLACK).max(0.0),
            far: self.distance + DISTANCE_SLACK,
            angles,
        })
    }

    /// Still going: steps left and pinged recently.
    pub fn is_active(&self, now: f64) -> bool {
        self.completed < self.total && now - self.pinged_at < STALE_AFTER
    }

    /// "Argent Ore Prospecting" → "Argent Ore", "Search for the Ancient
    /// Cargo Hold" → "Ancient Cargo Hold", "Magnetic Search for Umbracite"
    /// → "Umbracite", "Hidden Vibrant Carangi Spot Search" → "Hidden
    /// Vibrant Carangi Spot".
    pub fn short_name(&self) -> String {
        let mut name = self.name.as_str();
        for prefix in ["Magnetic Search for ", "Search for the ", "Search for a ", "Search for "] {
            if let Some(rest) = name.strip_prefix(prefix) {
                name = rest;
                break;
            }
        }
        for suffix in [" Prospecting", " Search"] {
            if let Some(rest) = name.strip_suffix(suffix) {
                name = rest;
                break;
            }
        }
        name.to_string()
    }

    /// Steps done, for the bar.
    pub fn fraction(&self) -> f64 {
        if self.total > 0 { (self.completed as f64 / self.total as f64).clamp(0.0, 1.0) } else { 0.0 }
    }

    /// The prize (the resource the search is for) has been found. The
    /// total counts the prize as a step (seen live: finding Argent Ore's
    /// step 12 of 13 uncovered it, mined at 12 / 13), so that's `total − 1`
    /// found. The maps turn green then (user request: "when you have found
    /// it", not while searching for the last step).
    pub fn prize_found(&self) -> bool {
        self.total > 0 && self.completed + 1 >= self.total
    }

    /// "Step 3 of 11".
    pub fn step_string(&self) -> String {
        format!("{}/{}", (self.completed + 1).min(self.total), self.total)
    }

    /// Estimated step in the game's coordinates: "N 8190 E 5951".
    pub fn target_string(&self) -> Option<String> {
        let (n, e) = map_coords(self.target?);
        Some(format!("N {n} E {e}"))
    }

    /// From the current position (small tiles) to the estimate: "21 SW"
    /// (distance in the game's coordinate units), "here" when close.
    pub fn heading_string(&self, from: (f64, f64)) -> Option<String> {
        let (distance, direction) = self.distance_and_direction(from)?;
        Some(if direction.is_empty() { distance } else { format!("{distance} {direction}") })
    }

    /// From the current position to the estimate: ("21", "SW") in the
    /// game's coordinate units, ("here", "") when close.
    pub fn distance_and_direction(&self, from: (f64, f64)) -> Option<(String, &'static str)> {
        Some(distance_and_direction(from, self.target?))
    }
}

/// From `from` to `to` (small tiles): ("21", "SW") in the game's
/// coordinate units, ("here", "") when close. Also the slayer window's.
pub fn distance_and_direction(from: (f64, f64), to: (f64, f64)) -> (String, &'static str) {
    let (dx, dz) = (to.0 - from.0, to.1 - from.1);
    let tiles = dx.hypot(dz);
    if tiles < HERE_WITHIN {
        return ("here".into(), "");
    }
    (((tiles / MAP_UNIT).round() as i64).to_string(), compass(dx, dz))
}

/// User request: keep showing the area when the last ping can't be
/// placed (app started after the player moved, feed reconnected, region
/// changed). Any ping of the same step still bounds where the step is (it
/// doesn't move), so the last located one (`located`, same trail and step)
/// fills in, marked `earlier_ping`. A located ping replaces it.
pub fn keep_located(p: &mut Prospect, located: &mut Option<Prospect>) {
    if p.origin.is_some() {
        *located = Some(p.clone());
        return;
    }
    let Some(earlier) = located.as_ref().filter(|l| l.trail == p.trail && l.completed == p.completed) else { return };
    p.earlier_ping = earlier.pinged_at != p.pinged_at;
    p.origin = earlier.origin;
    p.distance = earlier.distance;
    p.angles = earlier.angles;
    p.target = earlier.target;
}

/// Prospecting sound cues (user request, optional): "on the right spot"
/// (multi-step searches only) and a more cheerful "found it".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cue {
    /// Within `HERE_WITHIN` of the estimate: ping here.
    Spot,
    /// A step was uncovered (the relay's completed count went up).
    Found,
}

/// Decides the cues from each update: `Found` when the same search's
/// completed count goes up (not at the first sight of a search, e.g. app
/// start); `Spot` once per estimate (search, step, ping) on arriving
/// there, only when the search has more than one step, not together with
/// `Found`.
#[derive(Clone, Debug, Default)]
pub struct Cues {
    /// (trail, completed) last seen.
    seen: Option<(String, i64)>,
    /// The estimate `Spot` played for: (trail, completed, ping time).
    spot_played: Option<(String, i64, i64)>,
}

impl Cues {
    pub fn update(&mut self, p: Option<&Prospect>, here: Option<(f64, f64)>) -> Option<Cue> {
        let Some(p) = p else {
            self.seen = None;
            return None;
        };
        let found = matches!(&self.seen, Some((trail, done)) if *trail == p.trail && p.completed > *done);
        self.seen = Some((p.trail.clone(), p.completed));
        if found {
            return Some(Cue::Found);
        }
        let key = (p.trail.clone(), p.completed, (p.pinged_at * 1000.0) as i64);
        let on_spot = p.total > 1
            && p.completed < p.total
            && here.zip(p.target).is_some_and(|(h, t)| (h.0 - t.0).hypot(h.1 - t.1) < HERE_WITHIN);
        if on_spot && self.spot_played.as_ref() != Some(&key) {
            self.spot_played = Some(key);
            return Some(Cue::Spot);
        }
        None
    }
}

/// The ping's angle range from the relay (one or two angles) as (first,
/// last) with `last >= first` (a range across ±π wraps).
pub fn angle_range(angles: &[f64]) -> Option<(f64, f64)> {
    let first = *angles.first()?;
    let mut last = *angles.last()?;
    if last < first {
        last += std::f64::consts::TAU;
    }
    Some((first, last))
}

/// Direction the player is moving (radians, atan2(z, x)), the closest the
/// relay has to where they face (no facing / camera column): updated when
/// the position moved at least `HEADING_STEP` tiles; kept while standing.
#[derive(Clone, Debug, Default)]
pub struct Heading {
    anchor: Option<(f64, f64)>,
    pub angle: Option<f64>,
}

const HEADING_STEP: f64 = 0.75;

impl Heading {
    pub fn update(&mut self, (x, z): (f64, f64)) {
        match self.anchor {
            Some((ax, az)) if (x - ax).hypot(z - az) < HEADING_STEP => {}
            Some((ax, az)) => {
                self.angle = Some((z - az).atan2(x - ax));
                self.anchor = Some((x, z));
            }
            None => self.anchor = Some((x, z)),
        }
    }
}

/// Small hex tiles per unit of the game's shown coordinates (N = z / 3,
/// E = x / 3; matched to the game: x 17,907.5, z 24,598.1 showed as
/// "N 8199 E 5969").
const MAP_UNIT: f64 = 3.0;

/// Small hex tiles (x, z) → the game's (N, E).
pub fn map_coords((x, z): (f64, f64)) -> (i64, i64) {
    ((z / MAP_UNIT).round() as i64, (x / MAP_UNIT).round() as i64)
}

/// The next step: `distance` from `origin` (where the player pinged)
/// along the middle of the pointer's angle range (radians, atan2(z, x):
/// 0 = east, π/2 = north). One angle (searches without a pointer range) is
/// used as is; a range crossing ±π wraps.
pub fn estimate(origin: (f64, f64), distance: f64, angles: &[f64]) -> Option<(f64, f64)> {
    let (first, last) = angle_range(angles)?;
    let angle = (first + last) / 2.0;
    Some((origin.0 + distance * angle.cos(), origin.1 + distance * angle.sin()))
}

/// 8-way direction of (dx east, dz north).
fn compass(dx: f64, dz: f64) -> &'static str {
    const NAMES: [&str; 8] = ["E", "NE", "N", "NW", "W", "SW", "S", "SE"];
    let sector = (dz.atan2(dx) / std::f64::consts::FRAC_PI_4).round().rem_euclid(8.0) as usize;
    NAMES[sector]
}

/// Search timer (user request: "start counting from start to the last
/// step. The moment, say, argent ore spawns the timer should stop"). The
/// relay has no start time (`prospect_start_event` is an event table,
/// websocket v2 only), so the start is the earliest ping seen at step 0
/// (the row appears with 0 completed when a search starts); a search first
/// seen later isn't timed. It stops when the prize is found
/// (`Prospect::prize_found`) and that search's time is handed out once
/// (`take_finished`) for the average / best / worst and steps per hour.
/// Only the search is timed, not mining the prize (user: "only track
/// time when actively prospecting, do not track the gathering step").
#[derive(Clone, Debug, Default)]
pub struct Stopwatch {
    trail: String,
    start: Option<f64>,
    end: Option<f64>,
    /// (search name, time) of searches finished since the last take.
    finished: Vec<(String, SearchTime)>,
}

impl Stopwatch {
    pub fn update(&mut self, p: Option<&Prospect>, now: f64) {
        // No row (search over or abandoned): keep the stopped time.
        let Some(p) = p else { return };
        if p.trail != self.trail {
            *self = Stopwatch { trail: p.trail.clone(), finished: std::mem::take(&mut self.finished), ..Default::default() };
        }
        if self.end.is_some() {
            return;
        }
        if p.prize_found() {
            if let Some(start) = self.start {
                self.end = Some(now.max(start));
                self.finished.push((p.name.clone(), SearchTime { seconds: now.max(start) - start, steps: p.completed }));
            }
        } else if p.completed == 0 {
            let at = if p.pinged_at > 0.0 && p.pinged_at <= now { p.pinged_at } else { now };
            self.start = Some(self.start.map_or(at, |s| s.min(at)));
        }
    }

    /// Time of the search with this trail (running or stopped), and
    /// whether it stopped; None when its start wasn't seen.
    pub fn elapsed(&self, trail: &str, now: f64) -> Option<(f64, bool)> {
        let start = self.start.filter(|_| self.trail == trail)?;
        Some(((self.end.unwrap_or(now) - start).max(0.0), self.end.is_some()))
    }

    pub fn take_finished(&mut self) -> Vec<(String, SearchTime)> {
        std::mem::take(&mut self.finished)
    }
}

/// A finished search: time from its start to the prize, and the steps
/// found in it (saved in `settings.json`; an earlier version saved only
/// the seconds, read as 0 steps = unknown).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(from = "SavedSearchTime")]
pub struct SearchTime {
    pub seconds: f64,
    pub steps: i64,
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum SavedSearchTime {
    Seconds(f64),
    Full { seconds: f64, steps: i64 },
}

impl From<SavedSearchTime> for SearchTime {
    fn from(saved: SavedSearchTime) -> Self {
        match saved {
            SavedSearchTime::Seconds(seconds) => SearchTime { seconds, steps: 0 },
            SavedSearchTime::Full { seconds, steps } => SearchTime { seconds, steps },
        }
    }
}

/// Average, best and worst of finished searches' times (seconds).
pub fn time_stats(times: &[SearchTime]) -> Option<(f64, f64, f64)> {
    if times.is_empty() {
        return None;
    }
    let avg = times.iter().map(|t| t.seconds).sum::<f64>() / times.len() as f64;
    let best = times.iter().map(|t| t.seconds).fold(f64::INFINITY, f64::min);
    let worst = times.iter().map(|t| t.seconds).fold(0.0, f64::max);
    Some((avg, best, worst))
}

/// Steps found per hour of searching, over the given searches (those
/// with a known step count); None without any.
pub fn steps_per_hour(times: &[SearchTime]) -> Option<f64> {
    let known = times.iter().filter(|t| t.steps > 0);
    let (steps, seconds) = known.fold((0, 0.0), |(n, s), t| (n + t.steps, s + t.seconds));
    (steps > 0 && seconds > 0.0).then(|| steps as f64 * 3600.0 / seconds)
}

/// Stopwatch style: "4:05", "1:02:03".
pub fn clock_string(seconds: f64) -> String {
    let s = seconds.max(0.0).round() as i64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).hypot(a.1 - b.1) < 0.5
    }

    #[test]
    fn times_a_search_until_the_prize() {
        let row = |trail: &str, completed, pinged_at| Prospect {
            trail: trail.into(),
            name: "Argent Ore Prospecting".into(),
            completed,
            total: 13,
            pinged_at,
            ..Default::default()
        };
        let mut w = Stopwatch::default();
        // Started: the first ping at step 0, a later one doesn't move it.
        w.update(Some(&row("a", 0, 100.0)), 101.0);
        w.update(Some(&row("a", 0, 130.0)), 131.0);
        w.update(Some(&row("a", 5, 400.0)), 401.0);
        assert_eq!(w.elapsed("a", 500.0), Some((400.0, false)));
        assert_eq!(w.elapsed("b", 500.0), None);
        // The prize spawns: stopped, handed out once.
        w.update(Some(&row("a", 12, 700.0)), 702.0);
        assert_eq!(w.elapsed("a", 900.0), Some((602.0, true)));
        w.update(Some(&row("a", 12, 750.0)), 760.0);
        w.update(None, 800.0);
        assert_eq!(w.elapsed("a", 900.0), Some((602.0, true)));
        assert_eq!(
            w.take_finished(),
            vec![("Argent Ore Prospecting".to_string(), SearchTime { seconds: 602.0, steps: 12 })]
        );
        assert!(w.take_finished().is_empty());
        // A search first seen after step 0 (app started late): not timed.
        w.update(Some(&row("b", 3, 1000.0)), 1001.0);
        w.update(Some(&row("b", 12, 1100.0)), 1101.0);
        assert_eq!(w.elapsed("b", 1200.0), None);
        assert!(w.take_finished().is_empty());
    }

    #[test]
    fn time_stats_and_clock() {
        let t = |seconds, steps| SearchTime { seconds, steps };
        assert_eq!(time_stats(&[]), None);
        assert_eq!(time_stats(&[t(300.0, 12), t(600.0, 12), t(450.0, 0)]), Some((450.0, 300.0, 600.0)));
        // 24 steps in 900s = 96/h; the old entry without steps is left out.
        assert_eq!(steps_per_hour(&[t(300.0, 12), t(600.0, 12), t(450.0, 0)]), Some(96.0));
        assert_eq!(steps_per_hour(&[t(450.0, 0)]), None);
        // Saved: the old bare seconds and the new form.
        let saved: Vec<SearchTime> = serde_json::from_str(r#"[450.0, {"seconds": 300.0, "steps": 12}]"#).unwrap();
        assert_eq!(saved, vec![t(450.0, 0), t(300.0, 12)]);
        assert_eq!(serde_json::to_string(&t(300.0, 12)).unwrap(), r#"{"seconds":300.0,"steps":12}"#);
        assert_eq!(clock_string(245.0), "4:05");
        assert_eq!(clock_string(3723.4), "1:02:03");
    }

    #[test]
    fn prize_found_after_the_last_step() {
        // Argent Ore, 12 steps + the prize = 13 total: step 12 uncovers it.
        let at = |completed| Prospect { completed, total: 13, ..Default::default() };
        assert!(!at(0).prize_found() && !at(11).prize_found());
        assert!(at(12).prize_found());
        assert!(!Prospect::default().prize_found());
    }

    #[test]
    fn estimates_from_the_ping() {
        // Live (region 18): pinged at 17907.5, 24598.1 → 61.5 tiles at
        // −2.78…−2.57 rad.
        let t = estimate((17907.5, 24598.1), 61.543, &[-2.7807488, -2.5668578]).unwrap();
        assert!(close(t, (17852.6, 24570.3)), "{t:?}");
        // Live (region 14): step uncovered at 28713, 18636 after a ping at
        // 28693, 18634 (20.9 tiles, −0.25…0.42 rad): within 2 tiles.
        let t = estimate((28693.0, 18634.0), 20.898, &[-0.2459368, 0.4187225]).unwrap();
        assert!((t.0 - 28713.0).hypot(t.1 - 18636.0) < 2.0, "{t:?}");
        // One angle, and a range across ±π (points west).
        assert!(close(estimate((0.0, 0.0), 10.0, &[0.0]).unwrap(), (10.0, 0.0)));
        assert!(close(estimate((0.0, 0.0), 10.0, &[3.0, -3.0]).unwrap(), (-10.0, 0.0)));
        assert_eq!(estimate((0.0, 0.0), 10.0, &[]), None);
    }

    #[test]
    fn game_coordinates_and_heading() {
        assert_eq!(map_coords((17907.5, 24598.1)), (8199, 5969));
        let p = Prospect { name: "Argent Ore Prospecting".into(), total: 11, target: Some((17852.6, 24570.3)), ..Default::default() };
        assert_eq!(p.target_string().as_deref(), Some("N 8190 E 5951"));
        assert_eq!(p.heading_string((17907.5, 24598.1)).as_deref(), Some("21 SW"));
        assert_eq!(p.heading_string((17855.0, 24572.0)).as_deref(), Some("here"));
        assert_eq!(p.step_string(), "1/11");
        assert_eq!(compass(0.0, 5.0), "N");
        assert_eq!(compass(5.0, -5.0), "SE");
        assert_eq!(compass(-5.0, 0.1), "W");
    }

    #[test]
    fn names_and_activity() {
        let search = |n: &str, completed| Prospect { name: n.into(), completed, total: 5, pinged_at: 100.0, ..Default::default() };
        let named = |n: &str| search(n, 1).short_name();
        assert_eq!(named("Argent Ore Prospecting"), "Argent Ore");
        assert_eq!(named("Search for the Ancient Cargo Hold"), "Ancient Cargo Hold");
        assert_eq!(named("Search for a Futuremaker's Ruin T2"), "Futuremaker's Ruin T2");
        assert_eq!(named("Magnetic Search for Umbracite"), "Umbracite");
        assert_eq!(named("Hidden Vibrant Carangi Spot Search"), "Hidden Vibrant Carangi Spot");
        assert_eq!(named("Present Hunt"), "Present Hunt");
        let p = search("x", 1);
        assert!(p.is_active(200.0));
        assert!(!p.is_active(100.0 + STALE_AFTER + 1.0));
        assert!(!search("x", 5).is_active(200.0));
        assert_eq!(p.target_string(), None);
        assert_eq!(p.area(), None);
    }

    #[test]
    fn search_area() {
        let p = Prospect { origin: Some((0.0, 0.0)), distance: 3.0, angles: (1.0, 1.0), ..Default::default() };
        // Close to the ping the area starts at the ping; one angle gets a
        // small spread.
        let a = p.area().unwrap();
        assert_eq!((a.near, a.far), (0.0, 8.0));
        assert!((a.angles.0 - 0.9).abs() < 1e-9 && (a.angles.1 - 1.1).abs() < 1e-9);
        assert_eq!(angle_range(&[3.0, -3.0]).map(|(a, b)| (a, (b * 100.0).round() / 100.0)), Some((3.0, 3.28)));
    }

    #[test]
    fn sound_cues() {
        let search = |completed, pinged_at, total| Prospect {
            trail: "9".into(),
            completed,
            total,
            pinged_at,
            target: Some((100.0, 0.0)),
            ..Default::default()
        };
        let mut cues = Cues::default();
        // First sight (app start), far away: nothing.
        assert_eq!(cues.update(Some(&search(2, 10.0, 6)), Some((0.0, 0.0))), None);
        // Arriving on the estimate: once.
        assert_eq!(cues.update(Some(&search(2, 10.0, 6)), Some((98.0, 1.0))), Some(Cue::Spot));
        assert_eq!(cues.update(Some(&search(2, 10.0, 6)), Some((99.0, 1.0))), None);
        // Pinged again (new estimate) while still on it: again.
        assert_eq!(cues.update(Some(&search(2, 20.0, 6)), Some((99.0, 1.0))), Some(Cue::Spot));
        // The step is uncovered: found (not also the spot).
        assert_eq!(cues.update(Some(&search(3, 30.0, 6)), Some((99.0, 1.0))), Some(Cue::Found));
        // A one-step search: no spot cue, but found still plays.
        let mut single = Cues::default();
        assert_eq!(single.update(Some(&search(0, 10.0, 1)), Some((0.0, 0.0))), None);
        assert_eq!(single.update(Some(&search(0, 10.0, 1)), Some((100.0, 0.0))), None);
        assert_eq!(single.update(Some(&search(1, 20.0, 1)), Some((100.0, 0.0))), Some(Cue::Found));
        // The last step: completed reaches the total.
        assert_eq!(cues.update(Some(&search(6, 50.0, 6)), Some((99.0, 1.0))), Some(Cue::Found));
        // A new search isn't "found".
        let other = Prospect { trail: "10".into(), ..search(4, 40.0, 6) };
        assert_eq!(cues.update(Some(&other), None), None);
    }

    #[test]
    fn keeps_the_last_located_ping() {
        let ping = |completed, pinged_at, origin: Option<(f64, f64)>| Prospect {
            trail: "9".into(),
            completed,
            total: 11,
            pinged_at,
            origin,
            distance: 40.0,
            target: origin.map(|(x, z)| (x + 40.0, z)),
            ..Default::default()
        };
        let mut located = None;
        let mut p = ping(2, 10.0, Some((0.0, 0.0)));
        keep_located(&mut p, &mut located);
        assert!(!p.earlier_ping);
        // Same ping again without its position (reconnect): same area,
        // not "earlier".
        let mut p = ping(2, 10.0, None);
        keep_located(&mut p, &mut located);
        assert_eq!((p.target, p.earlier_ping), (Some((40.0, 0.0)), false));
        // A newer ping of the same step that can't be placed: the earlier
        // one's area.
        let mut p = ping(2, 20.0, None);
        keep_located(&mut p, &mut located);
        assert_eq!((p.origin, p.earlier_ping), (Some((0.0, 0.0)), true));
        // Next step: the old area doesn't apply.
        let mut p = ping(3, 30.0, None);
        keep_located(&mut p, &mut located);
        assert_eq!((p.origin, p.target), (None, None));
    }

    #[test]
    fn heading_follows_movement() {
        let mut h = Heading::default();
        h.update((0.0, 0.0));
        assert_eq!(h.angle, None);
        // Jitter doesn't turn it; walking north does, and it stays.
        h.update((0.3, 0.0));
        assert_eq!(h.angle, None);
        h.update((0.0, 2.0));
        assert!((h.angle.unwrap() - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
        h.update((0.1, 2.1));
        assert!((h.angle.unwrap() - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
        // Then west.
        h.update((-3.0, 2.0));
        assert!((h.angle.unwrap().abs() - std::f64::consts::PI).abs() < 1e-9);
    }
}
