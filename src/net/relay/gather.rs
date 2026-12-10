//! The resource the player last hit (gathering section, "Resource
//! depleted"): its health, type, in-game timer, and a prospecting prize's
//! attempts left.

use std::collections::BTreeSet;

use super::Feed;
use super::tables::{
    CrumbTrailContributionLockState, ExtractOutcomeState, ExtractionRecipeDesc, ProspectingDesc, ProspectingState,
    ResourceDesc, ResourceGrowthRecipeDesc, ResourceGrowthTimer, ResourceHealthState, ResourceState,
};
use crate::core::types::Gather;

pub(super) fn queries(u: &str) -> Vec<String> {
    let mut q = vec![format!("SELECT * FROM extract_outcome_state WHERE entity_id = {u}")];
    // The joins follow the target, so they only ever hold its rows.
    // `crumb_trail_contribution_lock_state` marks a prospecting prize
    // (Argent Ore, …): its attempts come from `prospecting_state`.
    for table in ["resource_state", "resource_health_state", "resource_growth_timer", "crumb_trail_contribution_lock_state"] {
        q.push(format!("SELECT {table}.* FROM {table} JOIN extract_outcome_state ON {table}.entity_id = extract_outcome_state.target_entity_id WHERE extract_outcome_state.entity_id = {u}"));
    }
    q
}

impl Feed {
    /// The target's type (name, max health, tier), its extraction recipe
    /// (→ skill) and its timer's growth recipe (→ timer duration). One
    /// target at a time (read by id: the slayer's den lookups add other
    /// `resource_state` rows).
    pub(super) fn gather_lookups(&self, q: &mut BTreeSet<String>) {
        let target = self.store.all::<ExtractOutcomeState>().next().and_then(|o| o.target);
        if let Some(id) = target.and_then(|t| self.store.by_id::<ResourceState>(&t)).and_then(|r| r.resource) {
            q.insert(format!("SELECT * FROM resource_desc WHERE id = {id}"));
            q.insert(format!("SELECT * FROM extraction_recipe_desc WHERE resource_id = {id}"));
        }
        for id in self.store.all::<ResourceGrowthTimer>().filter_map(|t| t.recipe) {
            q.insert(format!("SELECT * FROM resource_growth_recipe_desc WHERE id = {id}"));
        }
    }

    /// The resource last hit. A used-up resource's rows are deleted: while
    /// the player's last hit still points at it, the last seen state is
    /// kept with health 0 (that's how it "dies"). None while its type
    /// isn't looked up yet, or for a target this feed never saw alive
    /// (e.g. right after traveling).
    pub(super) fn gather(&mut self) -> Option<Gather> {
        let outcome = self.store.all::<ExtractOutcomeState>().next()?;
        let target = outcome.target?;
        let last_hit_at = outcome.last_hit_at?;
        match self.live_gather(&target, last_hit_at) {
            Some(g) => {
                self.last_gather = Some(g.clone());
                Some(g)
            }
            None => {
                let last = self.last_gather.as_ref().filter(|g| g.target == target)?;
                let attempts = last.attempts.map(|(_, earned)| (0, earned));
                Some(Gather { health: Some(0.0), attempts, last_hit_at, ..last.clone() })
            }
        }
    }

    fn live_gather(&self, target: &str, last_hit_at: f64) -> Option<Gather> {
        let resource_id = self.store.by_id::<ResourceState>(target)?.resource?;
        let desc = self.store.by_num::<ResourceDesc>(resource_id)?;
        let skill = self.store.all::<ExtractionRecipeDesc>().find(|r| r.resource == Some(resource_id)).and_then(|r| r.skill);
        let timer = self.store.all::<ResourceGrowthTimer>().find(|t| t.entity.as_deref() == Some(target));
        let timer_duration = timer
            .as_ref()
            .and_then(|t| t.recipe)
            .and_then(|id| self.store.by_num::<ResourceGrowthRecipeDesc>(id))
            .and_then(|r| r.max_time);
        Some(Gather {
            target: target.to_string(),
            name: desc.name.unwrap_or_else(|| "Resource".into()),
            tier: desc.tier,
            skill,
            health: self.store.by_id::<ResourceHealthState>(target).and_then(|h| h.health),
            max_health: desc.max_health,
            ends_at: timer.and_then(|t| t.ends_at),
            timer_duration,
            attempts: self.prize_attempts(target),
            last_hit_at,
        })
    }

