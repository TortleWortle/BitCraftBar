//! Typed rows: one struct per relay table read, with what its columns
//! mean. The only place column numbers appear (from the schema,
//! `GET …/v1/database/idc-14/schema?version=9`, and checked live; see
//! docs/relay.md). Fields are only the columns used.
//!
//! Parsing never fails: a missing or malformed column is None (test rows
//! are often cut short; the readers decide what they can't do without).
//! Entity references are kept as the store's keys (strings); catalog ids
//! and numbers as numbers.

use serde_json::Value;

use super::store::{date, entry_placeable, field, first_pair_id, int, key, max_time, outcome_ids, scheduled_time, some, tag};
use crate::core::types::RawBuff;

/// A table and how to read its rows.
pub(super) trait Table {
    const NAME: &'static str;
    fn parse(row: &[Value]) -> Self;
}

/// Column access by index.
#[derive(Clone, Copy)]
struct Cols<'a>(&'a [Value]);

impl<'a> Cols<'a> {
    fn get(self, i: usize) -> Option<&'a Value> {
        self.0.get(i)
    }
    fn int(self, i: usize) -> Option<i64> {
        self.get(i).and_then(int)
    }
    fn num(self, i: usize) -> Option<f64> {
        self.get(i).and_then(Value::as_f64)
    }
    fn str(self, i: usize) -> Option<String> {
        self.get(i).and_then(Value::as_str).map(str::to_string)
    }
    fn key(self, i: usize) -> Option<String> {
        self.get(i).map(key)
    }
    /// Column 0, the primary key of every table read but `player_state`.
    fn id(self) -> String {
        self.key(0).unwrap_or_default()
    }
    fn tag(self, i: usize) -> Option<i64> {
        self.get(i).and_then(tag)
    }
    fn date(self, i: usize) -> Option<f64> {
        self.get(i).and_then(date)
    }
    fn scheduled(self, i: usize) -> Option<f64> {
        self.get(i).and_then(scheduled_time)
    }
    fn bool(self, i: usize) -> Option<bool> {
        self.get(i).and_then(Value::as_bool)
    }
}

macro_rules! table {
    ($ty:ident, $name:literal, |$c:ident| $body:expr) => {
        impl Table for $ty {
            const NAME: &'static str = $name;
            fn parse(row: &[Value]) -> Self {
                let $c = Cols(row);
                $body
            }
        }
    };
}

// ---- Crafts -------------------------------------------------------------

/// `progressive_action_state` = [entity_id, building_entity_id,
/// function_type, progress, recipe_id, craft_count, last_crit_outcome,
/// owner_entity_id, lock_expiration, preparation]: an active craft.
pub(super) struct ProgressiveActionState {
    pub id: String,
    pub building: Option<String>,
    pub progress: Option<i64>,
    pub recipe: Option<i64>,
    pub count: Option<i64>,
    pub owner: Option<String>,
}
table!(ProgressiveActionState, "progressive_action_state", |c| ProgressiveActionState {
    id: c.id(),
    building: c.key(1),
    progress: c.int(3),
    recipe: c.int(4),
    count: c.int(5),
    owner: c.key(7),
});

/// `passive_craft_state` = [entity_id, owner_entity_id, recipe_id,
/// building_entity_id, timestamp, status (0 Queued, 1 Processing,
/// 2 Complete), slot].
pub(super) struct PassiveCraftState {
    pub id: String,
    pub recipe: Option<i64>,
    pub building: Option<String>,
    pub timestamp: Option<f64>,
    pub status: Option<i64>,
}
table!(PassiveCraftState, "passive_craft_state", |c| PassiveCraftState {
    id: c.id(),
    recipe: c.int(2),
    building: c.key(3),
    timestamp: c.date(4),
    status: c.tag(5),
});

/// `crafting_recipe_desc` = [id, name, time_requirement, …,
/// experience_per_progress (12) = [[skill_id, xp], …], crafted_item_stacks
/// (13) = [[item_id, …], …], actions_required (14), …].
pub(super) struct CraftingRecipeDesc {
    pub name: Option<String>,
    /// Passive crafts' duration, seconds.
    pub duration: Option<f64>,
    pub skill: Option<i64>,
    pub crafted_item: Option<i64>,
    pub actions_required: Option<i64>,
}
table!(CraftingRecipeDesc, "crafting_recipe_desc", |c| CraftingRecipeDesc {
    name: c.str(1),
    duration: c.num(2),
    skill: c.get(12).and_then(first_pair_id),
    crafted_item: c.get(13).and_then(first_pair_id),
    actions_required: c.int(14),
});

