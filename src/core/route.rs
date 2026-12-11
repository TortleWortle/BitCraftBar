//! Traderun route planning (user request: "detect the terrain and create
//! an optimal path to get to your route the fastest", with a fastest /
//! fewest clicks / balanced toggle, and a warning when a horse or bird
//! can't avoid crossing a river).
//!
//! The rules are the game server's (BitCraftPublic, `player_move.rs`,
//! `deployable_move.rs`, `terrain_cell.rs`):
//! - Terrain is per **large hex tile** (3 small tiles across; 32 × 32 per
//!   chunk): elevation, water level, water body type. Water depth =
//!   water level − elevation; at depth 5 or more (`SWIM_DEPTH`) a player
//!   swims, and a mount moves at its water speed, below that it's ground.
//! - A mount may only be where the depth is within its pathfinding
//!   entry's min / max (horses, birds, Goat (I): at most 4, so no deep
//!   water), and steps up / down at most its climb limits (both cells
//!   wet: its swim height delta). On foot: at most 6 up or down.
//! - Paving (every road type in the catalog) is +35% speed, also mounted.
//! - River platforms (buildings) are walked on over water.
//!
//! The route is found on large tiles (A*, by time), then cut into
//! straight **legs**, one click each: fewest of `time + penalty × legs`
//! (the penalty is the mode), every leg passable along its line and no
//! longer than a click reaches (the minimap's radius).
//!
//! Coordinates in and out are the app's: small tiles in the game's
//! offset coordinates (`location_state` x, z), as f64.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

/// Large tiles per chunk side.
pub const CHUNK: i32 = 32;
/// Cells per chunk.
pub const CELLS: usize = (CHUNK * CHUNK) as usize;
/// Water at least this deep is swum (`PLAYER_MIN_SWIM_DEPTH`).
pub const SWIM_DEPTH: i32 = 5;
/// Paving's movement bonus (`paving_tile_desc.stat_effects`: every road
/// type is movement +35%).
pub const ROAD_BONUS: f64 = 1.35;
/// Paved small tiles in a large tile (about 9) for it to count as road:
/// a road 1–2 tiles wide crosses ~3 of them.
pub const ROAD_TILES: u8 = 3;
/// World units per small tile (2 × the small hex's inner radius); mount
/// speeds in the catalog are world units per second.
pub const WORLD_PER_TILE: f64 = 2.0 * (10.0 / 3.0) * 0.866_025_4;
/// On foot, small tiles per second. The player's speeds are a private
/// table; 3.1 was the median of 370 live walking samples (roads mixed
/// in), so ground is a little under it. Swimming is a guess (mounts that
/// swim go half speed in water).
pub const PLAYER_GROUND: f64 = 3.0;
pub const PLAYER_SWIM: f64 = 1.5;
/// On foot: a step up or down more than this is refused.
pub const PLAYER_CLIMB: i32 = 6;
/// How far ahead a route is planned (small tiles); further, the goal is
/// a point on the way there (re-planned when it's near).
pub const PLAN_RANGE: f64 = 2000.0;
/// How far from the straight line the route may go (large tiles): the
/// terrain is downloaded for this strip.
pub const CORRIDOR: f64 = 48.0;
/// A click reaches this far (small tiles) when the minimap isn't
/// calibrated (else its radius).
pub const DEFAULT_REACH: f64 = 90.0;
/// A* gives up after this many cells (a route through a strip of ~200 ×
/// 700 large tiles needs far fewer).
const MAX_EXPANDED: usize = 400_000;
/// Crossing water a mount can't: cost per tile, to measure how much of it
/// can't be avoided.
const BLOCKED_COST: f64 = 60.0;

/// What the planner optimizes (user request: "fastest route or the route
/// with the least clicks, or a balanced mode").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Fastest,
    #[default]
    Balanced,
    FewestClicks,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Fastest, Mode::Balanced, Mode::FewestClicks];

    pub fn label(self) -> &'static str {
        match self {
            Mode::Fastest => "Fastest",
            Mode::Balanced => "Balanced",
            Mode::FewestClicks => "Fewest clicks",
        }
    }

    /// Seconds one more click is worth.
    fn click_cost(self) -> f64 {
        match self {
            Mode::Fastest => 0.5,
            Mode::Balanced => 6.0,
            Mode::FewestClicks => 600.0,
        }
    }
}

