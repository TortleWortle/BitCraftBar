//! Everything the character owns (`placeable_state`): crops, trees, traps,
//! … (sections), drops and escaped fish, sorted out by tag in one pass
//! ([`Owned::from_tag`]).

use std::collections::{BTreeSet, HashMap, HashSet};

use super::{Feed, Regions};
use crate::net::NetEvent;
use super::tables::{
    ItemDesc, PlaceableDesc, PlaceableGrowthDesc, PlaceableGrowthTimer, PlaceableInteractionDesc, PlaceableState,
};
use crate::core::drops::Drop;
use crate::core::placeables::{self, Interaction, Owned, OwnedPlaceables, Placeable};
use crate::core::types::{EscapedFish, Plant, Rarity, now};

pub(super) fn queries(u: &str) -> Vec<String> {
    let mut q = vec![format!("SELECT * FROM placeable_state WHERE owner_entity_id = {u}")];
    // Per owned placeable: its type; its timer end (growth, or despawn for
    // drops and escaped fish); the type's catalog timer (estimate while a
    // timer row is missing); what can be done with it (stage of traps,
    // trees, sifters, …; escaped fish rewards).
    for (table, column, on) in [
        ("placeable_desc", "id", "placeable_id"),
        ("placeable_growth_timer", "entity_id", "entity_id"),
        ("placeable_growth_desc", "placeable_id", "placeable_id"),
        ("placeable_interaction_desc", "placeable_id", "placeable_id"),
    ] {
        q.push(format!("SELECT {table}.* FROM {table} JOIN placeable_state ON {table}.{column} = placeable_state.{on} WHERE placeable_state.owner_entity_id = {u}"));
    }
    q
}

/// Merge rule: placeables stay in their region (escaped fish and drops:
/// where they spawned).
pub(in crate::net) fn merge_owned(regions: &Regions) -> Option<NetEvent> {
    Some(NetEvent::Placeables(OwnedPlaceables {
        plants: regions.merge_by(|d| &d.owned.plants, |p| p.id.as_str()),
        placeables: regions.merge_by(|d| &d.owned.placeables, |p| p.id.as_str()),
        drops: regions.merge_by(|d| &d.owned.drops, |d| d.id.as_str()),
        escaped_fish: regions.merge_by(|d| &d.owned.escaped_fish, |f| f.id.as_str()),
    }))
}

impl Feed {
    /// Escaped fish: what catching it awards (interaction, from the fixed
    /// set → output items → rarity). Only fish types currently out (other
    /// placeables' outputs aren't needed).
    pub(super) fn placeables_lookups(&self, q: &mut BTreeSet<String>) {
        let fish: HashSet<i64> = self.escaped_fish_types().collect();
        let interactions = self.store.all::<PlaceableInteractionDesc>().filter(|i| i.placeable.is_some_and(|id| fish.contains(&id)));
        for id in interactions.flat_map(|i| i.outputs) {
            q.insert(format!("SELECT * FROM item_desc WHERE id = {id}"));
        }
    }

    /// Timer end per owned placeable.
    fn growth_ends(&self) -> HashMap<String, f64> {
        self.store.all::<PlaceableGrowthTimer>().filter_map(|t| Some((t.entity?, t.ends_at?))).collect()
    }

    /// What an owned placeable is ([`Owned::from_tag`]), with its type.
    fn owned_kind(&self, row: &PlaceableState) -> Option<(Owned, PlaceableDesc)> {
        let desc = self.store.by_num::<PlaceableDesc>(row.placeable?)?;
        Some((Owned::from_tag(&desc.tag), desc))
    }