/// `item_desc` = [id, name, …, tier (9), tag (10, "Ingot"), rarity (11;
/// sum: default, common, uncommon, rare, epic, legendary, mythic), …].
pub(super) struct ItemDesc {
    pub name: Option<String>,
    pub tier: Option<i64>,
    pub tag: Option<String>,
    pub rarity: Option<i64>,
}
table!(ItemDesc, "item_desc", |c| ItemDesc { name: c.str(1), tier: c.int(9), tag: c.str(10), rarity: c.tag(11) });

/// `player_action_state` = [auto_id, chunk_index, entity_id, start_time,
/// duration, target (option), recipe_id (option), action_type, layer, …]:
/// the player's current / last action per layer. Keeps the last target
/// and recipe after the action ends (seen live). Crafting: target = the
/// building.
pub(super) struct PlayerActionState {
    /// Seconds. start_time was ms in every row seen lately, µs in some
    /// earlier ones.
    pub start: Option<f64>,
    pub target: Option<String>,
    pub recipe: Option<i64>,
}
table!(PlayerActionState, "player_action_state", |c| PlayerActionState {
    start: c.num(3).map(|s| if s > 1e14 { s / 1e6 } else { s / 1e3 }),
    target: c.get(5).and_then(some).map(key),
    recipe: c.get(6).and_then(some).and_then(int),
});

// ---- Buildings, claims, positions ---------------------------------------

/// `building_state` = [entity_id, claim_entity_id, direction_index,
/// building_description_id, constructed_by_player_entity_id].
pub(super) struct BuildingState {
    /// None: not in a claim (claim id 0).
    pub claim: Option<String>,
    pub desc: Option<i64>,
}
table!(BuildingState, "building_state", |c| BuildingState {
    claim: c.get(1).filter(|v| int(v).is_some_and(|id| id != 0)).map(key),
    desc: c.int(3),
});

/// `building_desc` = [id, functions [[function_type, level, …]], name, …].
pub(super) struct BuildingDesc {
    pub name: Option<String>,
    /// The first function's level (dungeons have one, type 999, whose
    /// level is their tier).
    pub level: Option<i64>,
}
table!(BuildingDesc, "building_desc", |c| BuildingDesc {
    name: c.str(2),
    level: (|| c.get(1)?.as_array()?.first()?.as_array()?.get(1).and_then(int))().filter(|l| *l > 0),
});

/// `claim_state` = [entity_id, owner_player_entity_id,
/// owner_building_entity_id, name, neutral].
pub(super) struct ClaimState {
    pub name: Option<String>,
}
table!(ClaimState, "claim_state", |c| ClaimState { name: c.str(3).filter(|n| !n.is_empty()) });

/// `claim_member_state` = [entity_id, claim_entity_id, player_entity_id,
/// user_name, permissions…].
pub(super) struct ClaimMemberState {
    pub player: Option<String>,
}
table!(ClaimMemberState, "claim_member_state", |c| ClaimMemberState { player: c.key(2) });

/// `location_state` = [entity_id, chunk_index, x, z, dimension] (small
/// tiles): buildings, collapse triggers, portals.
pub(super) struct LocationState {
    pub id: String,
    pub x: Option<f64>,
    pub z: Option<f64>,
    pub dimension: Option<i64>,
}
table!(LocationState, "location_state", |c| LocationState { id: c.id(), x: c.num(2), z: c.num(3), dimension: c.int(4) });

/// `mobile_entity_state` = [entity_id, chunk_index, timestamp (ms, last
/// move), location_x, location_z, destination_x, destination_z, dimension,
/// is_walking, …]. Location in thousandths of a small tile.
pub(super) struct MobileEntityState {
    pub id: String,
    pub moved_at_ms: Option<i64>,
    pub x: Option<i64>,
    pub z: Option<i64>,
    pub dimension: Option<i64>,
}
table!(MobileEntityState, "mobile_entity_state", |c| MobileEntityState {
    id: c.id(),
    moved_at_ms: c.int(2),
    x: c.int(3),
    z: c.int(4),
    dimension: c.int(7),
});

// ---- The player ----------------------------------------------------------

/// `player_state` = [teleport_location, entity_id, time_played,
/// session_start_timestamp, time_signed_in, sign_in_timestamp, signed_in,
/// traveler_tasks_expiration]. Primary key: column 1.
pub(super) struct PlayerState {
    pub signed_in: Option<bool>,
}
table!(PlayerState, "player_state", |c| PlayerState { signed_in: c.bool(6) });

/// `character_stats_state` = [entity_id, values] (1 = max stamina, 19 = max
/// satiation, 0 = max health).
pub(super) struct CharacterStatsState {
    pub values: Option<Vec<f64>>,
}
table!(CharacterStatsState, "character_stats_state", |c| CharacterStatsState {
    values: c.get(1).and_then(Value::as_array).map(|v| v.iter().filter_map(Value::as_f64).collect()),
});

