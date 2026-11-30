//! Dungeon entrances near the character (user request: track and alert
//! when nearby dungeons respawn, within a configurable range).

use std::collections::{HashMap, HashSet};

use crate::core::types::Dungeon;

/// Default range (settings `dungeon_range`), small hex tiles: around one
/// dungeon's surroundings plus its nearest neighbors (region 14's
/// entrances are ~800–3,000 tiles apart).
pub const DEFAULT_RANGE: u32 = 1000;
/// Range choices in the main window (0 = off).
pub const RANGES: [u32; 6] = [0, 250, 500, 1000, 2500, 5000];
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

    /// Dungeons within `range` tiles of `from`, nearest first, with their
    /// distance.
    pub fn nearby(&self, from: (f64, f64), range: f64) -> Vec<(Dungeon, f64)> {
        let mut list: Vec<(Dungeon, f64)> =
            self.dungeons.iter().map(|d| (d.clone(), d.distance(from))).filter(|(_, dist)| *dist <= range).collect();
        list.sort_by(|a, b| a.1.total_cmp(&b.1));
        list
    }
}

/// "20 tiles", "1,250 tiles".
pub fn distance_string(tiles: f64) -> String {
    format!("{} tiles", crate::core::types::group_thousands(tiles.round() as i64))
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
        assert_eq!(ids(t.nearby((0.0, 0.0), 1000.0)), ["near", "mid"]);
        assert_eq!(ids(t.nearby((0.0, 0.0), 500.0)), ["near"]);
        assert_eq!(t.nearby((0.0, 0.0), 1000.0)[0].1, 20.0);
        assert_eq!(distance_string(1249.6), "1,250 tiles");
    }
}
