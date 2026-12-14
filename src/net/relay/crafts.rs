//! Active crafts (the character's own and the ones they help with) and
//! passive crafts, with their recipes, items, buildings and claims.

use std::collections::{BTreeSet, HashSet};

use super::{Feed, Regions};
use crate::net::NetEvent;
use super::tables::{
    BuildingState, ClaimState, CraftingRecipeDesc, ItemDesc, LocationState, PassiveCraftState, PlayerActionState,
    ProgressiveActionState,
};
use crate::core::trackers::PassiveCraftTracker;
use crate::core::types::{CraftInfo, OVERWORLD, PassiveCraft, Site, now};

/// Another player's craft the character worked on stays tracked this long
/// after their last action on it (user request: alerts and the progress
/// bar for crafts you help with).
pub(super) const HELPED_KEEP: f64 = 30.0 * 60.0;

pub(super) fn queries(u: &str) -> Vec<String> {
    let mut q = Vec::new();
    // Passive crafts and active crafts (progress, recipe, count), each
    // with its recipe, building (→ name, claim) and where the building
    // stands (claim hover text).
    for (table, owner, recipe, building) in [
        ("passive_craft_state", "owner_entity_id", "recipe_id", "building_entity_id"),
        ("progressive_action_state", "owner_entity_id", "recipe_id", "building_entity_id"),
    ] {
        q.push(format!("SELECT * FROM {table} WHERE {owner} = {u}"));
        q.push(format!("SELECT crafting_recipe_desc.* FROM crafting_recipe_desc JOIN {table} ON crafting_recipe_desc.id = {table}.{recipe} WHERE {table}.{owner} = {u}"));
        for joined in ["building_state", "location_state"] {
            q.push(format!("SELECT {joined}.* FROM {joined} JOIN {table} ON {joined}.entity_id = {table}.{building} WHERE {table}.{owner} = {u}"));
        }
    }
    // The player's current / last action per layer (crafting: target =
    // building, recipe): finds crafts of other players they help with.
    q.push(format!("SELECT * FROM player_action_state WHERE entity_id = {u}"));
    q
}

/// Merge rule: crafting stations stay in their region.
pub(in crate::net) fn merge_crafts(regions: &Regions) -> Option<NetEvent> {
    Some(NetEvent::RelayCrafts(regions.merge_by(|d| &d.crafts, |c| c.id.as_str())))
}

/// Merge rule: crafting stations stay in their region.
pub(in crate::net) fn merge_passive(regions: &Regions) -> Option<NetEvent> {
    Some(NetEvent::RelayPassiveCrafts(regions.merge_by(|d| &d.passive, |c| c.id.as_str())))
}

impl Feed {
    /// Crafted item names; the crafts at the building the player acts on
    /// (another player's craft they help with) and, for the ones found
    /// that way, the craft, its recipe, building and position (the fixed
    /// set only has the character's own); the crafting buildings' claims
    /// (3-table joins are refused, so a lookup per claim).
    pub(super) fn crafts_lookups(&self, q: &mut BTreeSet<String>) {
        for id in self.store.all::<CraftingRecipeDesc>().filter_map(|r| r.crafted_item) {
            q.insert(format!("SELECT * FROM item_desc WHERE id = {id}"));
        }
        for (building, _, _) in self.recent_actions() {
            q.insert(format!("SELECT * FROM progressive_action_state WHERE building_entity_id = {building}"));
        }
        for id in self.helped.keys() {
            q.insert(format!("SELECT * FROM progressive_action_state WHERE entity_id = {id}"));
            if let Some(craft) = self.store.by_id::<ProgressiveActionState>(id) {
                if let Some(recipe) = craft.recipe {
                    q.insert(format!("SELECT * FROM crafting_recipe_desc WHERE id = {recipe}"));
                }
                if let Some(building) = craft.building {
                    q.insert(format!("SELECT * FROM building_state WHERE entity_id = {building}"));
                    q.insert(format!("SELECT * FROM location_state WHERE entity_id = {building}"));
                }
            }
        }
        // Not the dungeons' buildings.
        let active = self.tracked_crafts().filter_map(|c| c.building);
        let passive = self.store.all::<PassiveCraftState>().filter_map(|c| c.building);
        let buildings: HashSet<String> = active.chain(passive).collect();
        for b in buildings {
            if let Some(claim) = self.store.by_id::<BuildingState>(&b).and_then(|b| b.claim) {
                q.insert(format!("SELECT * FROM claim_state WHERE entity_id = {claim}"));
            }
        }
    }

