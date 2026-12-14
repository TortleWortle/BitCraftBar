//! Slayer (see docs/slayer.md): dens, herds and live positions of
//! the picked monster kinds. Only while the slayer window is on, for one
//! character ([`Interest`], set by the hub), and all lookups (the fixed
//! set never changes):
//!
//! - dens: `resource_state` rows of the kind's den resource and their
//!   `location_state` (~90 per region), for kinds with a den whose mobs
//!   or dens are picked (mobs: to tell the den's own herd apart);
//! - only with mobs picked: every live enemy's monitor row
//!   (`enemy_mob_monitor_state`, the whole table: ~10,800 rows / 1.7 MB
//!   in region 14, ~1 change a second). The type is a sum column, which
//!   subscriptions can't filter on, and joining it to `herd_state`
//!   (whose params id could) is refused for want of an index on the
//!   monitor's herd column; so it's filtered here. With it the live
//!   position (`mobile_entity_state` by id) of picked mobs whose herd is
//!   near the player, at most `LIVE_MOBS`, and for the nearest herd per
//!   kind its spawn (→ biome), with the spawn catalog and biome names.

use std::collections::{BTreeMap, BTreeSet};

use super::{Feed, Regions};
use crate::net::NetEvent;
use super::tables::{
    BiomeDesc, EnemyAiParamsDesc, EnemyMobMonitorState, HerdState, LocationState, MobileEntityState, ResourceState,
};
use crate::core::slayer::{self, Den, HERD_RADIUS, Herd, LIVE_MOBS, LIVE_RADIUS, Mob, SlayerData};
use crate::core::types::OVERWORLD;

/// Monitor rows of picked kinds, by herd.
struct Monitored {
    id: String,
    enemy_type: i64,
    at: (f64, f64),
    /// The herd's live enemies.
    enemies: Vec<String>,
}

fn dist(a: (f64, f64), b: (f64, f64)) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// The picked kinds' den resources (kind, resource id): those with dens
/// picked, and those with mobs picked (their den herds' biome is the
/// dungeon "Dev" one, so the biome lookup skips them).
fn den_kinds(feed: &Feed) -> Vec<(i64, i64)> {
    let picked = &feed.interest.picked;
    picked
        .mobs
        .union(&picked.dens)
        .filter_map(|t| Some((*t, slayer::mob(*t)?.den?)))
        .collect()
}

/// Merge rule: dens, herds and mobs stay in their region; the spawn
/// catalog is the same in every region (unioned).
pub(in crate::net) fn merge_slayer(regions: &Regions) -> Option<NetEvent> {
    let mut homes: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    for d in regions.iter() {
        for (t, biomes) in &d.slayer.homes {
            let list = homes.entry(*t).or_default();
            list.extend(biomes.iter().cloned());
            list.sort();
            list.dedup();
        }
    }
    Some(NetEvent::Slayer(SlayerData {
        dens: regions.merge_by(|d| &d.slayer.dens, |d| d.id.as_str()),
        herds: regions.merge_by(|d| &d.slayer.herds, |h| h.id.as_str()),
        mobs: regions.merge_by(|d| &d.slayer.mobs, |m| m.id.as_str()),
        homes: homes.into_iter().collect(),
        region: regions.player().map(|(r, _)| r),
    }))
}

impl Feed {
    pub(super) fn slayer_lookups(&self, q: &mut BTreeSet<String>) {
        for (_, den) in den_kinds(self) {
            q.insert(format!("SELECT * FROM resource_state WHERE resource_id = {den}"));
            q.insert(format!(
                "SELECT l.* FROM location_state l JOIN resource_state r ON l.entity_id = r.entity_id WHERE r.resource_id = {den}"
            ));
        }
        if self.interest.picked.mobs.is_empty() {
            return;
        }
        q.insert("SELECT * FROM enemy_mob_monitor_state".to_string());
        q.insert("SELECT * FROM enemy_ai_params_desc".to_string());
        q.insert("SELECT * FROM biome_desc".to_string());
        let herds = self.picked_herds();
        for id in self.live_enemies(&herds) {
            q.insert(format!("SELECT * FROM mobile_entity_state WHERE entity_id = {id}"));
        }
        for herd in self.biome_herds(&herds) {
            q.insert(format!("SELECT * FROM herd_state WHERE entity_id = {}", herd.id));
        }
    }