    /// Placeable types of the escaped fish out now.
    fn escaped_fish_types(&self) -> impl Iterator<Item = i64> + '_ {
        self.store
            .all::<PlaceableState>()
            .filter(|row| self.owned_kind(row).is_some_and(|(o, _)| o == Owned::EscapedFish))
            .filter_map(|row| row.placeable)
    }

    /// What catching an escaped fish awards (user request): the highest
    /// rarity among the items its interaction gives; "default" (the
    /// knowledge item the One That Got Away also gives) doesn't count.
    /// None until looked up.
    fn fish_reward(&self, placeable_id: i64) -> Option<Rarity> {
        self.store
            .all::<PlaceableInteractionDesc>()
            .filter(|i| i.placeable == Some(placeable_id))
            .flat_map(|i| i.outputs)
            .filter_map(|item| self.store.by_num::<ItemDesc>(item)?.rarity)
            .filter_map(Rarity::from_tag)
            .max()
    }

    /// Everything the character owns, sorted out by tag in one pass:
    ///
    /// - Timer end: [`Self::growth_ends`].
    /// - Catalog timer: the type's growth time (the longest), and what it
    ///   grows into.
    /// - Placeables' stage ([`placeables::classify`]): the growth outcomes
    ///   and the type's interactions.
    /// - Crops' growth start and placeables' stage start are recorded when
    ///   seen switching live (not at a connection's first data, `initial`).
    pub(super) fn owned(&mut self, initial: bool) -> OwnedPlaceables {
        let now = now();
        let ends = self.growth_ends();
        let mut growth: HashMap<i64, (Vec<i64>, Option<f64>)> = HashMap::new();
        for d in self.store.all::<PlaceableGrowthDesc>() {
            let Some(id) = d.placeable else { continue };
            let g = growth.entry(id).or_default();
            g.0.extend(d.outcomes);
            g.1 = match (g.1, d.max_time) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            };
        }
        let mut interactions: HashMap<i64, Vec<Interaction>> = HashMap::new();
        for i in self.store.all::<PlaceableInteractionDesc>() {
            let Some(id) = i.placeable else { continue };
            interactions.entry(id).or_default().push(Interaction {
                verb: i.verb,
                gives_items: !i.outputs.is_empty(),
                turns_into: i.turns_into,
            });
        }
        let mut out = OwnedPlaceables::default();
        let mut growing = HashSet::new();
        let mut stage_seen = HashMap::new();
        for row in self.store.all::<PlaceableState>() {
            let Some(placeable_id) = row.placeable else { continue };
            let Some((owned, desc)) = self.owned_kind(&row) else { continue };
            let Some(name) = desc.name else { continue };
            let id = row.id;
            let ends_at = ends.get(&id).copied();
            match owned {
                Owned::EscapedFish => out.escaped_fish.push(EscapedFish { reward: self.fish_reward(placeable_id), id, name, ends_at }),
                Owned::Drop(kind) => out.drops.push(Drop { id, kind, name, ends_at }),
                Owned::Section(category) => {
                    // Same stage as before: keep when it was seen starting.
                    let started_at = match self.stage_seen.get(&id) {
                        Some((pid, at)) if *pid == placeable_id => *at,
                        _ => (!initial).then_some(now),
                    };
                    stage_seen.insert(id.clone(), (placeable_id, started_at));
                    let timer = growth.get(&placeable_id);
                    out.placeables.push(Placeable {
                        kind: placeables::kind(category, &desc.tag, &name),
                        tier: desc.tier.filter(|t| *t > 0),
                        category,
                        stage: placeables::classify(timer.map(|g| g.0.as_slice()), interactions.get(&placeable_id).map_or(&[], Vec::as_slice)),
                        ends_at,
                        started_at,
                        duration: timer.and_then(|g| g.1),
                        name,
                        id,
                    });
                }
                Owned::Crop => {
                    let started_growing_at = if name.starts_with("Growing ") {
                        growing.insert(id.clone());
                        let start = self.growing_since.get(&id).copied();
                        start.or_else(|| (!initial && !self.growing_ids.contains(&id)).then_some(now))
                    } else {
                        None
                    };
                    out.plants.push(Plant {
                        tier: desc.tier.unwrap_or(0),
                        reported_end: ends_at,
                        started_growing_at,
                        growth_duration: growth.get(&placeable_id).and_then(|g| g.1),
                        name,
                        id,
                    });
                }
            }
        }
        self.growing_since = out.plants.iter().filter_map(|p| Some((p.id.clone(), p.started_growing_at?))).collect();
        self.growing_ids = growing;
        self.stage_seen = stage_seen;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::placeables::Stage;
    use crate::net::relay::testing::update;

    #[test]
    fn drops_by_tag_with_timer() {
        let mut feed = Feed::new("7".into());
        // Catalog rows as listed live (region 14).
        feed.store.apply(&[
            update("placeable_state", &[], &["[800, 7, 5001, 0]", "[801, 7, 5002, 0]", "[802, 7, 55, 0]"]),
            update("placeable_desc", &[], &[
                r#"{"id": 5001, "name": "Sturdy Gem Geode", "tag": "Geode", "tier": 3, "description": "", "rarity": [1, {}]}"#,
                r#"{"id": 5002, "name": "Fine Animal Lure", "tag": "Animal Lure", "tier": 4, "description": "", "rarity": [1, {}]}"#,
                r#"{"id": 55, "name": "Growing Basic Embergrain", "tag": "Farmed Crop", "tier": 1, "description": "", "rarity": [1, {}]}"#,
            ]),
            update("placeable_growth_timer", &[], &["[1, [1, [1795970773000000]], 800, 9]"]),
        ]);
        let drops = feed.owned(true).drops;
        assert_eq!(drops.len(), 2);
        assert_eq!(drops.iter().find(|d| d.id == "800").map(|d| (d.kind, d.ends_at)), Some((crate::core::drops::DropKind::GemGeode, Some(1795970773.0))));
        assert_eq!(drops.iter().find(|d| d.id == "801").map(|d| (d.kind, d.ends_at)), Some((crate::core::drops::DropKind::AnimalLure, None)));
        // Not plants.
        assert_eq!(feed.owned(true).plants.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Growing Basic Embergrain"]);
    }

    #[test]
    fn escaped_fish_with_reward_and_timer() {
        let mut feed = Feed::new("7".into());
        // Rows seen live (region 14): an Azure Fleeing Fish next to a crop.
        feed.store.apply(&[
            update("placeable_state", &[], &["[900, 7, 333807239, 6]", "[901, 7, 55, 0]"]),
            update("placeable_desc", &[], &[
                r#"{"id": 333807239, "name": "Azure Fleeing Fish", "tag": "Ocean Fishing Fish", "tier": 4, "description": "", "rarity": [1, {}]}"#,
                r#"{"id": 55, "name": "Growing Basic Embergrain", "tag": "Crop", "tier": 1, "description": "", "rarity": [1, {}]}"#,
            ]),
            update("placeable_growth_timer", &[], &["[3559492, [1, [1795970773781186]], 900, 615398645]"]),
        ]);
        // Only the crop is a plant.
        assert_eq!(feed.owned(true).plants.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Growing Basic Embergrain"]);
        // Reward unknown until the interaction (fixed set) and its items
        // (lookup) are in.
        assert!(feed.stable_queries().iter().any(|q| q.starts_with("SELECT placeable_interaction_desc.*")));
        assert_eq!(feed.owned(true).escaped_fish[0].reward, None);
        feed.store.apply(&[update("placeable_interaction_desc", &[], &[
            "[1, \"Fish\", 333807239, [], [], [], [[71, 1, [0, []], [0, 0]], [72, 1, [0, []], [0, 0]]]]",
            // The crop's harvest: its items aren't looked up.
            "[2, \"Harvest\", 55, [], [], [], [[80, 1, [0, []], [0, 0]]]]",
        ])]);
        assert!(feed.wanted_lookups().contains("SELECT * FROM item_desc WHERE id = 71"));
        assert!(!feed.wanted_lookups().contains("SELECT * FROM item_desc WHERE id = 80"));
        // Clever Centro (uncommon) + a knowledge item (default).
        feed.store.apply(&[update("item_desc", &[], &[
            "[71, \"Clever Centro\", \"\", 600, 0, 0, 0, \"\", \"\", 4, \"Fleeing Ocean Fish\", [2, {}]]",
            "[72, \"Knowledge\", \"\", 0, 0, 0, 0, \"\", \"\", -1, \"Knowledge\", [0, {}]]",
        ])]);
        assert_eq!(
            feed.owned(true).escaped_fish,
            vec![EscapedFish {
                id: "900".into(),
                name: "Azure Fleeing Fish".into(),
                reward: Some(Rarity::Uncommon),
                ends_at: Some(1795970773.781186),
            }]
        );
    }

    #[test]
    fn placeables_with_stage_and_timer() {
        let mut feed = Feed::new("7".into());
        // Shapes as seen on the relay (catalog rows: objects with nested
        // arrays): a baited lobster trap (24h timer), a full sifter, an
        // empty lobster trap, a growing oak, and a growing Sagi bird
        // (not a crop, despite the name).
        feed.store.apply(&[
            update("placeable_state", &[], &[
                "[900, 7, 1463003037, 0]",
                "[901, 7, 1517062522, 0]",
                "[902, 7, 205135446, 0]",
                "[903, 7, 243750549, 0]",
                "[904, 7, 1173223928, 0]",
            ]),
            update("placeable_desc", &[], &[
                r#"{"id": 1463003037, "name": "Rough Baited Lobster Trap", "tag": "Fishing Trap", "tier": 1}"#,
                r#"{"id": 1517062522, "name": "Full Rough Sift Collector", "tag": "Sift", "tier": 1}"#,
                r#"{"id": 205135446, "name": "Rough Lobster Trap", "tag": "Fishing Trap", "tier": 1}"#,
                r#"{"id": 243750549, "name": "Fertile Oak Tree", "tag": "Plantable Tree", "tier": 1}"#,
                r#"{"id": 1173223928, "name": "Growing Sagi Bird", "tag": "Tameable Animal", "tier": 1}"#,
            ]),
            update("placeable_growth_desc", &[], &[
                r#"{"id": 1, "placeable_id": 1463003037, "time": [86400, 86400], "outcomes": [], "show_time_left": true, "outcomes_v_2": [0, [[1, 385326325, 0, 0]]]}"#,
                r#"{"id": 2, "placeable_id": 243750549, "time": [28800, 28800], "outcomes": [], "show_time_left": true, "outcomes_v_2": [0, [[1, 1765393573, 0, 0]]]}"#,
                r#"{"id": 3, "placeable_id": 1173223928, "time": [10, 15], "outcomes": [], "show_time_left": true, "outcomes_v_2": [0, [[60, 2141280508, 0, 0], [40, 1831837613, 0, 0]]]}"#,
            ]),
            update("placeable_interaction_desc", &[], &[
                // Collect (items) → back to an empty collector.
                "[10, \"Collect\", 1517062522, [], [], [], [[108963576, 1, [0, []], [0, 0]]], [], [], [], 1, 0, 0, 2, false, 1, 0, 0, 0, [0, [[1, 1279154519, 0, 0]]]]",
                // Bait (no items) → baited; Collect = pick the trap up.
                "[11, \"Bait\", 205135446, [], [], [[1110003, 1, [0, []], 0, 1]], [], [], [], [], 1, 0, 0, 2, false, 1, 0, 0, 0, [0, [[1, 1463003037, 0, 0]]]]",
                "[12, \"Collect\", 205135446, [], [], [], [[1086852180, 1, [0, []], [0, 0]]], [], [], [], 1, 0, 0, 2, false, 1, 0, 0, 0, [0, []]]",
                // A growing oak can be chopped already.
                "[13, \"Chop\", 243750549, [], [], [], [[2061127180, 1, [0, []], [0, 0]]], [], [], [], 1, 0, 0, 2, false, 1, 0, 0, 0, [0, []]]",
            ]),
            update("placeable_growth_timer", &[], &["[1, [1, [1795970773781186]], 900, 1]"]),
        ]);
        assert!(feed.owned(true).plants.is_empty());
        let mut list = feed.owned(true).placeables;
        list.sort_by(|a, b| a.id.cmp(&b.id));
        let got: Vec<(&str, &str, Option<i64>, &Stage, Option<f64>)> =
            list.iter().map(|p| (p.id.as_str(), p.kind.as_str(), p.tier, &p.stage, p.ends_at)).collect();
        assert_eq!(
            got,
            [
                ("900", "Lobster Trap", Some(1), &Stage::Growing, Some(1795970773.781186)),
                ("901", "Sifter", Some(1), &Stage::Ready("Collect".into()), None),
                ("902", "Lobster Trap", Some(1), &Stage::Needs("Bait".into()), None),
                ("903", "Oak", Some(1), &Stage::Growing, None),
                ("904", "Sagi Bird", Some(1), &Stage::Growing, None),
            ]
        );
        assert_eq!(list[0].duration, Some(86400.0));
        assert_eq!(list[4].category, placeables::Category::Animals);
        // First data: start unknown. A stage change seen live: start = now.
        assert_eq!(list[3].started_at, None);
        feed.store.apply(&[update("placeable_state", &["[903, 7, 243750549, 0]"], &["[903, 7, 1765393573, 0]"])]);
        feed.store.apply(&[
            update("placeable_desc", &[], &[
                r#"{"id": 1765393573, "name": "Fertile Mature Oak Tree", "tag": "Plantable Tree", "tier": 1}"#,
            ]),
            update("placeable_interaction_desc", &[], &[
                "[14, \"Chop\", 1765393573, [], [], [], [[2061127180, 1, [0, []], [0, 0]]], [], [], [], 1, 0, 0, 2, false, 1, 0, 0, 0, [0, []]]",
            ]),
        ]);
        let oak = feed.owned(false).placeables.into_iter().find(|p| p.id == "903").unwrap();
        assert_eq!((oak.kind.as_str(), &oak.stage), ("Oak", &Stage::Ready("Chop".into())));
        assert!(oak.started_at.is_some());
    }
}