    /// Attempts left on a prospecting prize (user request: Argent Ore
    /// "doesn't use health of the resource but some amount of attempts").
    /// The prize resource has a `crumb_trail_contribution_lock_state` row;
    /// its health stays at max (`ignore_damage`). What the player can
    /// still take is their `prospecting_state.contribution` for that
    /// trail: earned per step found (`prospecting_desc`; Argent Ore 3) and
    /// one less per hit; the row is deleted when it reaches 0 (seen live).
    /// So no row for the prize's trail (used up, or a new search started)
    /// = 0 left. Earned = steps found × per step, at least the most seen
    /// for this target.
    fn prize_attempts(&self, target: &str) -> Option<(i64, i64)> {
        let trail = self.store.by_id::<CrumbTrailContributionLockState>(target)?.trail?;
        let seen = self.last_gather.as_ref().filter(|g| g.target == target).and_then(|g| g.attempts).map_or(0, |a| a.1);
        let Some(search) = self.store.all::<ProspectingState>().find(|p| p.trail.as_ref() == Some(&trail)) else {
            return Some((0, seen));
        };
        let left = search.contribution.unwrap_or(0).max(0);
        let per_step = search.prospecting.and_then(|id| self.store.by_num::<ProspectingDesc>(id)).and_then(|d| d.per_step).unwrap_or(0);
        let found = search.completed.unwrap_or(0);
        Some((left, (found * per_step).max(left).max(seen)))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::net::relay::testing::{sent, update};

    #[test]
    fn lookups_follow_the_current_target_only() {
        let mut feed = Feed::new("7".into());
        // Gathering a Young Beech Tree (resource 12); a den the slayer
        // looked up (not the target) doesn't count.
        feed.store.apply(&[
            update("extract_outcome_state", &[], &["[7, 100, [0], 1, false]"]),
            update("resource_state", &[], &["[100, 12, 0]", "[900, 2145270439, 0]"]),
        ]);
        assert_eq!(
            sent(feed.sync_lookups()),
            ["+SELECT * FROM extraction_recipe_desc WHERE resource_id = 12", "+SELECT * FROM resource_desc WHERE id = 12"]
        );
        assert_eq!(feed.pending.len(), 2);
        // Another tree of the same type: nothing to send.
        feed.store.apply(&[
            update("extract_outcome_state", &["[7, 100, [0], 1, false]"], &["[7, 101, [0], 1, false]"]),
            update("resource_state", &["[100, 12, 0]"], &["[101, 12, 0]"]),
        ]);
        assert!(feed.sync_lookups().is_empty());
        // A different type: the old lookups go, the new ones come.
        feed.store.apply(&[
            update("extract_outcome_state", &["[7, 101, [0], 1, false]"], &["[7, 102, [0], 1, false]"]),
            update("resource_state", &["[101, 12, 0]"], &["[102, 19, 0]"]),
        ]);
        let mut changes = sent(feed.sync_lookups());
        changes.sort();
        assert_eq!(
            changes,
            [
                "+SELECT * FROM extraction_recipe_desc WHERE resource_id = 19",
                "+SELECT * FROM resource_desc WHERE id = 19",
                "-2",
                "-3"
            ]
        );
        // Used up (rows deleted): nothing tracked anymore.
        feed.store.apply(&[update("resource_state", &["[102, 19, 0]"], &[])]);
        assert_eq!(sent(feed.sync_lookups()).len(), 2);
        assert!(feed.lookups.is_empty() && feed.pending.is_empty());
    }

    #[test]
    fn prize_attempts_count_down() {
        let mut feed = Feed::new("7".into());
        // Argent Ore prize of trail 9 (live shapes, region 19): 12 steps
        // found × 3 per step, two hits taken.
        let mut desc = vec![json!(126942728), json!("Argent Ore Prospecting")];
        desc.resize(21, json!(0));
        desc.push(json!(3));
        let desc = Value::Array(desc).to_string();
        feed.store.apply(&[
            update("extract_outcome_state", &[], &["[7, 100, [1796302547255619], 73, true]"]),
            update("resource_state", &[], &["[100, 1740106662, 4]"]),
            update("resource_health_state", &[], &["[100, 250000]"]),
            update("resource_desc", &[], &[r#"[1740106662, "Argent Ore", "", false, 250000]"#]),
            update("crumb_trail_contribution_lock_state", &[], &["[100, 9]"]),
            update("prospecting_desc", &[], &[desc.as_str()]),
            update("prospecting_state", &[], &["[7, 126942728, 9, 12, 12, 13, [0.0], [1796302500000000], 34, 0.0]"]),
        ]);
        let g = feed.gather().unwrap();
        assert_eq!(g.attempts, Some((34, 36)));
        assert_eq!(g.bar(0.0).unwrap().1, "34 left");
        // Used up: the prospecting row is deleted, the resource stays.
        feed.store.apply(&[update("prospecting_state", &["[7, 126942728, 9, 12, 12, 13, [0.0], [1796302500000000], 34, 0.0]"], &[])]);
        let g = feed.gather().unwrap();
        assert_eq!(g.attempts, Some((0, 36)));
        assert!(g.is_dead(0.0));
        // A new search started: still none left on the old prize.
        feed.store.apply(&[update("prospecting_state", &[], &["[7, 126942728, 10, 0, 0, 12, [0.0], [1796302600000000], 0, 60.0]"])]);
        assert_eq!(feed.gather().unwrap().attempts, Some((0, 36)));
        // An ordinary resource has none.
        feed.store.apply(&[update("crumb_trail_contribution_lock_state", &["[100, 9]"], &[])]);
        assert_eq!(feed.gather().unwrap().attempts, None);
    }
}
