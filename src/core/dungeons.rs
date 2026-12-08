//! Dungeon entrances near the character (user request: track and alert
//! when nearby dungeons respawn, within a configurable range, or every
//! mirrored region's: "global"; filtered by tier).

use std::collections::{HashMap, HashSet};


/// A dungeon entrance (relay `dungeon_state` + `dimension_network_state`;
/// user request: alert when nearby ones respawn).
#[derive(Clone, Debug, PartialEq)]
pub struct Dungeon {
    /// The entrance building's entity id.
    pub id: String,
    /// `building_desc.name`, e.g. "Abandoned Immortal Outpost".
    pub name: String,
    /// Entrance location, small hex tiles (overworld).
    pub x: f64,
    pub z: f64,
    /// Closed until it respawns.
    pub collapsed: bool,
    /// Cleared (boss beaten), collapses at this time; then `collapsed`.
    pub collapses_at: Option<f64>,
    /// When a collapsed dungeon opens again.
    pub respawn_at: Option<f64>,
    /// Catalog time from collapse to respawn (`interior_network_desc`).
    pub respawn_time: Option<f64>,
    /// Players inside (`interior_player_count_state`).
    pub players: Option<i64>,
    /// `building_desc.functions[0].level` (1 Giant Skitch Dungeon, 2
    /// Abandoned Immortal Outpost, 3 Starseeker Armory, 7 Araknir Den).
    pub tier: Option<i64>,
    /// The relay region it's in (`idc-<region>`).
    pub region: Option<i64>,
}

impl Dungeon {
    pub fn is_open(&self) -> bool {
        !self.collapsed && self.collapses_at.is_none()
    }

    /// When it's open again: the respawn time once collapsed; while it's
    /// collapsing, its collapse time + the catalog respawn time.
    pub fn opens_at(&self) -> Option<f64> {
        if self.collapsed { self.respawn_at } else { Some(self.collapses_at? + self.respawn_time?) }
    }

    /// Fraction of the way from collapse to respawn (bars, chips).
    pub fn respawn_progress(&self, now: f64) -> Option<f64> {
        let (end, total) = (self.respawn_at.filter(|_| self.collapsed)?, self.respawn_time.filter(|t| *t > 0.0)?);
        Some((1.0 - (end - now) / total).clamp(0.0, 1.0))
    }

    /// Being run (dungeon runs): open, not cleared, with players inside;
    /// their count.
    pub fn run_players(&self) -> Option<i64> {
        self.players.filter(|n| *n > 0 && self.is_open())
    }

    /// Straight-line distance in small hex tiles (an approximation on hex
    /// coordinates; fine for a range filter).
    pub fn distance(&self, from: (f64, f64)) -> f64 {
        (self.x - from.0).hypot(self.z - from.1)
    }
}

/// Default range (settings `dungeon_range`), small hex tiles: around one
/// dungeon's surroundings plus its nearest neighbors (region 14's
/// entrances are ~800–3,000 tiles apart).
pub const DEFAULT_RANGE: u32 = 1000;
/// Range setting for every dungeon in every mirrored region, however far.
pub const GLOBAL: u32 = u32::MAX;
/// Range choices in the main window (0 = off).
pub const RANGES: [u32; 7] = [0, 250, 500, 1000, 2500, 5000, GLOBAL];

/// Which dungeons are listed and alert: within `range` tiles (0 = none,
/// infinite = global) and not of a hidden tier (unknown tier: shown).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DungeonFilter {
    pub range: f64,
    pub hidden_tiers: Vec<i64>,
}

impl DungeonFilter {
    /// From the settings (`dungeon_range`, `dungeon_hidden_tiers`).
    pub fn new(range: u32, hidden_tiers: &[i64]) -> Self {
        let range = if range == GLOBAL { f64::INFINITY } else { range as f64 };
        Self { range, hidden_tiers: hidden_tiers.to_vec() }
    }