/// One terrain chunk's cells (`terrain_chunk_state`), index = local z × 32
/// + local x (large offset coordinates).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chunk {
    pub elevations: Vec<i16>,
    pub water: Vec<i16>,
    pub body: Vec<u8>,
}

/// How something moves: on foot or a mount (`deployable_desc` speeds per
/// surface type, `pathfinding_desc` limits).
#[derive(Clone, Debug, PartialEq)]
pub struct Mover {
    /// The mount's name; None on foot.
    pub name: Option<String>,
    /// Small tiles per second by surface type (0 ground, 1 lake, 2 river,
    /// 3 ocean, 4 ocean biome, 5 swamp).
    pub speeds: [f64; 6],
    pub min_depth: i32,
    pub max_depth: i32,
    pub climb_up: i32,
    pub climb_down: i32,
    pub swim_delta: i32,
}

impl Mover {
    pub fn on_foot() -> Self {
        let mut speeds = [PLAYER_SWIM; 6];
        speeds[0] = PLAYER_GROUND;
        Mover {
            name: None,
            speeds,
            min_depth: 0,
            max_depth: i32::MAX,
            climb_up: PLAYER_CLIMB,
            climb_down: PLAYER_CLIMB,
            swim_delta: PLAYER_CLIMB,
        }
    }

    fn fastest(&self) -> f64 {
        self.speeds.iter().copied().fold(0.0, f64::max) * ROAD_BONUS
    }
}

/// A large tile, axial hex coordinates (the server's `HexCoordinates`).
pub type Cell = (i32, i32);

const NEIGHBORS: [Cell; 6] = [(1, 0), (-1, 0), (0, 1), (0, -1), (1, -1), (-1, 1)];

/// The small tile a position is on, axial (offset x − z / 2).
fn small_axial(x: f64, z: f64) -> (i32, i32) {
    let (x, z) = (x.floor() as i32, z.floor() as i32);
    (x - z / 2, z)
}

/// The large tile a position (small tiles, offset) is in; the server's
/// `scale(1 / 3)` (each axis rounded on its own).
pub fn cell_of(x: f64, z: f64) -> Cell {
    let (q, r) = small_axial(x, z);
    ((q as f32 / 3.0).round() as i32, (r as f32 / 3.0).round() as i32)
}

/// A small tile (offset) to its large tile.
pub fn cell_of_tile(x: i32, z: i32) -> Cell {
    cell_of(x as f64, z as f64)
}

/// A large tile's center, small tiles (offset).
pub fn cell_center(c: Cell) -> (f64, f64) {
    let (q, r) = (3.0 * c.0 as f64, 3.0 * c.1 as f64);
    (q + r / 2.0, r)
}

/// Large offset coordinates.
fn cell_offset(c: Cell) -> (i32, i32) {
    (c.0 + c.1.div_euclid(2), c.1)
}

/// The chunk a large tile is in and its index there; None off the map.
pub fn chunk_of(c: Cell) -> Option<(u64, usize)> {
    let (x, z) = cell_offset(c);
    if x < 0 || z < 0 {
        return None;
    }
    let index = (z / CHUNK) as u64 * 1000 + (x / CHUNK) as u64 + 1;
    Some((index, ((z % CHUNK) * CHUNK + x % CHUNK) as usize))
}

fn hex_distance(a: Cell, b: Cell) -> i32 {
    let (dq, dr) = (a.0 - b.0, a.1 - b.1);
    (dq.abs() + dr.abs() + (dq + dr).abs()) / 2
}