/// `health_state` = [entity_id, last_health_decrease_timestamp, health,
/// died_timestamp]: players and enemies.
pub(super) struct HealthState {
    pub health: Option<f64>,
}
table!(HealthState, "health_state", |c| HealthState { health: c.num(2) });

/// `experience_state` = [entity_id, experience_stacks [[skill_id,
/// quantity], …]].
pub(super) struct ExperienceState {
    pub stacks: Option<Vec<(i64, i64)>>,
}
table!(ExperienceState, "experience_state", |c| ExperienceState {
    stacks: c
        .get(1)
        .and_then(Value::as_array)
        .map(|s| s.iter().filter_map(|s| Some((int(s.get(0)?)?, int(s.get(1)?)?))).collect()),
});

/// `stamina_state` = [entity_id, last_stamina_decrease_timestamp, stamina].
pub(super) struct StaminaState {
    pub stamina: Option<f64>,
}
table!(StaminaState, "stamina_state", |c| StaminaState { stamina: c.num(2) });

/// `satiation_state` = [entity_id, satiation].
pub(super) struct SatiationState {
    pub satiation: Option<f64>,
}
table!(SatiationState, "satiation_state", |c| SatiationState { satiation: c.num(1) });

/// `player_username_state` = [entity_id, username]: the character, trade
/// partners, players in a fight.
pub(super) struct PlayerUsernameState {
    pub username: Option<String>,
}
table!(PlayerUsernameState, "player_username_state", |c| PlayerUsernameState { username: c.str(1) });

/// `active_buff_state` = [entity_id, active_buffs [[buff_id, [start (Unix
/// s)], duration (s), values], …]]; inactive entries have start 0. The
/// player's, and a boss's.
pub(super) struct ActiveBuffState {
    pub buffs: Vec<RawBuff>,
}
table!(ActiveBuffState, "active_buff_state", |c| ActiveBuffState {
    buffs: c.get(1).and_then(parse_buffs).unwrap_or_default(),
});

/// `buff_desc` = [id, buff_type_id, name, …].
pub(super) struct BuffDesc {
    pub id: Option<i64>,
    pub buff_type: Option<i64>,
    pub name: Option<String>,
}
table!(BuffDesc, "buff_desc", |c| BuffDesc { id: c.int(0), buff_type: c.int(1), name: c.str(2) });

// ---- Gathering -----------------------------------------------------------

/// `extract_outcome_state` = [entity_id, target_entity_id, last_timestamp,
/// damage, is_crit]: the player's last hit on a resource.
pub(super) struct ExtractOutcomeState {
    pub target: Option<String>,
    pub last_hit_at: Option<f64>,
}
table!(ExtractOutcomeState, "extract_outcome_state", |c| ExtractOutcomeState { target: c.key(1), last_hit_at: c.date(2) });

/// `resource_state` = [entity_id, resource_id, direction].
pub(super) struct ResourceState {
    pub id: String,
    pub resource: Option<i64>,
}
table!(ResourceState, "resource_state", |c| ResourceState { id: c.id(), resource: c.int(1) });

/// `resource_health_state` = [entity_id, health].
pub(super) struct ResourceHealthState {
    pub health: Option<f64>,
}
table!(ResourceHealthState, "resource_health_state", |c| ResourceHealthState { health: c.num(1) });

/// `resource_desc` = [id, name, …, max_health (4), …, tier (13), tag (14),
/// …].
pub(super) struct ResourceDesc {
    pub name: Option<String>,
    pub max_health: Option<f64>,
    pub tier: Option<i64>,
}
table!(ResourceDesc, "resource_desc", |c| ResourceDesc {
    name: c.str(1),
    max_health: c.num(4),
    tier: c.int(13).filter(|t| *t > 0),
});

/// `extraction_recipe_desc` = [id, resource_id, …,
/// experience_per_progress (15) = [[skill_id, xp], …], …].
pub(super) struct ExtractionRecipeDesc {
    pub resource: Option<i64>,
    pub skill: Option<i64>,
}
table!(ExtractionRecipeDesc, "extraction_recipe_desc", |c| ExtractionRecipeDesc {
    resource: c.int(1),
    skill: c.get(15).and_then(first_pair_id),
});

/// `resource_growth_timer` = [scheduled_id, scheduled_at (1 = Time),
/// entity_id, growth_recipe_id]: a resource's in-game timer.
pub(super) struct ResourceGrowthTimer {
    pub ends_at: Option<f64>,
    pub entity: Option<String>,
    pub recipe: Option<i64>,
}
table!(ResourceGrowthTimer, "resource_growth_timer", |c| ResourceGrowthTimer {
    ends_at: c.scheduled(1),
    entity: c.key(2),
    recipe: c.int(3),
});