    pub fn is_off(&self) -> bool {
        self.range <= 0.0
    }

    /// `distance`: infinite when the character's position is unknown (only
    /// global includes it then).
    pub fn wants(&self, d: &Dungeon, distance: f64) -> bool {
        !self.is_off() && distance <= self.range && !d.tier.is_some_and(|t| self.hidden_tiers.contains(&t))
    }
}
/// Seconds before the respawn to alert (settings `dungeon_alert_lead`;
/// user request: 0 = when it opens).
pub const DEFAULT_LEAD: u32 = 10;
pub const LEADS: [u32; 4] = [0, 5, 10, 15];

#[derive(Default)]
pub struct DungeonTracker {
    /// Every mirrored region's dungeons.
    pub dungeons: Vec<Dungeon>,
    /// Collapsed state per dungeon at the last list; None before the first.
    collapsed: Option<HashMap<String, bool>>,
    /// Dungeons already alerted ahead of their respawn (this collapse):
    /// no second alert when they open.
    alerted_early: HashSet<String>,
}

impl DungeonTracker {
    /// New list; returns the dungeons that respawned since the previous
    /// one (collapsed → open) and weren't alerted early. The first list is
    /// the baseline: nothing.
    pub fn update(&mut self, list: Vec<Dungeon>) -> Vec<Dungeon> {
        let respawned: Vec<Dungeon> = match &self.collapsed {
            None => vec![],
            Some(before) => list.iter().filter(|d| !d.collapsed && before.get(&d.id) == Some(&true)).cloned().collect(),
        };
        self.collapsed = Some(list.iter().map(|d| (d.id.clone(), d.collapsed)).collect());
        let respawned = respawned.into_iter().filter(|d| !self.alerted_early.contains(&d.id)).collect();
        // Open again: the next collapse can alert early again.
        self.alerted_early.retain(|id| list.iter().any(|d| d.id == *id && d.collapsed));
        self.dungeons = list;
        respawned
    }

    /// Collapsed dungeons (passing `wanted`, e.g. in range) whose respawn
    /// is at most `lead` seconds away and still ahead, not alerted yet;
    /// marked alerted (so opening doesn't alert again). Nothing with
    /// `lead` 0: they alert when they open.
    pub fn due(&mut self, now: f64, lead: f64, wanted: impl Fn(&Dungeon) -> bool) -> Vec<Dungeon> {
        if lead <= 0.0 {
            return vec![];
        }
        let due: Vec<Dungeon> = self
            .dungeons
            .iter()
            .filter(|d| d.collapsed && d.respawn_at.is_some_and(|at| at > now && at - now <= lead))
            .filter(|d| !self.alerted_early.contains(&d.id) && wanted(d))
            .cloned()
            .collect();
        self.alerted_early.extend(due.iter().map(|d| d.id.clone()));
        due
    }

    /// Dungeons `filter` wants, nearest first (then by name), with their
    /// distance from `from` (infinite when it's unknown).
    pub fn nearby(&self, from: Option<(f64, f64)>, filter: &DungeonFilter) -> Vec<(Dungeon, f64)> {
        let mut list: Vec<(Dungeon, f64)> = self
            .dungeons
            .iter()
            .map(|d| (d.clone(), distance(d, from)))
            .filter(|(d, dist)| filter.wants(d, *dist))
            .collect();
        list.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.name.cmp(&b.0.name)));
        list
    }

    /// Every tier among the known dungeons, ascending (tier filter).
    pub fn tiers(&self) -> Vec<i64> {
        let tiers: std::collections::BTreeSet<i64> = self.dungeons.iter().filter_map(|d| d.tier).collect();
        tiers.into_iter().collect()
    }
}

/// Nearby dungeons (user request): every entrance, which ones the
/// settings want (range, tiers) and their respawn alerts. `filter` and
/// `lead` are set from the settings by `AppState`.
pub struct NearbyDungeons {
    pub tracker: DungeonTracker,
    pub filter: DungeonFilter,
    /// Alert this many seconds before a dungeon respawns (0 = when it
    /// opens).
    pub lead: f64,
}