/// The large tiles on the straight line from a to b (both included).
fn hex_line(a: Cell, b: Cell) -> Vec<Cell> {
    let n = hex_distance(a, b);
    if n == 0 {
        return vec![a];
    }
    // Nudged so lines along an edge don't flip between its two sides.
    let (aq, ar) = (a.0 as f64 + 1e-6, a.1 as f64 + 1e-6);
    let (bq, br) = (b.0 as f64 + 1e-6, b.1 as f64 + 1e-6);
    (0..=n)
        .map(|i| {
            let t = i as f64 / n as f64;
            cube_round(aq + (bq - aq) * t, ar + (br - ar) * t)
        })
        .collect()
}

fn cube_round(q: f64, r: f64) -> Cell {
    let s = -q - r;
    let (mut rq, mut rr, rs) = (q.round(), r.round(), s.round());
    let (dq, dr, ds) = ((rq - q).abs(), (rr - r).abs(), (rs - s).abs());
    if dq > dr && dq > ds {
        rq = -rr - rs;
    } else if dr > ds {
        rr = -rq - rs;
    }
    (rq as i32, rr as i32)
}

/// The terrain a route is planned over.
#[derive(Default)]
pub struct Terrain {
    pub chunks: HashMap<u64, Chunk>,
    /// Paved small tiles per large tile.
    roads: HashMap<Cell, u8>,
    platforms: HashSet<Cell>,
}

/// One large tile, as a mover sees it.
#[derive(Clone, Copy, Debug)]
struct Ground {
    /// The height walked or swum on (`player_surface_elevation`).
    surface: i32,
    depth: i32,
    body: u8,
    road: bool,
}

impl Terrain {
    /// Paved small tiles (offset).
    pub fn add_paved(&mut self, tiles: impl IntoIterator<Item = (i32, i32)>) {
        for (x, z) in tiles {
            let n = self.roads.entry(cell_of_tile(x, z)).or_default();
            *n = n.saturating_add(1);
        }
    }

    /// River platforms' centers (small tiles, offset): their large tile is
    /// walked on at the water's surface.
    pub fn add_platforms(&mut self, centers: impl IntoIterator<Item = (f64, f64)>) {
        self.platforms.extend(centers.into_iter().map(|(x, z)| cell_of(x, z)));
    }

    fn ground(&self, c: Cell) -> Option<Ground> {
        let (index, i) = chunk_of(c)?;
        let chunk = self.chunks.get(&index)?;
        let elevation = *chunk.elevations.get(i)? as i32;
        let water = *chunk.water.get(i)? as i32;
        let platform = self.platforms.contains(&c);
        let depth = if platform { 0 } else { (water - elevation).max(0) };
        Some(Ground {
            surface: if depth >= SWIM_DEPTH || platform { water.max(elevation) } else { elevation },
            depth,
            body: chunk.body.get(i).copied().unwrap_or(0),
            road: self.roads.get(&c).is_some_and(|&n| n >= ROAD_TILES),
        })
    }
}

/// How a step goes: seconds per large tile, or None (can't).
#[derive(Clone, Copy)]
struct Rules<'a> {
    terrain: &'a Terrain,
    mover: &'a Mover,
    /// Water the mover can't enter counts as crossable (at a high cost),
    /// to find how much of it can't be avoided.
    allow_blocked: bool,
}