/// `resource_growth_recipe_desc` = [id, resource_id, time [min, max],
/// grown_resource_id, …].
pub(super) struct ResourceGrowthRecipeDesc {
    pub max_time: Option<f64>,
}
table!(ResourceGrowthRecipeDesc, "resource_growth_recipe_desc", |c| ResourceGrowthRecipeDesc {
    max_time: c.get(2).and_then(max_time),
});

/// `crumb_trail_contribution_lock_state` = [entity_id (the prize
/// resource), crumb_trail_entity_id].
pub(super) struct CrumbTrailContributionLockState {
    pub trail: Option<String>,
}
table!(CrumbTrailContributionLockState, "crumb_trail_contribution_lock_state", |c| CrumbTrailContributionLockState {
    trail: c.key(1),
});

// ---- Prospecting ---------------------------------------------------------

/// `prospecting_state` = [entity_id, prospecting_id, crumb_trail_entity_id,
/// completed_steps, ongoing_step, total_steps, next_crumb_angle [radians],
/// last_prospection_timestamp, contribution, to_next_node (distance, small
/// tiles)].
pub(super) struct ProspectingState {
    pub prospecting: Option<i64>,
    pub trail: Option<String>,
    pub completed: Option<i64>,
    pub total: Option<i64>,
    pub angles: Option<Vec<f64>>,
    pub pinged_at: Option<f64>,
    /// Attempts left on the prize (deleted at 0).
    pub contribution: Option<i64>,
    pub distance: Option<f64>,
}
table!(ProspectingState, "prospecting_state", |c| ProspectingState {
    prospecting: c.int(1),
    trail: c.key(2),
    completed: c.int(3),
    total: c.int(5),
    angles: c.get(6).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_f64).collect()),
    pinged_at: c.date(7),
    contribution: c.int(8),
    distance: c.num(9),
});

/// `prospecting_desc` = [id, name, …,
/// contribution_per_visited_bread_crumb (21), …].
pub(super) struct ProspectingDesc {
    pub name: Option<String>,
    pub per_step: Option<i64>,
}
table!(ProspectingDesc, "prospecting_desc", |c| ProspectingDesc { name: c.str(1), per_step: c.int(21) });

/// `crumb_trail_exposed_state` = [crumb_trail_entity_id, exposed_locations
/// [{x, z, dimension}], exposed_herd_entity_id] (small tiles; locations
/// are arrays in both reply shapes).
pub(super) struct CrumbTrailExposedState {
    pub found: Vec<(f64, f64)>,
}
table!(CrumbTrailExposedState, "crumb_trail_exposed_state", |c| CrumbTrailExposedState {
    found: c
        .get(1)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|l| {
            let l = l.as_array()?;
            Some((l.first()?.as_f64()?, l.get(1)?.as_f64()?))
        })
        .collect(),
});

// ---- Placeables ----------------------------------------------------------

/// `placeable_state` = [entity_id, owner_entity_id, placeable_id,
/// direction].
pub(super) struct PlaceableState {
    pub id: String,
    pub placeable: Option<i64>,
}
table!(PlaceableState, "placeable_state", |c| PlaceableState { id: c.id(), placeable: c.int(2) });

/// `placeable_desc` = [id, name, tag, tier, description, rarity, …].
pub(super) struct PlaceableDesc {
    pub name: Option<String>,
    pub tag: String,
    pub tier: Option<i64>,
}
table!(PlaceableDesc, "placeable_desc", |c| PlaceableDesc { name: c.str(1), tag: c.str(2).unwrap_or_default(), tier: c.int(3) });

/// `placeable_growth_timer` = [scheduled_id, scheduled_at (sum: 0
/// Interval, 1 Time), entity_id, growth_recipe_id]: growth end for crops,
/// trees, traps, …; despawn time for drops and escaped fish.
pub(super) struct PlaceableGrowthTimer {
    pub ends_at: Option<f64>,
    pub entity: Option<String>,
}
table!(PlaceableGrowthTimer, "placeable_growth_timer", |c| PlaceableGrowthTimer { ends_at: c.scheduled(1), entity: c.key(2) });

/// `placeable_growth_desc` = [id, placeable_id, time [min, max], outcomes
/// [[probability, placeable_id]], show_time_left, outcomes_v_2 (option of
/// [[probability, placeable_id, radius_min, radius_max]])].
pub(super) struct PlaceableGrowthDesc {
    pub placeable: Option<i64>,
    pub max_time: Option<f64>,
    /// What it grows into (despawn left out): outcomes_v_2, else the old
    /// list.
    pub outcomes: Vec<i64>,
}
table!(PlaceableGrowthDesc, "placeable_growth_desc", |c| PlaceableGrowthDesc {
    placeable: c.int(1),
    max_time: c.get(2).and_then(max_time),
    outcomes: match c.get(5).map(outcome_ids) {
        Some(Some(ids)) => ids,
        _ => c.get(3).and_then(Value::as_array).into_iter().flatten().filter_map(entry_placeable).filter(|id| *id != 0).collect(),
    },
});