impl Default for NearbyDungeons {
    fn default() -> Self {
        Self { tracker: DungeonTracker::default(), filter: DungeonFilter::new(DEFAULT_RANGE, &[]), lead: DEFAULT_LEAD as f64 }
    }
}

impl NearbyDungeons {
    /// The ones the filter wants, nearest first, with their distance from
    /// `from` (the last overworld position; infinite when unknown).
    pub fn list(&self, from: Option<(f64, f64)>) -> Vec<(Dungeon, f64)> {
        self.tracker.nearby(from, &self.filter)
    }

    /// New list: the wanted ones that respawned since the last one (not
    /// alerted early), with their distance.
    pub fn update(&mut self, list: Vec<Dungeon>, from: Option<(f64, f64)>) -> Vec<(Dungeon, f64)> {
        let respawned = self.tracker.update(list);
        self.wanted(respawned, from)
    }

    /// Wanted collapsed ones respawning within the lead time, once per
    /// collapse (nothing with lead 0: they alert when they open).
    pub fn due(&mut self, now: f64, from: Option<(f64, f64)>) -> Vec<(Dungeon, f64)> {
        let filter = &self.filter;
        let due = self.tracker.due(now, self.lead, |d| filter.wants(d, distance(d, from)));
        self.wanted(due, from)
    }

    fn wanted(&self, list: Vec<Dungeon>, from: Option<(f64, f64)>) -> Vec<(Dungeon, f64)> {
        list.into_iter().map(|d| (distance(&d, from), d)).filter(|(dist, d)| self.filter.wants(d, *dist)).map(|(dist, d)| (d, dist)).collect()
    }

    /// Range Off: no list, no alerts.
    pub fn is_off(&self) -> bool {
        self.filter.is_off()
    }

    /// Every tier among the known dungeons (tier filter).
    pub fn tiers(&self) -> Vec<i64> {
        self.tracker.tiers()
    }
}

/// Dungeon runs (user request: "track when dungeons are being done and
/// how big the group is", e.g. to join a big group doing a T3 or T7):
/// alert at this many players inside (settings `dungeon_run_players`)…
pub const DEFAULT_RUN_PLAYERS: u32 = 10;
/// …in these tiers (`dungeon_run_tiers`; the user's example).
pub const DEFAULT_RUN_TIERS: [i64; 2] = [3, 7];

/// Dungeons being run in `tiers` (unknown tier: not), biggest group
/// first, then by name.
pub fn runs(dungeons: &[Dungeon], tiers: &[i64]) -> Vec<Dungeon> {
    let mut list: Vec<Dungeon> = dungeons
        .iter()
        .filter(|d| d.run_players().is_some() && d.tier.is_some_and(|t| tiers.contains(&t)))
        .cloned()
        .collect();
    list.sort_by(|a, b| b.players.cmp(&a.players).then_with(|| a.name.cmp(&b.name)));
    list
}

/// Big group alerts for dungeon runs: once per run, when its group
/// reaches the size. A run ends when the dungeon empties, is cleared or
/// collapses; the next one alerts again. A group already that big when
/// first seen (app start, setting turned on) alerts too: the point is
/// joining it.
#[derive(Default)]
pub struct DungeonRuns {
    /// Dungeons alerted for their current run.
    alerted: HashSet<String>,
}

impl DungeonRuns {
    /// Runs in `tiers` with at least `min` players not alerted yet this
    /// run; marked alerted.
    pub fn update(&mut self, dungeons: &[Dungeon], tiers: &[i64], min: u32) -> Vec<Dungeon> {
        self.alerted.retain(|id| dungeons.iter().any(|d| d.id == *id && d.run_players().is_some()));
        let big: Vec<Dungeon> = runs(dungeons, tiers)
            .into_iter()
            .filter(|d| d.players.unwrap_or(0) >= min as i64 && !self.alerted.contains(&d.id))
            .collect();
        self.alerted.extend(big.iter().map(|d| d.id.clone()));
        big
    }
}