impl Rules<'_> {
    /// Seconds to cross half of tile c (each step is half the one left,
    /// half the one entered); None when the mover can't be there.
    /// Unknown terrain (chunk not loaded) counts as plain ground.
    fn half_step(&self, c: Cell) -> Option<(f64, Option<Ground>)> {
        let m = self.mover;
        let Some(g) = self.terrain.ground(c) else {
            return Some((1.5 / m.speeds[0].max(0.1), None));
        };
        let blocked = g.depth < m.min_depth || g.depth > m.max_depth;
        if blocked && !self.allow_blocked {
            return None;
        }
        let speed = if g.depth >= SWIM_DEPTH { m.speeds[(g.body as usize).clamp(1, 5)] } else { m.speeds[0] };
        let speed = if g.road { speed * ROAD_BONUS } else { speed };
        if blocked {
            return Some((1.5 * BLOCKED_COST / m.speeds[0].max(0.1), Some(g)));
        }
        (speed > 0.0).then(|| (1.5 / speed, Some(g)))
    }

    /// Seconds from a to its neighbor b.
    fn step(&self, a: Cell, b: Cell) -> Option<f64> {
        let (ta, ga) = self.half_step(a)?;
        let (tb, gb) = self.half_step(b)?;
        if let (Some(ga), Some(gb)) = (ga, gb) {
            let delta = gb.surface - ga.surface;
            let m = self.mover;
            let ok = if ga.depth > 0 && gb.depth > 0 {
                delta.abs() <= m.swim_delta || self.allow_blocked
            } else {
                delta <= m.climb_up && delta >= -m.climb_down
            };
            if !ok {
                return None;
            }
        }
        Some(ta + tb)
    }

    /// Seconds along the straight line from a to b (one click), None
    /// when any step of it can't be taken.
    fn line(&self, a: Cell, b: Cell) -> Option<f64> {
        let cells = hex_line(a, b);
        cells.windows(2).map(|w| self.step(w[0], w[1])).sum()
    }

    /// Water the mover can't enter on tile c (crossed only when
    /// unavoidable).
    fn blocked(&self, c: Cell) -> bool {
        self.terrain.ground(c).is_some_and(|g| g.depth < self.mover.min_depth || g.depth > self.mover.max_depth)
    }
}

#[derive(PartialEq)]
struct Open(f64, Cell);
impl Eq for Open {}
impl PartialOrd for Open {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Open {
    fn cmp(&self, other: &Self) -> Ordering {
        other.0.total_cmp(&self.0).then_with(|| self.1.cmp(&other.1))
    }
}

/// The quickest chain of large tiles from start to goal, staying within
/// `inside`.
fn astar(rules: Rules, start: Cell, goal: Cell, inside: impl Fn(Cell) -> bool) -> Option<Vec<Cell>> {
    let fastest = rules.mover.fastest().max(0.1);
    let h = |c: Cell| hex_distance(c, goal) as f64 * 3.0 / fastest;
    let mut best: HashMap<Cell, (f64, Cell)> = HashMap::new();
    let mut open = BinaryHeap::new();
    best.insert(start, (0.0, start));
    open.push(Open(h(start), start));
    let mut expanded = 0;
    while let Some(Open(_, c)) = open.pop() {
        if c == goal {
            let mut path = vec![goal];
            let mut at = goal;
            while at != start {
                at = best[&at].1;
                path.push(at);
            }
            path.reverse();
            return Some(path);
        }
        expanded += 1;
        if expanded > MAX_EXPANDED {
            return None;
        }
        let g = best[&c].0;
        for (dq, dr) in NEIGHBORS {
            let n = (c.0 + dq, c.1 + dr);
            if n != goal && !inside(n) {
                continue;
            }
            let Some(t) = rules.step(c, n) else { continue };
            let cost = g + t;
            if best.get(&n).is_none_or(|&(old, _)| cost < old - 1e-9) {
                best.insert(n, (cost, c));
                open.push(Open(cost + h(n), n));
            }
        }
    }
    None
}

/// Cuts a path into straight legs (one click each): the fewest
/// `time + click_cost × legs`, each leg passable and at most `reach`
/// large tiles. Indices into the path, first and last included.
fn legs(rules: Rules, path: &[Cell], reach: i32, click_cost: f64) -> Vec<usize> {
    let n = path.len();
    // Blocked water along the path so far: a leg may not cross more of it
    // than the path does between its ends (a shortcut through a river a
    // horse can't swim isn't one).
    let mut blocked = vec![0u32; n];
    for i in 1..n {
        blocked[i] = blocked[i - 1] + rules.blocked(path[i]) as u32;
    }
    let mut cost = vec![f64::INFINITY; n];
    let mut from = vec![0usize; n];
    cost[0] = 0.0;
    // A leg spans at most `reach` path steps (a straight line is never
    // longer than the path between its ends).
    let span = (reach.max(1) as usize).min(n);
    for i in 1..n {
        for j in i.saturating_sub(span)..i {
            if !cost[j].is_finite() || hex_distance(path[j], path[i]) > reach {
                continue;
            }
            if rules.allow_blocked {
                let crossed = hex_line(path[j], path[i])[1..].iter().filter(|c| rules.blocked(**c)).count() as u32;
                // Crossing the same river elsewhere may take a tile or two more.
                let along = blocked[i] - blocked[j];
                if crossed > along + if along > 0 { 2 } else { 0 } {
                    continue;
                }
            }
            let Some(t) = rules.line(path[j], path[i]) else { continue };
            let c = cost[j] + t + click_cost;
            if c < cost[i] {
                cost[i] = c;
                from[i] = j;
            }
        }
        // Always reachable from the step before (a path step).
        if !cost[i].is_finite() {
            cost[i] = cost[i - 1] + rules.step(path[i - 1], path[i]).unwrap_or(0.0) + click_cost;
            from[i] = i - 1;
        }
    }
    let mut out = vec![n - 1];
    let mut at = n - 1;
    while at != 0 {
        at = from[at];
        out.push(at);
    }
    out.reverse();
    out
}

/// A planned route.
#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    /// From the player to the goal: where to click, in order (small
    /// tiles, offset). The first is the start.
    pub points: Vec<(f64, f64)>,
    /// Estimated travel time, seconds.
    pub seconds: f64,
    /// Small tiles swum (deep water).
    pub swim_tiles: u32,
    /// Small tiles of water the mount can't enter but the route can't
    /// avoid (horse, bird, Goat (I) at a river): the user is warned.
    pub blocked_tiles: u32,
    /// Share of the route on roads (0–1).
    pub road_share: f64,
    /// Planned only up to `PLAN_RANGE`; the rest goes on later.
    pub partial: bool,
}