/// `placeable_interaction_desc` = [id, verb_phrase, placeable_id, …,
/// output_item_stacks (6) = [[item_id, quantity, …], …], …,
/// on_destroy_outcomes (19, like outcomes_v_2)].
pub(super) struct PlaceableInteractionDesc {
    pub verb: String,
    pub placeable: Option<i64>,
    /// Item ids it gives.
    pub outputs: Vec<i64>,
    /// Placeable ids it turns into.
    pub turns_into: Vec<i64>,
}
table!(PlaceableInteractionDesc, "placeable_interaction_desc", |c| PlaceableInteractionDesc {
    verb: c.str(1).unwrap_or_default(),
    placeable: c.int(2),
    outputs: c.get(6).and_then(Value::as_array).into_iter().flatten().filter_map(|s| s.as_array()?.first().and_then(int)).collect(),
    turns_into: c.get(19).and_then(outcome_ids).unwrap_or_default(),
});

// ---- Trades and the market ----------------------------------------------

/// `trade_session_state` = [entity_id, status (0 sessionOffered,
/// 1 sessionAccepted, 2 initiatorAccepted, 3 acceptorAccepted,
/// 4 sessionResolved), initiator_entity_id, acceptor_entity_id,
/// initiator_offer, acceptor_offer, updated_at, resolution_message].
pub(super) struct TradeSessionState {
    pub id: String,
    pub status: Option<i64>,
    pub initiator: Option<String>,
}
table!(TradeSessionState, "trade_session_state", |c| TradeSessionState { id: c.id(), status: c.tag(1), initiator: c.key(2) });

/// `closed_listing_state` = [entity_id, owner_entity_id, claim_entity_id,
/// item_stack, timestamp]; item_stack = {item_id, quantity, item_type (0
/// Item, 1 Cargo), durability} (object in subscribe replies, array in
/// updates).
pub(super) struct ClosedListingState {
    pub item: Option<i64>,
    pub quantity: i64,
    pub cargo: bool,
}
table!(ClosedListingState, "closed_listing_state", |c| {
    let stack = c.get(3);
    ClosedListingState {
        item: stack.and_then(|s| field(s, "item_id", 0)).and_then(int),
        quantity: stack.and_then(|s| field(s, "quantity", 1)).and_then(int).unwrap_or(0),
        cargo: stack.and_then(|s| field(s, "item_type", 2)).and_then(tag) == Some(1),
    }
});

// ---- Dungeons ------------------------------------------------------------

/// `dungeon_state` = [entity_id, location {x, z, dimension}] (small tiles;
/// an object in subscribe replies, an array in updates).
pub(super) struct DungeonState {
    pub id: String,
    pub x: Option<f64>,
    pub z: Option<f64>,
}
table!(DungeonState, "dungeon_state", |c| {
    let location = c.get(1);
    DungeonState {
        id: c.id(),
        x: location.and_then(|l| field(l, "x", 0)).and_then(Value::as_f64),
        z: location.and_then(|l| field(l, "z", 1)).and_then(Value::as_f64),
    }
});

/// `dimension_network_state` = [entity_id, building_id,
/// collapse_respawn_timestamp (Unix ms), rent_entity_id, claim_entity_id,
/// entrance_dimension_id, is_collapsed]. The timestamp is 0 while open, the
/// collapse time once cleared, then the respawn time while collapsed.
pub(super) struct DimensionNetworkState {
    /// Seconds; None while 0.
    pub timestamp: Option<f64>,
    pub collapsed: Option<bool>,
}
table!(DimensionNetworkState, "dimension_network_state", |c| DimensionNetworkState {
    timestamp: c.num(2).filter(|ms| *ms > 0.0).map(|ms| ms / 1000.0),
    collapsed: c.bool(6),
});

/// `interior_network_desc` = [building_id, dimension_type,
/// trigger_collapse_time, respawn_time, …].
pub(super) struct InteriorNetworkDesc {
    pub respawn_time: Option<f64>,
}
table!(InteriorNetworkDesc, "interior_network_desc", |c| InteriorNetworkDesc { respawn_time: c.num(3) });