/// Distance from `from`; infinite when the position is unknown.
pub fn distance(d: &Dungeon, from: Option<(f64, f64)>) -> f64 {
    from.map_or(f64::INFINITY, |f| d.distance(f))
}

/// "20 tiles", "1,250 tiles"; None when the distance is unknown.
pub fn distance_string(tiles: f64) -> Option<String> {
    tiles.is_finite().then(|| format!("{} tiles", crate::core::types::group_thousands(tiles.round() as i64)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dungeon(id: &str, x: f64, collapsed: bool) -> Dungeon {
        Dungeon {
            id: id.into(),
            name: format!("Dungeon {id}"),
            x,
            z: 0.0,
            collapsed,
            collapses_at: None,
            respawn_at: collapsed.then_some(100.0),
            respawn_time: Some(300.0),
            players: None,
            tier: Some(1),
            region: None,
        }
    }

    fn run(id: &str, tier: i64, players: i64) -> Dungeon {
        Dungeon { tier: Some(tier), players: Some(players), ..dungeon(id, 0.0, false) }
    }

    #[test]
    fn runs_in_tracked_tiers_biggest_first() {
        let mut cleared = run("cleared", 3, 30);
        cleared.collapses_at = Some(100.0);
        let mut collapsed = run("collapsed", 3, 30);
        collapsed.collapsed = true;
        let list = vec![run("small", 3, 4), run("t1", 1, 50), run("empty", 3, 0), run("big", 7, 40), cleared, collapsed];
        let ids: Vec<_> = runs(&list, &[3, 7]).into_iter().map(|d| d.id).collect();
        assert_eq!(ids, ["big", "small"]);
        assert!(runs(&list, &[]).is_empty());
    }

    #[test]
    fn big_group_alerts_once_per_run() {
        let mut r = DungeonRuns::default();
        let ids = |list: Vec<Dungeon>| list.into_iter().map(|d| d.id).collect::<Vec<_>>();
        // Too small, or an untracked tier.
        assert!(r.update(&[run("a", 3, 9), run("b", 1, 40)], &[3], 10).is_empty());
        // Reaches 10: once.
        assert_eq!(ids(r.update(&[run("a", 3, 10)], &[3], 10)), ["a"]);
        assert!(r.update(&[run("a", 3, 25)], &[3], 10).is_empty());
        // Dipping under the size isn't a new run.
        assert!(r.update(&[run("a", 3, 8)], &[3], 10).is_empty());
        assert!(r.update(&[run("a", 3, 12)], &[3], 10).is_empty());
        // Cleared: that run is over; the next big group alerts again.
        let mut cleared = run("a", 3, 12);
        cleared.collapses_at = Some(100.0);
        assert!(r.update(&[cleared], &[3], 10).is_empty());
        assert_eq!(ids(r.update(&[run("a", 3, 15)], &[3], 10)), ["a"]);
        // Emptied: same.
        assert!(r.update(&[run("a", 3, 0)], &[3], 10).is_empty());
        assert_eq!(ids(r.update(&[run("a", 3, 11)], &[3], 10)), ["a"]);
        // Already big when first seen: alerts.
        assert_eq!(ids(DungeonRuns::default().update(&[run("c", 7, 60)], &[7], 10)), ["c"]);
    }

    #[test]
    fn respawn_is_collapsed_to_open() {
        let mut t = DungeonTracker::default();
        // First list: baseline, even though nothing is collapsed later.
        assert!(t.update(vec![dungeon("a", 0.0, true), dungeon("b", 0.0, false)]).is_empty());
        // a reopens, b collapses: only a respawned.
        let respawned = t.update(vec![dungeon("a", 0.0, false), dungeon("b", 0.0, true)]);
        assert_eq!(respawned.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), ["a"]);
        // Same state again: nothing new.
        assert!(t.update(vec![dungeon("a", 0.0, false), dungeon("b", 0.0, true)]).is_empty());
        // A dungeon first seen open (new region delivered) isn't a respawn.
        assert!(t.update(vec![dungeon("a", 0.0, false), dungeon("b", 0.0, true), dungeon("c", 0.0, false)]).is_empty());
    }

    #[test]
    fn early_alert_once_then_not_on_open() {
        let mut t = DungeonTracker::default();
        // a respawns at 100 (see `dungeon`), b is open.
        t.update(vec![dungeon("a", 0.0, true), dungeon("b", 0.0, false)]);
        assert!(t.due(80.0, 10.0, |_| true).is_empty());
        // Not wanted (out of range): skipped, can still alert later.
        assert!(t.due(91.0, 10.0, |_| false).is_empty());
        assert_eq!(t.due(91.0, 10.0, |_| true).len(), 1);
        assert!(t.due(92.0, 10.0, |_| true).is_empty());
        // Opens: already alerted, so no second alert.
        assert!(t.update(vec![dungeon("a", 0.0, false), dungeon("b", 0.0, false)]).is_empty());
        // Next collapse alerts again.
        t.update(vec![dungeon("a", 0.0, true), dungeon("b", 0.0, false)]);
        assert_eq!(t.due(95.0, 10.0, |_| true).len(), 1);
        // Missed the window (respawn already passed): alerts when it opens.
        let mut late = DungeonTracker::default();
        late.update(vec![dungeon("a", 0.0, true)]);
        assert!(late.due(101.0, 10.0, |_| true).is_empty());
        assert_eq!(late.update(vec![dungeon("a", 0.0, false)]).len(), 1);
        // Instant: never early.
        assert!(DungeonTracker::default().due(95.0, 0.0, |_| true).is_empty());
    }

    #[test]
    fn nearby_within_range_nearest_first() {
        let mut t = DungeonTracker::default();
        t.update(vec![dungeon("far", 1500.0, false), dungeon("near", -20.0, false), dungeon("mid", 785.0, false)]);
        let ids = |list: Vec<(Dungeon, f64)>| list.into_iter().map(|(d, _)| d.id).collect::<Vec<_>>();
        let range = |r| DungeonFilter::new(r, &[]);
        let here = Some((0.0, 0.0));
        assert_eq!(ids(t.nearby(here, &range(1000))), ["near", "mid"]);
        assert_eq!(ids(t.nearby(here, &range(500))), ["near"]);
        assert_eq!(t.nearby(here, &range(1000))[0].1, 20.0);
        assert!(t.nearby(here, &range(0)).is_empty());
        // Global: everything, also without a position.
        assert_eq!(ids(t.nearby(here, &range(GLOBAL))), ["near", "mid", "far"]);
        assert_eq!(t.nearby(None, &range(GLOBAL)).len(), 3);
        assert!(t.nearby(None, &range(5000)).is_empty());
        assert_eq!(distance_string(1249.6).as_deref(), Some("1,250 tiles"));
        assert_eq!(distance_string(f64::INFINITY), None);
    }

    #[test]
    fn hidden_tiers_filtered_unknown_kept() {
        let mut t = DungeonTracker::default();
        let mut t3 = dungeon("t3", 10.0, false);
        t3.tier = Some(3);
        let mut unknown = dungeon("unknown", 10.0, false);
        unknown.tier = None;
        t.update(vec![dungeon("t1", 10.0, false), t3, unknown]);
        assert_eq!(t.tiers(), [1, 3]);
        let filter = DungeonFilter::new(GLOBAL, &[1]);
        let ids: Vec<_> = t.nearby(Some((0.0, 0.0)), &filter).into_iter().map(|(d, _)| d.id).collect();
        assert_eq!(ids, ["t3", "unknown"]);
    }
}
