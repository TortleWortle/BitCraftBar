//! Dungeon entrances near the character (user request: track and alert
//! when nearby dungeons respawn, within a configurable range, or every
//! mirrored region's: "global"; filtered by tier).

use std::collections::{HashMap, HashSet};

use crate::core::types::{Dungeon, DungeonPresence};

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

/// Distance from `from`; infinite when the position is unknown.
pub fn distance(d: &Dungeon, from: Option<(f64, f64)>) -> f64 {
    from.map_or(f64::INFINITY, |f| d.distance(f))
}

/// "20 tiles", "1,250 tiles"; None when the distance is unknown.
pub fn distance_string(tiles: f64) -> Option<String> {
    tiles.is_finite().then(|| format!("{} tiles", crate::core::types::group_thousands(tiles.round() as i64)))
}

/// The T7 dungeon (Araknir Den), where the boss room alert applies.
pub const BOSS_ROOM_ALERT_TIER: i64 = 7;
/// Alert once this many other players are in the boss room (user
/// request: configurable, "default to 8"; it first was 5% of the
/// dungeon's players).
pub const DEFAULT_BOSS_ROOM_PLAYERS: u32 = 8;

/// "People are going into the boss room" (user request, T7 only): fires
/// when the online players in the final room, the character left out
/// (going in yourself isn't news), reach `min_players` (setting).
/// Once until the boss room is empty again (wipe, collapse) or the
/// character leaves the dungeon. Already past 5% when first seen
/// (entering the dungeon, app start) alerts too: they're in there.
#[derive(Debug, Default)]
pub struct BossRoomAlert {
    /// The final room alerted for (None: armed).
    alerted: Option<i64>,
}

impl BossRoomAlert {
    /// (others in the boss room, players in the dungeon) when it fires.
    pub fn update(&mut self, presence: Option<&DungeonPresence>, min_players: usize) -> Option<(usize, usize)> {
        let Some(p) = presence.filter(|p| p.tier == Some(BOSS_ROOM_ALERT_TIER)) else {
            self.alerted = None;
            return None;
        };
        let others = p.in_final - usize::from(p.here && p.in_final > 0);
        if others == 0 || self.alerted.is_some_and(|room| room != p.final_room) {
            self.alerted = None;
        }
        if self.alerted.is_none() && others > 0 && others >= min_players {
            self.alerted = Some(p.final_room);
            return Some((others, p.total));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn boss_room_alert_at_player_count() {
        use super::{BossRoomAlert, DungeonPresence};
        let p = |in_final, total, here, tier| DungeonPresence { final_room: 437, in_final, total, here, tier: Some(tier), exit: None };
        let mut a = BossRoomAlert::default();
        // Alert at 8 others: 0 and 7 aren't enough.
        assert_eq!(a.update(Some(&p(0, 40, false, 7)), 8), None);
        assert_eq!(a.update(Some(&p(7, 40, false, 7)), 8), None);
        // 8: alert, once.
        assert_eq!(a.update(Some(&p(8, 40, false, 7)), 8), Some((8, 40)));
        assert_eq!(a.update(Some(&p(12, 40, false, 7)), 8), None);
        // Room empties (wipe / collapse): armed again.
        assert_eq!(a.update(Some(&p(0, 40, false, 7)), 8), None);
        assert_eq!(a.update(Some(&p(9, 40, false, 7)), 8), Some((9, 40)));
        // The character doesn't count.
        let mut a = BossRoomAlert::default();
        assert_eq!(a.update(Some(&p(8, 15, true, 7)), 8), None);
        assert_eq!(a.update(Some(&p(9, 15, true, 7)), 8), Some((8, 15)));
        // Other tiers: never.
        let mut a = BossRoomAlert::default();
        assert_eq!(a.update(Some(&p(10, 20, false, 3)), 8), None);
        // Leaving the dungeon re-arms; a setting of 0 still needs someone.
        let mut a = BossRoomAlert::default();
        assert!(a.update(Some(&p(5, 20, false, 7)), 3).is_some());
        assert_eq!(a.update(None, 3), None);
        assert!(a.update(Some(&p(5, 20, false, 7)), 3).is_some());
        assert_eq!(BossRoomAlert::default().update(Some(&p(0, 20, false, 7)), 0), None);
    }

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
        }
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