    /// The player's actions in the last [`HELPED_KEEP`]: (target, recipe,
    /// start in seconds).
    fn recent_actions(&self) -> Vec<(String, i64, f64)> {
        let now = now();
        self.store
            .all::<PlayerActionState>()
            .filter_map(|a| Some((a.target?, a.recipe?, a.start?)))
            .filter(|(target, _, start)| target != "0" && now - start <= HELPED_KEEP)
            .collect()
    }

    /// Crafts of other players the character works on (user request: the
    /// relay only lists a craft under its owner; others can help). A
    /// craft at the building of the player's action with the action's
    /// recipe, owned by someone else, unless the player has a craft of
    /// that recipe there themselves (then it's theirs they're working on;
    /// the relay doesn't say whose craft an action hits). Kept
    /// [`HELPED_KEEP`] after the last action on it, so the finish alert
    /// and progress bar keep working between sessions of work.
    pub(super) fn update_helped(&mut self) {
        let now = now();
        let mut found = Vec::new();
        for (building, recipe, start) in self.recent_actions() {
            let here: Vec<ProgressiveActionState> = self
                .store
                .all::<ProgressiveActionState>()
                .filter(|c| c.building.as_ref() == Some(&building) && c.recipe == Some(recipe))
                .collect();
            if here.iter().any(|c| c.owner.as_ref() == Some(&self.user)) {
                continue;
            }
            found.extend(here.into_iter().map(|c| (c.id, start)));
        }
        for (id, start) in found {
            let at = self.helped.entry(id).or_insert(start);
            *at = at.max(start);
        }
        self.helped.retain(|_, at| now - *at <= HELPED_KEEP);
    }

