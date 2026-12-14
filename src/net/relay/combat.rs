//! The DPS meter's data: every player's contribution to the enemies being
//! fought, the enemies' names, health, aggro lists and windups, and the
//! character's claim mates (the meter's filter).

use std::collections::{BTreeMap, BTreeSet};

use super::{Feed, Regions};
use crate::net::NetEvent;
use super::tables::{
    AttackTimer, ClaimMemberState, CombatActionDesc, ContributionState, EnemyDesc, EnemyState, HealthState, ThreatState,
};
use crate::core::combat::{Cast, Contribution, Fight, Threat};
use crate::core::types::OVERWORLD;

pub(super) fn queries(u: &str) -> Vec<String> {
    vec![
        // Everyone sharing a claim with the character (rows live in the
        // claim's region).
        format!("SELECT m2.* FROM claim_member_state m2 JOIN claim_member_state m ON m2.claim_entity_id = m.claim_entity_id WHERE m.player_entity_id = {u}"),
        // Every player's contribution to the enemies the character has hit
        // (deleted when the enemy dies).
        format!("SELECT c2.* FROM contribution_state c2 JOIN contribution_state c ON c2.enemy_entity_id = c.enemy_entity_id WHERE c.player_entity_id = {u}"),
    ]
}

/// Merge rule: claim members live in the claim's region.
pub(in crate::net) fn merge_claim_mates(regions: &Regions) -> Option<NetEvent> {
    Some(NetEvent::ClaimMates(regions.merge_by(|d| &d.claim_mates, |m| m.as_str())))
}

/// Merge rule: enemies stay in their region (the dungeon's).
pub(in crate::net) fn merge_fights(regions: &Regions) -> Option<NetEvent> {
    Some(NetEvent::Fights(regions.merge_by(|d| &d.fights, |f| f.enemy.as_str())))
}

impl Feed {
    /// Inside a dungeon room (or any interior), every fight there, so the
    /// boss is seen from the pull, not only from the player's first hit.
    /// Then per enemy its type, health, aggro list and windups; per type
    /// its name and max health; per action its name and windup; players'
    /// names (fighters, pullers, targets).
    pub(super) fn combat_lookups(&self, q: &mut BTreeSet<String>) {
        if let Some(d) = self.position().map(|p| p.dimension).filter(|d| *d != OVERWORLD) {
            q.insert(format!("SELECT contribution_state.* FROM contribution_state JOIN mobile_entity_state ON contribution_state.enemy_entity_id = mobile_entity_state.entity_id WHERE mobile_entity_state.dimension = {d}"));
        }
        let mut players = BTreeSet::new();
        for c in self.store.all::<ContributionState>() {
            if let Some(enemy) = c.enemy {
                q.insert(format!("SELECT * FROM enemy_state WHERE entity_id = {enemy}"));
                q.insert(format!("SELECT * FROM health_state WHERE entity_id = {enemy}"));
                q.insert(format!("SELECT * FROM threat_state WHERE owner_entity_id = {enemy}"));
                q.insert(format!("SELECT * FROM attack_timer WHERE attacker_entity_id = {enemy}"));
            }
            players.extend(c.player);
        }
        for t in self.store.all::<AttackTimer>() {
            if let Some(action) = t.action {
                q.insert(format!("SELECT * FROM combat_action_desc WHERE id = {action}"));
            }
            // Self-casts have no target worth naming.
            players.extend(t.defender.filter(|d| Some(d) != t.attacker.as_ref()));
        }
        // The puller may not have hit it.
        players.extend(self.store.all::<ThreatState>().filter_map(|t| t.target));
        players.remove(&self.user);
        for player in players {
            q.insert(format!("SELECT * FROM player_username_state WHERE entity_id = {player}"));
        }
        for kind in self.store.all::<EnemyState>().filter_map(|e| e.enemy_type) {
            q.insert(format!("SELECT * FROM enemy_desc WHERE enemy_type = {kind}"));
        }
    }

    /// Players sharing a claim with the character, the character included.
    pub(super) fn claim_mates(&self) -> Vec<String> {
        self.store.all::<ClaimMemberState>().filter_map(|m| m.player).collect()
    }