    /// The picked kinds' dens on the overworld (kind, entity id, small
    /// tiles), also those only looked up for their mobs.
    fn den_spots(&self) -> Vec<(i64, String, (f64, f64))> {
        let kinds = den_kinds(self);
        self.store
            .all::<ResourceState>()
            .filter_map(|r| {
                let t = kinds.iter().find(|(_, den)| r.resource == Some(*den))?.0;
                let l = self.store.by_id::<LocationState>(&r.id)?;
                (l.dimension? == OVERWORLD).then_some((t, r.id, (l.x?, l.z?)))
            })
            .collect()
    }

    /// Overworld herds with live mobs of the picked kinds.
    fn picked_herds(&self) -> Vec<Monitored> {
        let mut herds: BTreeMap<String, Monitored> = BTreeMap::new();
        for m in self.store.all::<EnemyMobMonitorState>() {
            let (Some(t), Some(herd), Some(x), Some(z)) = (m.enemy_type, m.herd, m.x, m.z) else { continue };
            if !self.interest.picked.mobs.contains(&t) || m.dimension != Some(OVERWORLD) {
                continue;
            }
            herds
                .entry(herd.clone())
                .or_insert_with(|| Monitored { id: herd, enemy_type: t, at: (x, z), enemies: Vec::new() })
                .enemies
                .push(m.id);
        }
        herds.into_values().collect()
    }