/// `interior_player_count_state` = [entity_id,
/// dimension_network_entity_id, player_count].
pub(super) struct InteriorPlayerCountState {
    pub network: Option<String>,
    pub players: Option<i64>,
}
table!(InteriorPlayerCountState, "interior_player_count_state", |c| InteriorPlayerCountState {
    network: c.key(1),
    players: c.int(2),
});

/// `combat_dimension_state` = [dimension_id]: dungeon rooms.
pub(super) struct CombatDimensionState;
table!(CombatDimensionState, "combat_dimension_state", |_c| CombatDimensionState);

/// `dimension_description_state` = [entity_id,
/// dimension_network_entity_id, collapse_timestamp, interior_instance_id,
/// 4 size / position columns, dimension_id (8), dimension_type (9)]: a
/// room; its network is the dungeon's `dungeon_state` entity.
pub(super) struct DimensionDescriptionState {
    pub network: Option<String>,
    pub instance: Option<i64>,
    pub dimension: Option<i64>,
}
table!(DimensionDescriptionState, "dimension_description_state", |c| DimensionDescriptionState {
    network: c.key(1),
    instance: c.int(3),
    dimension: c.int(8),
});

/// `interior_spawn_desc` = [id, name, interior_instance_id, x, z,
/// direction, spawn_type (sum; 5 = enemy), …, column 13 = the herd's
/// `enemy_ai_params_desc` id] (by position: the relay names that column
/// `traveler_ruin_entity_id`, its schema is a version off; checked live).
/// One entry per herd.
pub(super) struct InteriorSpawnDesc {
    pub instance: Option<i64>,
    pub spawn_type: Option<i64>,
    pub herd: Option<i64>,
}
table!(InteriorSpawnDesc, "interior_spawn_desc", |c| InteriorSpawnDesc { instance: c.int(2), spawn_type: c.tag(6), herd: c.int(13) });

/// `enemy_ai_params_desc` = [id, enemy_type (sum; tag = the type),
/// biome (sum; tag = `biome_desc.biome_type`, 0 = "Dev": dungeon
/// spawns), avg_herd_size, var_herd_size (0 in dungeons), …].
pub(super) struct EnemyAiParamsDesc {
    pub enemy_type: Option<i64>,
    pub biome: Option<i64>,
    pub avg_herd_size: Option<i64>,
}
table!(EnemyAiParamsDesc, "enemy_ai_params_desc", |c| EnemyAiParamsDesc {
    enemy_type: c.tag(1),
    biome: c.tag(2),
    avg_herd_size: c.int(3),
});

/// `biome_desc` = [biome_type (the primary key; a sum in the schema, but
/// delivered as a plain number, checked live), name, …].
pub(super) struct BiomeDesc {
    pub biome: Option<i64>,
    pub name: Option<String>,
}
table!(BiomeDesc, "biome_desc", |c| BiomeDesc { biome: c.int(0).or(c.tag(0)), name: c.str(1) });

/// `enemy_mob_monitor_state` = [entity_id (the enemy's), enemy_type (sum;
/// tag = the type), herd_entity_id, herd_location {x, z, dimension}
/// (small tiles; an object in subscribe replies, an array in updates)]:
/// one row per live enemy (checked: same ids as `enemy_state`).
pub(super) struct EnemyMobMonitorState {
    pub id: String,
    pub enemy_type: Option<i64>,
    pub herd: Option<String>,
    pub x: Option<f64>,
    pub z: Option<f64>,
    pub dimension: Option<i64>,
}
table!(EnemyMobMonitorState, "enemy_mob_monitor_state", |c| {
    let location = c.get(3);
    let coord = |name, i| location.and_then(|l| field(l, name, i));
    EnemyMobMonitorState {
        id: c.id(),
        enemy_type: c.tag(1),
        herd: c.key(2),
        x: coord("x", 0).and_then(Value::as_f64),
        z: coord("z", 1).and_then(Value::as_f64),
        dimension: coord("dimension", 2).and_then(int),
    }
});

/// `herd_state` = [entity_id, enemy_ai_params_desc_id, current_population,
/// …].
pub(super) struct HerdState {
    pub params: Option<i64>,
}
table!(HerdState, "herd_state", |c| HerdState { params: c.int(1) });

/// `portal_state` = [entity_id, target_building_entity_id, destination_x,
/// destination_z, destination_dimension, enabled, …].
pub(super) struct PortalState {
    pub id: String,
    pub destination: Option<i64>,
}
table!(PortalState, "portal_state", |c| PortalState { id: c.id(), destination: c.int(4) });

// ---- Combat --------------------------------------------------------------

/// `enemy_state` = [entity_id, herd_entity_id, direction, status,
/// last_ranged_attack_timestamp, enemy_type (sum; tag =
/// `enemy_desc.enemy_type`)].
pub(super) struct EnemyState {
    pub id: String,
    pub enemy_type: Option<i64>,
}
table!(EnemyState, "enemy_state", |c| EnemyState { id: c.id(), enemy_type: c.tag(5) });