    /// The character's own crafts and the ones they help with (the
    /// lookups also bring other players' crafts at that building).
    fn tracked_crafts(&self) -> impl Iterator<Item = ProgressiveActionState> + '_ {
        self.store
            .all::<ProgressiveActionState>()
            .filter(move |c| c.owner.as_ref() == Some(&self.user) || self.helped.contains_key(&c.id))
    }

    /// Claim and overworld position of a crafting building.
    fn site(&self, building: Option<&str>) -> Site {
        let Some(building) = building else { return Site::default() };
        let claim_id = self.store.by_id::<BuildingState>(building).and_then(|b| b.claim);
        let claim = claim_id.as_ref().and_then(|c| self.store.by_id::<ClaimState>(c)).and_then(|c| c.name);
        let location = self
            .store
            .by_id::<LocationState>(building)
            .filter(|l| l.dimension == Some(OVERWORLD))
            .and_then(|l| Some((l.x?, l.z?)));
        Site { claim_id, claim, location }
    }

    /// The item a recipe makes: its name and kind (tag, tier).
    fn crafted(&self, recipe: Option<&CraftingRecipeDesc>) -> (Option<String>, Option<String>, Option<i64>) {
        match recipe.and_then(|r| r.crafted_item).and_then(|id| self.store.by_num::<ItemDesc>(id)) {
            Some(item) => (item.name, item.tag, item.tier),
            None => (None, None, None),
        }
    }

    /// Active crafts. Total = recipe `actions_required` × craft_count
    /// (matches REST `totalActionsRequired`).
    pub(super) fn crafts(&self) -> Vec<CraftInfo> {
        // The player's latest action (any layer): (target, recipe).
        let latest = self
            .store
            .all::<PlayerActionState>()
            .filter_map(|a| Some((a.target?, a.recipe?, a.start?)))
            .max_by(|a, b| a.2.total_cmp(&b.2))
            .map(|(target, recipe, _)| (target, recipe));
        self.tracked_crafts()
            .map(|craft| {
                let recipe = craft.recipe.and_then(|r| self.store.by_num::<CraftingRecipeDesc>(r));
                let (item_name, kind, tier) = self.crafted(recipe.as_ref());
                let progress = craft.progress.unwrap_or(0);
                let total = recipe.as_ref().and_then(|r| r.actions_required).unwrap_or(0) * craft.count.unwrap_or(1);
                CraftInfo {
                    name: PassiveCraftTracker::display_name(recipe.as_ref().and_then(|r| r.name.as_deref()), item_name.as_deref()),
                    building: craft.building.as_deref().and_then(|b| self.building_name(b)),
                    progress,
                    total,
                    completed: progress >= total,
                    kind,
                    tier,
                    skill: recipe.as_ref().and_then(|r| r.skill),
                    site: self.site(craft.building.as_deref()),
                    own: craft.owner.as_ref() == Some(&self.user),
                    targeted: latest.as_ref().is_some_and(|(target, recipe)| {
                        craft.building.as_ref() == Some(target) && craft.recipe == Some(*recipe)
                    }),
                    id: craft.id,
                }
            })
            // Recipe not loaded yet: total unknown (0 would look finished).
            .filter(|c| c.total > 0)
            .collect()
    }

    pub(super) fn passive_crafts(&self) -> Vec<PassiveCraft> {
        self.store
            .all::<PassiveCraftState>()
            .map(|craft| {
                let recipe = craft.recipe.and_then(|r| self.store.by_num::<CraftingRecipeDesc>(r));
                let (item_name, kind, tier) = self.crafted(recipe.as_ref());
                // status: 0 Queued, 1 Processing, 2 Complete.
                PassiveCraft {
                    name: PassiveCraftTracker::display_name(recipe.as_ref().and_then(|r| r.name.as_deref()), item_name.as_deref()),
                    building: craft.building.as_deref().and_then(|b| self.building_name(b)).unwrap_or_else(|| "Building".into()),
                    // Queued: not started; end unknown until Processing.
                    started_at: if craft.status == Some(0) { None } else { craft.timestamp },
                    reported_complete: craft.status == Some(2),
                    duration: recipe.as_ref().and_then(|r| r.duration),
                    kind,
                    tier,
                    site: self.site(craft.building.as_deref()),
                    id: craft.id,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::relay::testing::{sent, update};

    #[test]
    fn follows_crafts_the_player_helps_with() {
        let mut feed = Feed::new("7".into());
        let action = |at_ms: f64, building: i64, recipe: i64| {
            format!("[1, 224254, 7, {at_ms}, 850, [0, {building}], [0, {recipe}], [20, {{}}], [0, {{}}], [3, {{}}], false, true, 0, 0, 0]")
        };
        let now_ms = now() * 1000.0;
        // Crafting recipe 9 at building 500: its crafts get looked up.
        feed.store.apply(&[update("player_action_state", &[], &[&action(now_ms, 500, 9)])]);
        let sent_now = sent(feed.sync_lookups());
        assert!(sent_now.contains(&"+SELECT * FROM progressive_action_state WHERE building_entity_id = 500".to_string()), "{sent_now:?}");
        // There: someone's recipe 9 craft (61), another recipe (62), and
        // the player's own craft elsewhere (60).
        feed.store.apply(&[update("progressive_action_state", &[], &[
            "[60, 400, 25, 5, 3, 1, 0, 7, [0], 0]",
            "[61, 500, 25, 10, 9, 4, 0, 8, [0], 0]",
            "[62, 500, 25, 10, 4, 4, 0, 8, [0], 0]",
        ])]);
        let sent_now = sent(feed.sync_lookups());
        assert!(sent_now.contains(&"+SELECT * FROM progressive_action_state WHERE entity_id = 61".to_string()), "{sent_now:?}");
        assert!(sent_now.contains(&"+SELECT * FROM crafting_recipe_desc WHERE id = 9".to_string()));
        let tracked = |feed: &Feed| {
            let mut ids: Vec<String> = feed.tracked_crafts().map(|c| c.id).collect();
            ids.sort();
            ids
        };
        assert_eq!(tracked(&feed), ["60", "61"]);
        // Kept after moving on to something else, until HELPED_KEEP.
        feed.store.apply(&[update("player_action_state", &[&action(now_ms, 500, 9)], &[&action(now_ms, 900, 1)])]);
        feed.sync_lookups();
        assert_eq!(tracked(&feed), ["60", "61"]);
        feed.helped.insert("61".into(), now() - HELPED_KEEP - 1.0);
        feed.sync_lookups();
        assert_eq!(tracked(&feed), ["60"]);

        // The player has a recipe 9 craft at that building too: theirs.
        let mut feed = Feed::new("7".into());
        feed.store.apply(&[
            update("player_action_state", &[], &[&action(now_ms, 500, 9)]),
            update("progressive_action_state", &[], &["[61, 500, 25, 10, 9, 4, 0, 8, [0], 0]", "[63, 500, 25, 1, 9, 4, 0, 7, [0], 0]"]),
        ]);
        feed.sync_lookups();
        assert_eq!(tracked(&feed), ["63"]);
        // An old action (app started long after) finds nothing.
        let mut feed = Feed::new("7".into());
        feed.store.apply(&[
            update("player_action_state", &[], &[&action(now_ms - (HELPED_KEEP + 60.0) * 1000.0, 500, 9)]),
            update("progressive_action_state", &[], &["[61, 500, 25, 10, 9, 4, 0, 8, [0], 0]"]),
        ]);
        assert!(feed.sync_lookups().is_empty());
        assert!(tracked(&feed).is_empty());
    }
}
