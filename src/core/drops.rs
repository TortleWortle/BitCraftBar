//! Drops (user request): short-lived placeables the game spawns for the
//! player while they work, and the animal lure they place. Found by
//! listing the relay's `placeable_desc` catalog (region 14, 631 types):
//! everything not tracked as a section is one of these, owned by the
//! player, invisible to others, and despawns on a timer
//! (`placeable_growth_timer`).
//!
//! - Gem geode (tag "Geode"): knocked loose while mining, 2 min, "Mine"
//!   gives a gem (+ "Lucky Miner's Gem Drop" at some tiers).
//! - Magnetic rock chunk ("Magnetic Rock"): mining, 2 min, "Mine".
//! - Fertile tree seed ("Tree Seed"): chopping, 30s, "Gather" gives a
//!   seed to plant.
//! - Tree stash ("Tree Stash"): chopping, 30s; gathering a food stash may
//!   (33%) turn it into a goods stash, and that into a treasure stash
//!   (new entities, so each alerts).
//! - Animal lure ("Animal Lure"): placed by the player, attracts animals
//!   to hunt for 2 min, nothing to collect: alerts when it **expires**.

use std::collections::{HashMap, HashSet};

/// What kind of drop (also the setting that switches its alert).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DropKind {
    GemGeode,
    MagneticRock,
    TreeSeed,
    TreeStash,
    AnimalLure,
}

impl DropKind {
    /// By `placeable_desc` tag.
    pub fn from_tag(tag: &str) -> Option<DropKind> {
        Some(match tag {
            "Geode" => DropKind::GemGeode,
            "Magnetic Rock" => DropKind::MagneticRock,
            "Tree Seed" => DropKind::TreeSeed,
            "Tree Stash" => DropKind::TreeStash,
            "Animal Lure" => DropKind::AnimalLure,
            _ => return None,
        })
    }

    /// Settings label.
    pub fn label(self) -> &'static str {
        match self {
            DropKind::GemGeode => "Gem geodes",
            DropKind::MagneticRock => "Magnetic rocks",
            DropKind::TreeSeed => "Tree seeds",
            DropKind::TreeStash => "Tree stashes",
            DropKind::AnimalLure => "Lure expired",
        }
    }

    /// Key in `settings.json` (`drops.muted`).
    pub fn key(self) -> &'static str {
        match self {
            DropKind::GemGeode => "gem_geode",
            DropKind::MagneticRock => "magnetic_rock",
            DropKind::TreeSeed => "tree_seed",
            DropKind::TreeStash => "tree_stash",
            DropKind::AnimalLure => "animal_lure",
        }
    }

    /// Settings card hover text.
    pub fn description(self) -> &'static str {
        match self {
            DropKind::GemGeode => "Knocked loose while mining; 2 minutes to mine it for a gem",
            DropKind::MagneticRock => "Knocked loose while mining; 2 minutes to mine it",
            DropKind::TreeSeed => "Falls while chopping; 30 seconds to gather it for a seed to plant",
            DropKind::TreeStash => "Falls while chopping; 30 seconds to gather it (may turn into a better stash)",
            DropKind::AnimalLure => "Attracts animals for 2 minutes after you place it",
        }
    }

    /// Notification title.
    pub fn title(self) -> &'static str {
        match self {
            DropKind::GemGeode => "Gem geode",
            DropKind::MagneticRock => "Magnetic rock chunk",
            DropKind::TreeSeed => "Fertile tree seed",
            DropKind::TreeStash => "Tree stash",
            DropKind::AnimalLure => "Animal lure expired",
        }
    }

    /// What to do with it ("2m to mine it").
    fn verb(self) -> &'static str {
        match self {
            DropKind::GemGeode | DropKind::MagneticRock => "mine",
            DropKind::TreeSeed | DropKind::TreeStash => "gather",
            DropKind::AnimalLure => "",
        }
    }

    /// Alerts when it goes away rather than when it appears.
    pub fn alerts_on_expiry(self) -> bool {
        self == DropKind::AnimalLure
    }
}

/// One drop out right now (relay `placeable_state` owned by the player).
#[derive(Clone, Debug, PartialEq)]
pub struct Drop {
    /// The placeable's entity id.
    pub id: String,
    pub kind: DropKind,
    /// Catalog name ("Sturdy Gem Geode").
    pub name: String,
    /// When it despawns (relay `placeable_growth_timer`).
    pub ends_at: Option<f64>,
}

/// An alert to show.
#[derive(Clone, Debug, PartialEq)]
pub struct DropAlert {
    pub kind: DropKind,
    pub body: String,
}

/// New drops and expired lures. Drops out at the first list (app start,
/// character added) aren't news; lures out then still alert when they
/// expire.
#[derive(Default)]
pub struct DropTracker {
    /// Every drop id seen (alerted, or out at the first list).
    seen: Option<HashSet<String>>,
    /// Lures out right now: id → (name, despawn time).
    lures: HashMap<String, (String, Option<f64>)>,
}