impl Route {
    /// Clicks to the end.
    pub fn clicks(&self) -> usize {
        self.points.len().saturating_sub(1)
    }

    /// Distance from a position to the route's line (small tiles).
    pub fn off_by(&self, at: (f64, f64)) -> f64 {
        self.points
            .windows(2)
            .map(|w| segment_distance(at, w[0], w[1]))
            .fold(f64::INFINITY, f64::min)
    }

    /// The next point to click from a position: the end of the leg it's
    /// on (nearest leg), or the first.
    pub fn next_click(&self, at: (f64, f64)) -> Option<(f64, f64)> {
        let leg = self
            .points
            .windows(2)
            .enumerate()
            .min_by(|a, b| segment_distance(at, a.1[0], a.1[1]).total_cmp(&segment_distance(at, b.1[0], b.1[1])))?
            .0;
        self.points.get(leg + 1).copied()
    }
}

fn segment_distance(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let (dx, dz) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dz * dz;
    let t = if len2 > 0.0 { (((p.0 - a.0) * dx + (p.1 - a.1) * dz) / len2).clamp(0.0, 1.0) } else { 0.0 };
    ((p.0 - a.0 - t * dx).powi(2) + (p.1 - a.1 - t * dz).powi(2)).sqrt()
}

/// Where the planning stops: the goal, or `PLAN_RANGE` toward it.
pub fn plan_goal(from: (f64, f64), to: (f64, f64)) -> ((f64, f64), bool) {
    let (dx, dz) = (to.0 - from.0, to.1 - from.1);
    let d = (dx * dx + dz * dz).sqrt();
    if d <= PLAN_RANGE {
        return (to, false);
    }
    let f = PLAN_RANGE / d;
    ((from.0 + dx * f, from.1 + dz * f), true)
}