    /// Enemies being fought, for the DPS meter.
    pub(super) fn fights(&self) -> Vec<Fight> {
        let mut fights: BTreeMap<String, Fight> = BTreeMap::new();
        for c in self.store.all::<ContributionState>() {
            let (Some(player), Some(enemy), Some(value)) = (c.player, c.enemy, c.value) else { continue };
            let fight = fights.entry(enemy.clone()).or_insert_with(|| {
                let kind = self.store.by_id::<EnemyState>(&enemy).and_then(|e| e.enemy_type);
                let desc = kind.and_then(|kind| self.store.by_num::<EnemyDesc>(kind));
                Fight {
                    kind,
                    name: desc.as_ref().and_then(|d| d.name.clone()),
                    max_health: desc.and_then(|d| d.max_health),
                    health: self.store.by_id::<HealthState>(&enemy).and_then(|h| h.health),
                    enemy,
                    contributions: Vec::new(),
                    threat: Vec::new(),
                    casts: Vec::new(),
                }
            });
            let name = self.player_name(&player);
            fight.contributions.push(Contribution { row: c.row.unwrap_or(i64::MAX), player, name, value });
        }
        for t in self.store.all::<ThreatState>() {
            let (Some(row), Some(owner), Some(player)) = (t.row, t.owner, t.target) else { continue };
            if let Some(fight) = fights.get_mut(&owner) {
                let name = self.player_name(&player);
                fight.threat.push(Threat { row, player, name, threat: t.threat.unwrap_or(0.0) });
            }
        }
        for t in self.store.all::<AttackTimer>() {
            let (Some(attacker), Some(lands_at)) = (t.attacker, t.lands_at) else { continue };
            let Some(fight) = fights.get_mut(&attacker) else { continue };
            let desc = self.store.all::<CombatActionDesc>().find(|d| d.id == t.action);
            let target = t.defender.filter(|d| *d != attacker);
            fight.casts.push(Cast {
                name: desc.as_ref().and_then(|d| d.name.clone()),
                lands_at,
                lead_in: desc.and_then(|d| d.lead_in),
                target_name: target.as_deref().and_then(|t| self.player_name(t)),
                target,
            });
        }
        fights.into_values().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::relay::testing::update;

    #[test]
    fn fights_with_names_and_max_health() {
        let mut feed = Feed::new("7".into());
        feed.store.apply(&[
            // Inside a dungeon room (dimension 382).
            update("mobile_entity_state", &[], &["[7, 1, 1700000000000, 3502, 49000, 3502, 49000, 382, false, 0, 0, 0]"]),
            update("health_state", &[], &["[7, [0], 300.0, 0]", "[50, [0], 2000.0, 0]"]),
            // Seen live: contribution in ‰ of max health.
            update("contribution_state", &[], &["[1, 7, 50, 120.5]", "[2, 9, 50, 80.0]"]),
            update("enemy_state", &[], &["[50, 0, 0, [5, {}], [0], [61, {}]]"]),
            update("enemy_desc", &[], &["[61, \"Starseeker Captain\", 0, 0, [], \"\", 0, 0, 1.0, 0, 0, 0, 2500]"]),
            update("player_username_state", &[], &["[9, \"Other\"]", "[8, \"Puller\"]"]),
            // Aggro list: 8 walked into range first (threat 0), never hit it.
            update("threat_state", &[], &["[100, 50, 8, 0.0]", "[101, 50, 9, 60.0]"]),
        ]);
        let wanted = feed.wanted_lookups();
        for q in [
            "SELECT contribution_state.* FROM contribution_state JOIN mobile_entity_state ON contribution_state.enemy_entity_id = mobile_entity_state.entity_id WHERE mobile_entity_state.dimension = 382",
            "SELECT * FROM enemy_state WHERE entity_id = 50",
            "SELECT * FROM health_state WHERE entity_id = 50",
            "SELECT * FROM enemy_desc WHERE enemy_type = 61",
            "SELECT * FROM player_username_state WHERE entity_id = 9",
            "SELECT * FROM threat_state WHERE owner_entity_id = 50",
            "SELECT * FROM player_username_state WHERE entity_id = 8",
        ] {
            assert!(wanted.contains(q), "{q}");
        }
        assert!(!wanted.contains("SELECT * FROM player_username_state WHERE entity_id = 7"));
        let fights = feed.fights();
        assert_eq!(fights.len(), 1);
        let f = &fights[0];
        assert_eq!((f.name.as_deref(), f.max_health, f.health), (Some("Starseeker Captain"), Some(2500.0), Some(2000.0)));
        assert_eq!(f.kind, Some(61));
        let t: Vec<_> = f.threat.iter().map(|t| (t.row, t.player.as_str(), t.name.as_deref())).collect();
        assert!(t.contains(&(100, "8", Some("Puller"))) && t.len() == 2, "{t:?}");
        assert_eq!(f.contributions.iter().map(|c| c.row).min(), Some(1));
        let mut c: Vec<_> = f.contributions.iter().map(|c| (c.player.as_str(), c.name.as_deref(), c.value)).collect();
        c.sort_by(|a, b| a.0.cmp(b.0));
        assert_eq!(c, [("7", None, 120.5), ("9", Some("Other"), 80.0)]);
        assert_eq!(feed.in_dungeon(), Some(false));
        feed.store.apply(&[update("combat_dimension_state", &[], &["[382]"])]);
        assert_eq!(feed.in_dungeon(), Some(true));
        // The player's own health isn't the enemy's.
        assert_eq!(feed.health(), Some(300.0));
        // Windups: the enemy's attack timers, named by the action (row
        // shapes as seen live), aimed at a player.
        assert!(feed.wanted_lookups().contains("SELECT * FROM attack_timer WHERE attacker_entity_id = 50"));
        feed.store.apply(&[update("attack_timer", &[], &["[1206240, [1, [1700000005000000]], 50, 9, 3, [2, []], [1, []]]"])]);
        let wanted = feed.wanted_lookups();
        assert!(wanted.contains("SELECT * FROM combat_action_desc WHERE id = 3"));
        feed.store.apply(&[update("combat_action_desc", &[], &["[\"Bite\", 3, false, 1, 5.0, true, [], 0.7, 0.0]"])]);
        let casts = &feed.fights()[0].casts;
        assert_eq!(
            casts,
            &[Cast { name: Some("Bite".into()), lands_at: 1700000005.0, lead_in: Some(0.7), target: Some("9".into()), target_name: Some("Other".into()) }]
        );
    }

    #[test]
    fn claim_mates_include_the_character() {
        let mut feed = Feed::new("7".into());
        feed.store.apply(&[update("claim_member_state", &[], &[
            "[1, 500, 7, \"Me\", true, true, false, false]",
            "[2, 500, 9, \"Mate\", true, false, false, false]",
        ])]);
        let mut mates = feed.claim_mates();
        mates.sort();
        assert_eq!(mates, ["7", "9"]);
    }
}