impl DropTracker {
    pub fn update(&mut self, drops: &[Drop], now: f64) -> Vec<DropAlert> {
        let first = self.seen.is_none();
        let seen = self.seen.get_or_insert_with(Default::default);
        let mut alerts = Vec::new();
        for d in drops {
            if !seen.insert(d.id.clone()) {
                if let Some(lure) = self.lures.get_mut(&d.id) {
                    lure.1 = d.ends_at.or(lure.1);
                }
                continue;
            }
            if d.kind.alerts_on_expiry() {
                self.lures.insert(d.id.clone(), (d.name.clone(), d.ends_at));
            } else if !first {
                let left = d
                    .ends_at
                    .filter(|end| *end > now)
                    .map(|end| format!(" · {} to {} it", super::types::duration_string(end - now), d.kind.verb()))
                    .unwrap_or_default();
                alerts.push(DropAlert { kind: d.kind, body: format!("{}{left}", d.name) });
            }
        }
        // A lure that's gone has expired (it has no interaction, so
        // nothing else removes it).
        let out: HashSet<&str> = drops.iter().map(|d| d.id.as_str()).collect();
        let gone: Vec<String> = self.lures.keys().filter(|id| !out.contains(id.as_str())).cloned().collect();
        for id in gone {
            alerts.extend(self.expire(&id));
        }
        alerts.extend(self.tick(now));
        alerts
    }

    /// Lures whose timer ran out (the row may go a moment later).
    pub fn tick(&mut self, now: f64) -> Vec<DropAlert> {
        let due: Vec<String> =
            self.lures.iter().filter(|(_, (_, end))| end.is_some_and(|e| e <= now)).map(|(id, _)| id.clone()).collect();
        due.iter().filter_map(|id| self.expire(id)).collect()
    }

    fn expire(&mut self, id: &str) -> Option<DropAlert> {
        let (name, _) = self.lures.remove(id)?;
        Some(DropAlert { kind: DropKind::AnimalLure, body: format!("{name} stopped attracting animals") })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drop(id: &str, kind: DropKind, name: &str, ends_at: Option<f64>) -> Drop {
        Drop { id: id.into(), kind, name: name.into(), ends_at }
    }

    #[test]
    fn tags() {
        assert_eq!(DropKind::from_tag("Geode"), Some(DropKind::GemGeode));
        assert_eq!(DropKind::from_tag("Tree Stash"), Some(DropKind::TreeStash));
        assert_eq!(DropKind::from_tag("Farmed Crop"), None);
    }

    #[test]
    fn new_drops_alert_once_not_at_first_list() {
        let mut t = DropTracker::default();
        let geode = drop("1", DropKind::GemGeode, "Rough Gem Geode", Some(220.0));
        assert!(t.update(std::slice::from_ref(&geode), 100.0).is_empty());
        let chunk = drop("2", DropKind::MagneticRock, "Sturdy Magnetic Rock Chunk", Some(230.0));
        let alerts = t.update(&[geode.clone(), chunk.clone()], 110.0);
        assert_eq!(
            alerts,
            vec![DropAlert { kind: DropKind::MagneticRock, body: "Sturdy Magnetic Rock Chunk · 2m to mine it".into() }]
        );
        assert!(t.update(&[geode, chunk], 111.0).is_empty());
    }

    #[test]
    fn stash_chain_alerts_each_stash() {
        let mut t = DropTracker::default();
        t.update(&[], 0.0);
        let food = drop("10", DropKind::TreeStash, "Basic Tree Food Stash", Some(30.0));
        assert_eq!(t.update(std::slice::from_ref(&food), 0.0)[0].body, "Basic Tree Food Stash · 30s to gather it");
        // Gathered: the goods stash is a new entity.
        let goods = drop("11", DropKind::TreeStash, "Basic Tree Goods Stash", None);
        assert_eq!(t.update(&[goods], 5.0)[0].body, "Basic Tree Goods Stash");
    }

    #[test]
    fn lure_alerts_when_it_expires() {
        let mut t = DropTracker::default();
        t.update(&[], 0.0);
        let lure = drop("20", DropKind::AnimalLure, "Fine Animal Lure", Some(120.0));
        // Placing it isn't news.
        assert!(t.update(std::slice::from_ref(&lure), 0.0).is_empty());
        assert!(t.tick(119.0).is_empty());
        let expired = t.tick(120.0);
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].kind, DropKind::AnimalLure);
        // The row going a moment later doesn't alert again.
        assert!(t.update(&[], 121.0).is_empty());
    }

    #[test]
    fn lure_without_timer_alerts_when_gone_and_first_list_lures_count() {
        let mut t = DropTracker::default();
        let lure = drop("30", DropKind::AnimalLure, "Basic Animal Lure", None);
        // Out at app start: still alerts when it expires.
        assert!(t.update(std::slice::from_ref(&lure), 0.0).is_empty());
        assert!(t.tick(500.0).is_empty());
        assert_eq!(t.update(&[], 501.0).len(), 1);
    }
}