/// `enemy_desc` = [enemy_type, name, …, max_health (12), …].
pub(super) struct EnemyDesc {
    pub name: Option<String>,
    pub max_health: Option<f64>,
}
table!(EnemyDesc, "enemy_desc", |c| EnemyDesc { name: c.str(1), max_health: c.num(12).filter(|h| *h > 0.0) });

/// `contribution_state` = [entity_id, player_entity_id, enemy_entity_id,
/// contribution (‰ of the enemy's max health)]; ids only go up.
pub(super) struct ContributionState {
    pub row: Option<i64>,
    pub player: Option<String>,
    pub enemy: Option<String>,
    pub value: Option<f64>,
}
table!(ContributionState, "contribution_state", |c| ContributionState {
    row: c.int(0),
    player: c.key(1),
    enemy: c.key(2),
    value: c.num(3),
});

/// `threat_state` = [entity_id, owner_entity_id (the enemy),
/// target_entity_id (the player), threat]; ids only go up.
pub(super) struct ThreatState {
    pub row: Option<i64>,
    pub owner: Option<String>,
    pub target: Option<String>,
    pub threat: Option<f64>,
}
table!(ThreatState, "threat_state", |c| ThreatState { row: c.int(0), owner: c.key(1), target: c.key(2), threat: c.num(3) });

/// `attack_timer` = [scheduled_id, scheduled_at (sum, 1 = Time; when it
/// lands), attacker_entity_id, defender_entity_id, combat_action_id, …]:
/// inserted at the cast, deleted when it lands.
pub(super) struct AttackTimer {
    pub lands_at: Option<f64>,
    pub attacker: Option<String>,
    pub defender: Option<String>,
    pub action: Option<i64>,
}
table!(AttackTimer, "attack_timer", |c| AttackTimer {
    lands_at: c.scheduled(1),
    attacker: c.key(2),
    defender: c.key(3),
    action: c.int(4),
});

/// `combat_action_desc` = [name, id, …, lead_in_time (7), …]. The primary
/// key is the name, so it's found by id.
pub(super) struct CombatActionDesc {
    pub name: Option<String>,
    pub id: Option<i64>,
    pub lead_in: Option<f64>,
}
table!(CombatActionDesc, "combat_action_desc", |c| CombatActionDesc { name: c.str(0), id: c.int(1), lead_in: c.num(7).filter(|l| *l > 0.0) });

/// `ability_state` = [entity_id, owner_entity_id, ability (sum,
/// 2 = combatAction(id)), cooldown {timestamp (Unix ms), cooldown (s)}].
/// Stamped when the cast lands (BitCraftPublic
/// `set_combat_action_cooldown`; seen live: 29.0 at the buff's start).
pub(super) struct AbilityState {
    pub owner: Option<String>,
    /// The combat action, for combat action abilities.
    pub action: Option<i64>,
    /// When it can be cast again (seconds).
    pub ready_at: Option<f64>,
}
table!(AbilityState, "ability_state", |c| AbilityState {
    owner: c.key(1),
    action: c.get(2).filter(|a| tag(a) == Some(2)).and_then(|a| a.get(1)).and_then(int),
    ready_at: c.get(3).and_then(|cd| Some(field(cd, "timestamp", 0)?.as_f64()? / 1000.0 + field(cd, "cooldown", 1)?.as_f64()?)),
});

// ---- Traderunning ---------------------------------------------------------

/// `inventory_state` = [entity_id, pockets, inventory_index, cargo_index,
/// owner_entity_id, player_owner_entity_id]; pocket = [volume, contents
/// (option of an item stack [item_id, quantity, item_type (sum: 0 Item,
/// 1 Cargo), durability]), locked] (nested products may come as objects).
/// Checked live: a player has 3 (toolbelt, backpack, wallet).
pub(super) struct InventoryState {
    pub owner: Option<String>,
    /// Cargo ids in its pockets.
    pub cargo: Vec<i64>,
}
table!(InventoryState, "inventory_state", |c| InventoryState {
    owner: c.key(4),
    cargo: c.get(1).and_then(Value::as_array).map(|pockets| pockets.iter().filter_map(pocket_cargo).collect()).unwrap_or_default(),
});

/// A pocket's cargo id (None: empty, or an item).
fn pocket_cargo(pocket: &Value) -> Option<i64> {
    let contents = field(pocket, "contents", 1)?;
    // Option: `[0, stack]` / `{"some": stack}`.
    let stack = match contents {
        Value::Object(o) => o.get("some")?,
        other => some(other)?,
    };
    let kind = field(stack, "item_type", 2)?;
    let cargo = match kind {
        Value::Object(o) => o.contains_key("cargo") || o.contains_key("Cargo"),
        other => tag(other) == Some(1),
    };
    if cargo { field(stack, "item_id", 0).and_then(int) } else { None }
}