    /// The nearest herd per kind (the first by id when the player's
    /// position isn't known), for its biome. A den's own herd (on the same
    /// spot, spawned by the den) is skipped: its spawn's biome is "Dev".
    fn biome_herds<'a>(&self, herds: &'a [Monitored]) -> Vec<&'a Monitored> {
        let dens: Vec<(f64, f64)> = self.den_spots().into_iter().map(|(_, _, at)| at).collect();
        let mut best: BTreeMap<i64, &Monitored> = BTreeMap::new();
        for h in herds.iter().filter(|h| !dens.iter().any(|d| dist(*d, h.at) < 1.0)) {
            let closer = match (best.get(&h.enemy_type), self.interest.near) {
                (None, _) => true,
                (Some(b), Some(near)) => dist(h.at, near) < dist(b.at, near),
                (Some(_), None) => false,
            };
            if closer {
                best.insert(h.enemy_type, h);
            }
        }
        best.into_values().collect()
    }

    /// The nearest herd per kind (the first by id without a position).
    fn nearest_herds<'a>(&self, herds: &'a [Monitored]) -> BTreeSet<&'a str> {
        let mut best: BTreeMap<i64, &Monitored> = BTreeMap::new();
        for h in herds {
            let closer = match (best.get(&h.enemy_type), self.interest.near) {
                (None, _) => true,
                (Some(b), Some(near)) => dist(h.at, near) < dist(b.at, near),
                (Some(_), None) => false,
            };
            if closer {
                best.insert(h.enemy_type, h);
            }
        }
        best.into_values().map(|h| h.id.as_str()).collect()
    }

    /// Enemies to look up the live position of: those of herds within
    /// `LIVE_RADIUS`, nearest herds first, at most `LIVE_MOBS`.
    fn live_enemies<'a>(&self, herds: &'a [Monitored]) -> Vec<&'a str> {
        let Some(near) = self.interest.near else { return Vec::new() };
        let mut close: Vec<&Monitored> = herds.iter().filter(|h| dist(h.at, near) <= LIVE_RADIUS).collect();
        close.sort_by(|a, b| dist(a.at, near).total_cmp(&dist(b.at, near)));
        close.iter().flat_map(|h| h.enemies.iter().map(String::as_str)).take(LIVE_MOBS).collect()
    }

    /// A herd's biome: its spawn params' biome name (not "Dev", biome 0:
    /// dungeon and den spawns).
    fn herd_biome(&self, herd: &str) -> Option<String> {
        let params = self.store.by_id::<HerdState>(herd)?.params?;
        let biome = self.store.by_num::<EnemyAiParamsDesc>(params)?.biome?;
        (biome != 0).then(|| self.biome_name(biome)).flatten()
    }

    fn biome_name(&self, biome: i64) -> Option<String> {
        self.store.all::<BiomeDesc>().find(|b| b.biome == Some(biome))?.name
    }

    /// The picked kinds' dens, herds near the player (and the nearest per
    /// kind), the live mobs looked up, and the biomes each kind spawns in.
    pub(super) fn slayer(&self, region: i64) -> SlayerData {
        let picked = &self.interest.picked;
        let dens = self
            .den_spots()
            .into_iter()
            .filter(|(t, _, _)| picked.dens.contains(t))
            .map(|(enemy_type, id, at)| Den { id, enemy_type, at, region })
            .collect();
        let herds = self.picked_herds();
        let nearest = self.nearest_herds(&herds);
        let mobs = herds
            .iter()
            .flat_map(|h| h.enemies.iter().map(move |e| (h, e)))
            .filter_map(|(h, e)| {
                let row = self.store.by_id::<MobileEntityState>(e)?;
                (row.dimension? == OVERWORLD).then_some(Mob {
                    id: e.clone(),
                    enemy_type: h.enemy_type,
                    herd: h.id.clone(),
                    at: (row.x? as f64 / 1000.0, row.z? as f64 / 1000.0),
                    region,
                })
            })
            .collect();
        let herds = herds
            .iter()
            .filter(|h| nearest.contains(h.id.as_str()) || self.interest.near.is_some_and(|n| dist(h.at, n) <= HERD_RADIUS))
            .map(|h| Herd {
                id: h.id.clone(),
                enemy_type: h.enemy_type,
                at: h.at,
                alive: h.enemies.len() as u32,
                region,
                biome: self.herd_biome(&h.id),
            })
            .collect();
        let mut homes: BTreeMap<i64, BTreeSet<String>> = BTreeMap::new();
        for p in self.store.all::<EnemyAiParamsDesc>() {
            let (Some(t), Some(biome)) = (p.enemy_type, p.biome) else { continue };
            // Biome 0 ("Dev") = dungeon and den spawn tables.
            if biome != 0
                && picked.mobs.contains(&t)
                && let Some(name) = self.biome_name(biome)
            {
                homes.entry(t).or_default().insert(name);
            }
        }
        SlayerData {
            dens,
            herds,
            mobs,
            homes: homes.into_iter().map(|(t, b)| (t, b.into_iter().collect())).collect(),
            region: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{sent, update};
    use super::*;
    use crate::core::slayer::{Interest, JAKYL_DEN, Picked};

    fn monitor(id: &str, t: i64, herd: &str, x: f64, z: f64) -> String {
        format!(r#"[{id}, [{t}, {{}}], {herd}, [{x}, {z}, 1]]"#)
    }

    fn feed(mobs: &[i64], dens: &[i64], near: Option<(f64, f64)>) -> Feed {
        let mut feed = Feed::new("1".into());
        let picked = Picked { mobs: mobs.iter().copied().collect(), dens: dens.iter().copied().collect() };
        feed.interest = Interest { picked, near };
        feed.stable_pending = false;
        feed
    }

    #[test]
    fn nothing_without_picked_kinds() {
        let mut feed = feed(&[], &[], Some((0.0, 0.0)));
        assert!(sent(feed.sync_lookups()).iter().all(|q| !q.contains("monitor") && !q.contains("resource")));
        assert_eq!(feed.slayer(14), SlayerData::default());
    }

    #[test]
    fn dens_only_skip_the_mobs() {
        let mut feed = feed(&[], &[17], Some((0.0, 0.0)));
        let q = sent(feed.sync_lookups());
        assert!(q.contains(&format!("+SELECT * FROM resource_state WHERE resource_id = {JAKYL_DEN}")), "{q:?}");
        assert!(q.iter().all(|s| !s.contains("monitor")), "{q:?}");
        feed.store.apply(&[
            update("resource_state", &[], &[&format!("[301, {JAKYL_DEN}, 0]"), "[302, 12, 0]"]),
            // Locations: the den's, and something else's (a building).
            update("location_state", &[], &["[301, 0, 900, 40, 1]", "[302, 0, 5, 5, 1]"]),
        ]);
        let data = feed.slayer(14);
        assert_eq!(data.dens, vec![Den { id: "301".into(), enemy_type: 17, at: (900.0, 40.0), region: 14 }]);
        assert!(data.herds.is_empty() && data.mobs.is_empty());
    }

    #[test]
    fn herds_live_mobs_and_biomes() {
        let mut feed = feed(&[17], &[], Some((0.0, 0.0)));
        let q = sent(feed.sync_lookups());
        assert!(q.contains(&"+SELECT * FROM enemy_mob_monitor_state".to_string()), "{q:?}");
        feed.store.apply(&[
            update(
                "enemy_mob_monitor_state",
                &[],
                &[
                    // Two Jakyls of a near herd, one far, an Alpha (not
                    // picked), one in a dungeon room, and one of the den's
                    // herd (nearest, but its biome is "Dev").
                    &monitor("101", 17, "201", 50.0, 0.0),
                    &monitor("102", 17, "201", 50.0, 0.0),
                    &monitor("103", 17, "202", 2000.0, 0.0),
                    &monitor("104", 18, "203", 10.0, 0.0),
                    r#"[105, [17, {}], 204, [5, 5, 400]]"#,
                    &monitor("106", 17, "205", 20.0, 0.0),
                ],
            ),
            update("resource_state", &[], &[&format!("[301, {JAKYL_DEN}, 0]")]),
            update("location_state", &[], &["[301, 0, 20, 0, 1]"]),
            update("enemy_ai_params_desc", &[], &[r#"[9, [17, {}], [2, {}], 1]"#, r#"[8, [17, {}], [0, {}], 3]"#]),
            // As delivered: the type a plain number here.
            update("biome_desc", &[], &[r#"[2, "Pine Woods"]"#, r#"[0, "Dev"]"#]),
        ]);
        let q = sent(feed.sync_lookups());
        // Positions of the near herds' mobs; the nearest non-den herd's
        // spawn.
        assert!(q.contains(&"+SELECT * FROM mobile_entity_state WHERE entity_id = 101".to_string()), "{q:?}");
        assert!(q.contains(&"+SELECT * FROM mobile_entity_state WHERE entity_id = 102".to_string()));
        assert!(!q.iter().any(|s| s.contains("entity_id = 103") || s.contains("entity_id = 104")));
        assert!(q.contains(&"+SELECT * FROM herd_state WHERE entity_id = 201".to_string()), "{q:?}");
        assert!(!q.iter().any(|s| s.contains("herd_state WHERE entity_id = 205")));
        feed.store.apply(&[
            update("mobile_entity_state", &[], &[r#"[101, 0, 0, 52000, 3000, 0, 0, 1, false]"#]),
            update("herd_state", &[], &[r#"[201, 9, 2]"#]),
        ]);
        let data = feed.slayer(14);
        // Mobs only: no dens sent.
        assert!(data.dens.is_empty());
        // The far herd is past HERD_RADIUS and not the nearest: left out.
        assert_eq!(data.herds.len(), 2);
        let h = data.herds.iter().find(|h| h.id == "201").unwrap();
        assert_eq!((h.alive, h.biome.as_deref()), (2, Some("Pine Woods")));
        assert_eq!(data.mobs.len(), 1);
        assert_eq!(data.mobs[0].at, (52.0, 3.0));
        assert_eq!(data.homes, vec![(17, vec!["Pine Woods".to_string()])]);
        // Walked over to the far one: it's the nearest now.
        feed.interest.near = Some((1990.0, 0.0));
        let data = feed.slayer(14);
        assert!(data.herds.iter().any(|h| h.id == "202"));
    }
}
