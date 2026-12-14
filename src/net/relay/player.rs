//! The character's own rows: food buffs, stats, health, position, online
//! status, XP, stamina, satiation, name. They move with the player (live
//! in the region the player is in; the hub picks that region's).

use std::collections::HashMap;

use super::{Feed, Regions};
use crate::net::{NetEvent, RelayPlayer};
use super::tables::{
    ActiveBuffState, BuffDesc, CharacterStatsState, ExperienceState, HealthState, MobileEntityState, PlayerState,
    PlayerUsernameState, SatiationState, StaminaState,
};
use crate::core::types::{FoodBuffDesc, Position, RawBuff};

/// `buff_type_desc` ids: "Food Regen" (every food) and "Food Buffs" (extras).
const FOOD_REGEN_TYPE: i64 = 1790361536;
const FOOD_BUFFS_TYPE: i64 = 861783812;

pub(super) fn queries(u: &str) -> Vec<String> {
    let mut q: Vec<String> = [
        // Food: the character's buffs (+ the food buff types below).
        "active_buff_state",
        // Max stamina / satiation / health, online status.
        "character_stats_state",
        "player_state",
        "health_state",
        "mobile_entity_state",
        "experience_state",
        "stamina_state",
        "satiation_state",
        "player_username_state",
    ]
    .iter()
    .map(|table| format!("SELECT * FROM {table} WHERE entity_id = {u}"))
    .collect();
    q.push(format!("SELECT * FROM buff_desc WHERE buff_type_id = {FOOD_REGEN_TYPE}"));
    q.push(format!("SELECT * FROM buff_desc WHERE buff_type_id = {FOOD_BUFFS_TYPE}"));
    q
}

// Merge rules: the player's own rows (XP, stamina, buffs, stats, online
// status) come from the player region. A value it doesn't have isn't sent
// (the last one stays).

/// The player's rows; None when no region has them.
pub(in crate::net) fn merge_player(regions: &Regions) -> Option<NetEvent> {
    let info = regions.player().and_then(|(region, d)| {
        Some(RelayPlayer {
            signed_in: d.signed_in?,
            username: d.username.clone(),
            stats: d.stats.clone(),
            health: d.health,
            position: d.position,
            dungeon: d.dungeon,
            gather: d.gather.clone(),
            prospect: d.prospect.clone(),
            shipments: d.shipments.clone(),
            mount: d.mount.clone(),
            region,
        })
    });
    Some(NetEvent::RelayPlayer(info))
}

pub(in crate::net) fn merge_experience(regions: &Regions) -> Option<NetEvent> {
    regions.player()?.1.experience.clone().map(NetEvent::Experience)
}

pub(in crate::net) fn merge_stamina(regions: &Regions) -> Option<NetEvent> {
    regions.player()?.1.stamina.map(NetEvent::Stamina)
}

pub(in crate::net) fn merge_satiation(regions: &Regions) -> Option<NetEvent> {
    regions.player()?.1.satiation.map(NetEvent::Satiation)
}

pub(in crate::net) fn merge_buffs(regions: &Regions) -> Option<NetEvent> {
    Some(NetEvent::RelayBuffs(regions.player()?.1.buffs.clone()))
}

/// Merge rule: food buff types from every region (a catalog); not sent
/// while none arrived.
pub(in crate::net) fn merge_food_descs(regions: &Regions) -> Option<NetEvent> {
    let descs: HashMap<i64, FoodBuffDesc> = regions.iter().flat_map(|d| d.food_descs.clone()).collect();
    (!descs.is_empty()).then_some(NetEvent::FoodBuffDescs(descs))
}

impl Feed {
    /// Started buffs (inactive entries have start 0). Which are food:
    /// [`Self::food_descs`].
    pub(super) fn buffs(&self) -> Vec<RawBuff> {
        // By id: the boss's buffs are in this table too.
        self.store.by_id::<ActiveBuffState>(&self.user).map(|b| b.buffs).unwrap_or_default()
    }

    /// Only food types are subscribed in `buff_desc`.
    pub(super) fn food_descs(&self) -> HashMap<i64, FoodBuffDesc> {
        self.store
            .all::<BuffDesc>()
            .filter_map(|d| {
                let name = d.name.unwrap_or_else(|| "Food buff".into());
                Some((d.id?, FoodBuffDesc { name, is_regen: d.buff_type == Some(FOOD_REGEN_TYPE) }))
            })
            .collect()
    }

    /// None: the player isn't in this region.
    pub(super) fn signed_in(&self) -> Option<bool> {
        self.store.by_id::<PlayerState>(&self.user)?.signed_in
    }

    pub(super) fn stats(&self) -> Option<Vec<f64>> {
        self.store.all::<CharacterStatsState>().next()?.values
    }

    /// Max health is stats value 0.
    pub(super) fn health(&self) -> Option<f64> {
        // By id: the DPS meter's lookups add enemies' rows.
        self.store.by_id::<HealthState>(&self.user)?.health
    }

    /// Current position, for movement detection.
    pub(super) fn position(&self) -> Option<Position> {
        // By id: dungeon lookups add other players' and enemies' rows.
        let row = self.store.by_id::<MobileEntityState>(&self.user)?;
        Some(Position { x: row.x?, z: row.z?, dimension: row.dimension? })
    }

    pub(super) fn experience(&self) -> Option<Vec<(i64, i64)>> {
        self.store.all::<ExperienceState>().next()?.stacks
    }

    pub(super) fn stamina(&self) -> Option<f64> {
        self.store.all::<StaminaState>().next()?.stamina
    }

    pub(super) fn satiation(&self) -> Option<f64> {
        self.store.all::<SatiationState>().next()?.satiation
    }

    /// (By id: trade partners' and fighters' names are in the same table.)
    pub(super) fn username(&self) -> Option<String> {
        self.player_name(&self.user)
    }

    pub(super) fn player_name(&self, player: &str) -> Option<String> {
        self.store.by_id::<PlayerUsernameState>(player)?.username
    }
}