// ---- Mounts (traderun routes) ---------------------------------------------

/// `mounting_state` = [entity_id (the player), deployable_entity_id,
/// deployable_slot (0 = the one steering)].
pub(super) struct MountingState {
    pub deployable: Option<String>,
    pub slot: Option<i64>,
}
table!(MountingState, "mounting_state", |c| MountingState { deployable: c.key(1), slot: c.int(2) });

/// `deployable_state_v2` = [entity_id, owner_id, claim_entity_id,
/// direction, deployable_description_id, …].
pub(super) struct DeployableState {
    pub desc: Option<i64>,
}
table!(DeployableState, "deployable_state_v2", |c| DeployableState { desc: c.int(4) });

/// `deployable_desc` = [id, name, …, pathfinding_id (5), movement_type
/// (6), …, speed (10) = [[surface_type (sum: 0 ground, 1 lake, 2 river,
/// 3 ocean, 4 ocean biome, 5 swamp), speed (world units / s)], …], …].
pub(super) struct DeployableDesc {
    pub name: Option<String>,
    pub pathfinding: Option<i64>,
    /// Speed by surface type.
    pub speeds: Vec<(i64, f64)>,
}
table!(DeployableDesc, "deployable_desc", |c| DeployableDesc {
    name: c.str(1),
    pathfinding: c.int(5),
    speeds: c
        .get(10)
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|s| {
                    let (surface, speed) = match s {
                        Value::Array(a) => (a.first()?, a.get(1)?),
                        Value::Object(o) => (o.get("surface_type")?, o.get("speed")?),
                        _ => return None,
                    };
                    Some((tag(surface)?, speed.as_f64()?))
                })
                .collect()
        })
        .unwrap_or_default(),
});

/// `pathfinding_desc` = [id, can_walk_on_land, can_swim,
/// requires_transitions, min_water_depth, max_water_depth,
/// max_swim_height_delta, avoid_light, climb_up_options (8) =
/// [[max_elevation_difference, type], …], climb_down_options (9)].
pub(super) struct PathfindingDesc {
    pub min_depth: Option<i64>,
    pub max_depth: Option<i64>,
    pub swim_delta: Option<i64>,
    pub climb_up: Option<i64>,
    pub climb_down: Option<i64>,
}
table!(PathfindingDesc, "pathfinding_desc", |c| PathfindingDesc {
    min_depth: c.int(4),
    max_depth: c.int(5),
    swim_delta: c.int(6),
    climb_up: climb(c.get(8)).max(),
    climb_down: climb(c.get(9)).min(),
});

/// The elevation differences of climb options ([[difference, type], …]
/// or objects).
fn climb(v: Option<&Value>) -> impl Iterator<Item = i64> + '_ {
    v.and_then(Value::as_array).into_iter().flatten().filter_map(|o| match o {
        Value::Array(a) => a.first().and_then(int),
        Value::Object(m) => m.get("max_elevation_difference").and_then(int),
        _ => None,
    })
}

/// Relay `active_buff_state.active_buffs` (`[buff_id, [start (Unix s)],
/// duration (s), values]`, start possibly `{"…": n}`) → started buffs.
/// None if `list` isn't an array.
fn parse_buffs(list: &Value) -> Option<Vec<RawBuff>> {
    fn number(v: &Value) -> Option<f64> {
        match v {
            Value::Number(n) => n.as_f64(),
            Value::Array(a) => a.first().and_then(number),
            Value::Object(o) => o.values().find_map(number),
            _ => None,
        }
    }
    let buffs = list
        .as_array()?
        .iter()
        .filter_map(|b| {
            let b = b.as_array()?;
            let start = number(b.get(1)?)?;
            // Inactive entries have start 0.
            (start > 0.0).then_some(RawBuff { id: number(b.first()?)? as i64, start, duration: number(b.get(2)?)? })
        })
        .collect();
    Some(buffs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_relay_buffs() {
        // Inactive entry (start 0) dropped; wrapped start accepted.
        let relay = json!([[7, [1_700_000_000], 1800, []], [8, [0], 900, []], [9, {"t": 1_700_000_100}, 900, []]]);
        assert_eq!(
            parse_buffs(&relay),
            Some(vec![RawBuff { id: 7, start: 1_700_000_000.0, duration: 1800.0 }, RawBuff { id: 9, start: 1_700_000_100.0, duration: 900.0 }])
        );
        assert_eq!(parse_buffs(&Value::Null), None);
    }
}