/// The terrain chunks within `reach` small tiles of `at` (the square
/// around it), nearest first: the minimap's roads layer.
pub fn chunks_around(at: (f64, f64), reach: f64) -> Vec<u64> {
    // Large offset coordinates (≈ small / 3).
    let (cx, cz) = (at.0 / 3.0, at.1 / 3.0);
    let r = reach / 3.0 + 1.0;
    let range = |c: f64| {
        let lo = ((c - r) / CHUNK as f64).floor().max(0.0) as i64;
        let hi = ((c + r) / CHUNK as f64).floor().max(0.0) as i64;
        lo..=hi
    };
    let mut out = Vec::new();
    for z in range(cz) {
        for x in range(cx) {
            let center = ((x as f64 + 0.5) * CHUNK as f64, (z as f64 + 0.5) * CHUNK as f64);
            out.push(((center.0 - cx).hypot(center.1 - cz), z as u64 * 1000 + x as u64 + 1));
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.into_iter().map(|(_, i)| i).collect()
}

/// The terrain chunks a route from → to needs (the strip `CORRIDOR`
/// wide around the line), nearest the start first.
pub fn chunks_for(from: (f64, f64), to: (f64, f64)) -> Vec<u64> {
    let (goal, _) = plan_goal(from, to);
    // Large offset coordinates (≈ small / 3).
    let a = (from.0 / 3.0, from.1 / 3.0);
    let b = (goal.0 / 3.0, goal.1 / 3.0);
    let margin = CORRIDOR + CHUNK as f64;
    let chunk_range = |lo: f64, hi: f64| {
        let lo = ((lo - margin) / CHUNK as f64).floor().max(0.0) as i64;
        let hi = ((hi + margin) / CHUNK as f64).floor().max(0.0) as i64;
        lo..=hi
    };
    let mut out = Vec::new();
    for cz in chunk_range(a.1.min(b.1), a.1.max(b.1)) {
        for cx in chunk_range(a.0.min(b.0), a.0.max(b.0)) {
            let center = ((cx as f64 + 0.5) * CHUNK as f64, (cz as f64 + 0.5) * CHUNK as f64);
            // A chunk's corner is ~23 large tiles from its center.
            if segment_distance(center, a, b) <= CORRIDOR + 23.0 {
                out.push((segment_distance(center, a, a), cz as u64 * 1000 + cx as u64 + 1));
            }
        }
    }
    out.sort_by(|x, y| x.0.total_cmp(&y.0));
    out.into_iter().map(|(_, i)| i).collect()
}

/// Plans a route from → to. `reach`: how far one click goes (small
/// tiles). None when there's no way at all (cliffs all around).
pub fn plan(terrain: &Terrain, mover: &Mover, from: (f64, f64), to: (f64, f64), mode: Mode, reach: f64) -> Option<Route> {
    let (goal, partial) = plan_goal(from, to);
    let (start, end) = (cell_of(from.0, from.1), cell_of(goal.0, goal.1));
    let (a, b) = (cell_center(start), cell_center(end));
    let inside = |c: Cell| {
        let p = cell_center(c);
        segment_distance(p, a, b) <= CORRIDOR * 3.0
    };
    let strict = Rules { terrain, mover, allow_blocked: false };
    let (path, rules) = match astar(strict, start, end, inside) {
        Some(path) => (path, strict),
        None => {
            let loose = Rules { allow_blocked: true, ..strict };
            (astar(loose, start, end, inside)?, loose)
        }
    };
    let reach = ((reach / 3.0).floor() as i32).max(2);
    let picks = legs(rules, &path, reach, mode.click_cost());

    // What the chosen legs cross.
    let (mut seconds, mut swim, mut blocked, mut road, mut cells) = (0.0, 0u32, 0u32, 0u32, 0u32);
    for w in picks.windows(2) {
        let line = hex_line(path[w[0]], path[w[1]]);
        seconds += rules.line(path[w[0]], path[w[1]]).unwrap_or(0.0);
        for &c in &line[1..] {
            cells += 1;
            let Some(g) = terrain.ground(c) else { continue };
            if g.depth > mover.max_depth || g.depth < mover.min_depth {
                blocked += 1;
            } else if g.depth >= SWIM_DEPTH {
                swim += 1;
            }
            if g.road {
                road += 1;
            }
        }
    }
    if blocked > 0 {
        // The crossing itself isn't possible: its time is a guess at best.
        seconds -= blocked as f64 * 3.0 * (BLOCKED_COST - 1.0) / mover.speeds[0].max(0.1);
    }
    let mut points: Vec<(f64, f64)> = picks.iter().map(|&i| cell_center(path[i])).collect();
    points[0] = from;
    if let Some(last) = points.last_mut() {
        *last = goal;
    }
    if points.len() == 1 {
        points.push(goal);
    }
    Some(Route {
        points,
        seconds: seconds.max(0.0),
        swim_tiles: swim * 3,
        blocked_tiles: blocked * 3,
        road_share: if cells > 0 { road as f64 / cells as f64 } else { 0.0 },
        partial,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Flat ground at elevation 10 around the origin chunks (offset
    /// 0..=127 large tiles both ways).
    fn flat() -> Terrain {
        let mut t = Terrain::default();
        for cz in 0..4u64 {
            for cx in 0..4u64 {
                t.chunks.insert(
                    cz * 1000 + cx + 1,
                    Chunk { elevations: vec![10; CELLS], water: vec![0; CELLS], body: vec![0; CELLS] },
                );
            }
        }
        t
    }

    fn set(t: &mut Terrain, c: Cell, elevation: i16, water: i16, body: u8) {
        let (index, i) = chunk_of(c).unwrap();
        let chunk = t.chunks.get_mut(&index).unwrap();
        chunk.elevations[i] = elevation;
        chunk.water[i] = water;
        chunk.body[i] = body;
    }

    /// A river: every large tile with offset x in 60..63 is 8 deep.
    fn river(t: &mut Terrain) {
        for z in 0..128 {
            for x in 60..63 {
                let c = (x - z / 2, z);
                set(t, c, 2, 10, 2);
            }
        }
    }

    fn horse() -> Mover {
        Mover {
            name: Some("Equous (I)".into()),
            speeds: [27.0 / WORLD_PER_TILE; 6],
            min_depth: 0,
            max_depth: 4,
            climb_up: 6,
            climb_down: 6,
            swim_delta: 4,
        }
    }

    #[test]
    fn chunk_index_matches_the_relay() {
        // A drop-off at x 27251, z 20214 is in chunk 210284 (live).
        let c = cell_of(27251.0, 20214.0);
        assert_eq!(chunk_of(c).unwrap().0, 210_284);
        // A cell's center is in that cell.
        let p = cell_center(c);
        assert_eq!(cell_of(p.0, p.1), c);
    }

    #[test]
    fn straight_on_flat_ground() {
        let t = flat();
        let r = plan(&t, &Mover::on_foot(), (30.0, 150.0), (300.0, 150.0), Mode::FewestClicks, 400.0).unwrap();
        assert_eq!(r.clicks(), 1);
        assert_eq!(r.swim_tiles, 0);
        assert!((r.seconds - 270.0 / PLAYER_GROUND).abs() < 15.0, "{}", r.seconds);
    }

    #[test]
    fn clicks_are_no_longer_than_the_reach() {
        let t = flat();
        let r = plan(&t, &Mover::on_foot(), (30.0, 150.0), (300.0, 150.0), Mode::FewestClicks, 90.0).unwrap();
        assert!(r.clicks() >= 3, "{r:?}");
        for w in r.points.windows(2) {
            assert!(((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt() <= 95.0, "{r:?}");
        }
    }

    #[test]
    fn on_foot_swims_across_a_river() {
        let mut t = flat();
        river(&mut t);
        let r = plan(&t, &Mover::on_foot(), (120.0, 150.0), (240.0, 150.0), Mode::Fastest, 400.0).unwrap();
        assert!(r.swim_tiles > 0);
        assert_eq!(r.blocked_tiles, 0);
    }

    #[test]
    fn horse_cant_cross_and_is_warned() {
        let mut t = flat();
        river(&mut t);
        let r = plan(&t, &horse(), (120.0, 150.0), (240.0, 150.0), Mode::Fastest, 400.0).unwrap();
        assert!(r.blocked_tiles >= 9, "{r:?}");
    }

    #[test]
    fn horse_takes_the_platform() {
        let mut t = flat();
        river(&mut t);
        // Platforms across the river a bit south (one per river tile).
        let z = 40;
        t.add_platforms((60..63).map(|x| cell_center((x - z / 2, z))));
        let r = plan(&t, &horse(), (120.0, 150.0), (240.0, 150.0), Mode::Fastest, 400.0).unwrap();
        assert_eq!(r.blocked_tiles, 0, "{r:?}");
        assert!(r.points.iter().any(|p| (p.1 - 120.0).abs() < 10.0), "{r:?}");
    }

    #[test]
    fn fastest_follows_the_road_fewest_clicks_cuts_across() {
        let mut t = flat();
        // A road along z = 30 (large), from the start's column to the goal's.
        let mut tiles = Vec::new();
        for x in 0..330 {
            for dz in 0..3 {
                tiles.push((x, 90 + dz));
            }
        }
        t.add_paved(tiles);
        let (from, to) = ((30.0, 120.0), (300.0, 120.0));
        let fast = plan(&t, &Mover::on_foot(), from, to, Mode::Fastest, 400.0).unwrap();
        let few = plan(&t, &Mover::on_foot(), from, to, Mode::FewestClicks, 400.0).unwrap();
        assert!(fast.road_share > 0.5, "{fast:?}");
        assert!(fast.seconds < few.seconds, "{fast:?} {few:?}");
        assert!(few.clicks() < fast.clicks(), "{fast:?} {few:?}");
    }

    #[test]
    fn cliffs_are_climbed_around() {
        let mut t = flat();
        // A wall 20 high (offset x 60..63) with a gap at z 40..43.
        for z in 0..128 {
            if (40..43).contains(&z) {
                continue;
            }
            for x in 60..63 {
                set(&mut t, (x - z / 2, z), 30, 0, 0);
            }
        }
        let r = plan(&t, &Mover::on_foot(), (120.0, 150.0), (240.0, 150.0), Mode::Fastest, 400.0).unwrap();
        assert!(r.points.iter().any(|p| (p.1 - 123.0).abs() < 10.0), "{r:?}");
    }

    #[test]
    fn far_goals_are_planned_part_way() {
        let (goal, partial) = plan_goal((0.0, 0.0), (5000.0, 0.0));
        assert!(partial);
        assert!((goal.0 - PLAN_RANGE).abs() < 1e-6);
        let chunks = chunks_for((100.0, 100.0), (400.0, 100.0));
        // Large (33, 33) is chunk (1, 1), large (133, 33) chunk (4, 1).
        assert!(chunks.contains(&1002) && chunks.contains(&1005), "{chunks:?}");
        assert_eq!(chunks[0], 1002);
    }

    #[test]
    fn chunks_around_a_spot() {
        // Small (150, 150) = large (50, 50): chunk (1, 1); 60 small tiles
        // (21 large) reach chunks 0..=2 both ways.
        let chunks = chunks_around((150.0, 150.0), 60.0);
        assert_eq!(chunks.len(), 9, "{chunks:?}");
        assert_eq!(chunks[0], 1002);
        assert!(chunks.contains(&1) && chunks.contains(&2003));
        // Near the map's corner: nothing below 0.
        assert_eq!(chunks_around((3.0, 3.0), 10.0), vec![1]);
    }

    #[test]
    fn next_click_and_off_route() {
        let r = Route {
            points: vec![(0.0, 0.0), (100.0, 0.0), (100.0, 100.0)],
            seconds: 0.0,
            swim_tiles: 0,
            blocked_tiles: 0,
            road_share: 0.0,
            partial: false,
        };
        assert_eq!(r.next_click((50.0, 2.0)), Some((100.0, 0.0)));
        assert_eq!(r.next_click((99.0, 60.0)), Some((100.0, 100.0)));
        assert!((r.off_by((50.0, 30.0)) - 30.0).abs() < 1e-9);
    }
}
