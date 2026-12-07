//! Everything about the character (XP, stamina, satiation, crafts, passive
//! crafts, plants, food, stats, health, position, online status, username)
//! from BitCraft's SpacetimeDB via the community read-only relay
//! `relay.bitcraftsync.app` (one port per region:
//! 3000 + region). No account/token needed. Protocol:
//! SpacetimeDB v1 JSON (`v1.json.spacetimedb`). See AGENTS.md "SpacetimeDB
//! relay" for tables, column indices and quirks.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::time::{interval, timeout};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use super::RelayState;
use crate::core::combat::{Cast, Contribution, Fight, Threat};
use crate::core::drops::{Drop, DropKind};
use crate::core::placeables::{self, Category, Interaction, Placeable};
use crate::core::prospecting::{self, Prospect};
#[cfg(test)]
use crate::core::placeables::Stage;
use crate::core::trackers::PassiveCraftTracker;
use crate::core::types::{
    BossWeakness, CraftInfo, Dungeon, DungeonPresence, EXIT_RADIUS, ExitGathering, RoomMobs, EscapedFish, FoodBuffDesc, Gather, MarketCollect, PassiveCraft, Plant, Position, Rarity,
    OVERWORLD, RawBuff, Site, TradeOffer, now,
};

const HOST: &str = "relay.bitcraftsync.app";
/// Each region is its own relay instance on port `PORT_BASE + region`.
const PORT_BASE: i64 = 3000;
/// `buff_type_desc` ids: "Food Regen" (every food) and "Food Buffs" (extras).
const FOOD_REGEN_TYPE: i64 = 1790361536;
const FOOD_BUFFS_TYPE: i64 = 861783812;
/// `placeable_desc` tag of the fish that escape from ocean fish schools.
const ESCAPED_FISH_TAG: &str = "Ocean Fishing Fish";

/// Refused for another reason than "still loading" (e.g. region not mirrored).
const REFUSED_RETRY: Duration = Duration::from_secs(5 * 60);

/// Rows per table keyed by primary key (`pk_column`), ref-counted because join
/// queries can deliver the same row once per match, and several queries the
/// same row. Fresh per connection; queries add rows when applied and remove
/// them when unsubscribed.
#[derive(Default)]
struct Store {
    tables: HashMap<String, HashMap<String, (Vec<Value>, usize)>>,
}

impl Store {
    fn rows(&self, table: &str) -> impl Iterator<Item = &Vec<Value>> {
        self.tables.get(table).into_iter().flat_map(|t| t.values().map(|(row, _)| row))
    }

    fn get(&self, table: &str, key: &str) -> Option<&Vec<Value>> {
        self.tables.get(table)?.get(key).map(|(row, _)| row)
    }

    /// Table updates (`[{table_name, updates: [{deletes, inserts}]}]`).
    fn apply(&mut self, changes: &[Value]) {
        for change in changes {
            let Some(name) = change["table_name"].as_str() else { continue };
            let table = self.tables.entry(name.to_string()).or_default();
            for update in change["updates"].as_array().into_iter().flatten() {
                let pk = pk_column(name);
                for row in rows(&update["deletes"]) {
                    let key = key(&row[pk]);
                    if let Some((_, count)) = table.get_mut(&key) {
                        if *count > 1 {
                            *count -= 1;
                        } else {
                            table.remove(&key);
                        }
                    }
                }
                for row in rows(&update["inserts"]) {
                    let key = key(&row[pk]);
                    let count = table.get(&key).map_or(0, |(_, c)| *c);
                    table.insert(key, (row, count + 1));
                }
            }
        }
    }
}

/// Primary key column per table (from the schema; 0 for all used tables
/// except `player_state`, whose column 0 is the teleport location).
fn pk_column(table: &str) -> usize {
    if table == "player_state" { 1 } else { 0 }
}

/// Rows are JSON strings of objects with the columns in schema order
/// (subscribe replies) or of arrays (`TransactionUpdate`); both become
/// column arrays.
/// Object order relies on serde_json's `preserve_order`.
fn rows(value: &Value) -> Vec<Vec<Value>> {
    fn columns(v: Value) -> Option<Vec<Value>> {
        match v {
            Value::Array(a) => Some(a),
            Value::Object(o) => Some(o.into_iter().map(|(_, v)| v).collect()),
            _ => None,
        }
    }
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| match v {
            Value::String(s) => serde_json::from_str::<Value>(s).ok().and_then(columns),
            other => columns(other.clone()),
        })
        .collect()
}

fn key(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn int(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_u64().map(|u| u as i64))
}

/// Sum type `[tag, payload]` → tag.
fn tag(v: &Value) -> Option<i64> {
    v.as_array()?.first().and_then(int)
}

/// Timestamp `[micros since epoch]` or
/// `{"__timestamp_micros_since_unix_epoch__": micros}` → seconds.
/// `enemy_desc.enemy_type` of the Araknir Nest, the T7 dungeon's (Araknir
/// Den) boss; its "Defenseless" combat action and the buff it gives
/// itself (armor -100% for 15s, 30s cooldown).
const NEST_ENEMY_TYPE: i64 = 40;
const DEFENSELESS_ACTION: i64 = 1996470085;
const DEFENSELESS_BUFF: i64 = 1887542232;

fn date(v: &Value) -> Option<f64> {
    let micros = match v {
        Value::Array(a) => a.first()?.as_f64()?,
        Value::Object(o) => o.values().next()?.as_f64()?,
        _ => return None,
    };
    (micros > 0.0).then_some(micros / 1e6)
}

/// `crafting_recipe_desc.crafted_item_stacks[0].item_id` (column 13).
fn crafted_item_id(recipe: &[Value]) -> Option<i64> {
    recipe.get(13)?.as_array()?.first()?.as_array()?.first().and_then(int)
}

/// `query_id` of the fixed per-character `SubscribeMulti`; lookups count
/// up from the next one.
const STABLE_QUERY: u32 = 1;

/// Positions kept for finding where a prospecting ping was made.
const POSITIONS_KEPT: usize = 64;

/// Another player's craft the character worked on stays tracked this long
/// after their last action on it (user request: alerts and the progress
/// bar for crafts you help with).
const HELPED_KEEP: f64 = 30.0 * 60.0;

struct Feed {
    user: String,
    store: Store,
    /// Lookup query → its `query_id` (subscribed or awaiting its reply).
    lookups: HashMap<String, u32>,
    /// Lookups sent but not applied yet: data is held until they are, so
    /// names never show half-resolved.
    pending: HashSet<u32>,
    stable_pending: bool,
    next_id: u32,
    /// When each plant was seen switching to a growing stage (live only).
    growing_since: HashMap<String, f64>,
    growing_ids: HashSet<String>,
    /// Placeables (not crops): entity id → (stage's placeable id, when it
    /// was seen switching to it; None at a connection's first data).
    stage_seen: HashMap<String, (i64, Option<f64>)>,
    /// Last gather target seen alive (kept with health 0 once it's gone).
    last_gather: Option<Gather>,
    /// Recent overworld positions (movement time, x, z in small tiles),
    /// oldest first: where the player stood at a prospecting ping.
    positions: VecDeque<(f64, f64, f64)>,
    /// Other players' crafts the character worked on: craft entity id →
    /// their last action on it (see [`Feed::update_helped`]).
    helped: HashMap<String, f64>,
}

impl Feed {
    fn new(user: String) -> Self {
        Feed {
            user,
            store: Store::default(),
            lookups: HashMap::new(),
            pending: HashSet::new(),
            stable_pending: true,
            next_id: STABLE_QUERY + 1,
            growing_since: HashMap::new(),
            growing_ids: HashSet::new(),
            stage_seen: HashMap::new(),
            last_gather: None,
            positions: VecDeque::new(),
            helped: HashMap::new(),
        }
    }

    /// The fixed set: everything filtered by the character. Sent once per
    /// connection (`SubscribeMulti`), never changed.
    fn stable_queries(&self) -> Vec<String> {
        let u = &self.user;
        let mut q = vec![
            format!("SELECT * FROM passive_craft_state WHERE owner_entity_id = {u}"),
            format!("SELECT crafting_recipe_desc.* FROM crafting_recipe_desc JOIN passive_craft_state ON crafting_recipe_desc.id = passive_craft_state.recipe_id WHERE passive_craft_state.owner_entity_id = {u}"),
            format!("SELECT building_state.* FROM building_state JOIN passive_craft_state ON building_state.entity_id = passive_craft_state.building_entity_id WHERE passive_craft_state.owner_entity_id = {u}"),
            // Where the crafting buildings stand (claim hover text).
            format!("SELECT location_state.* FROM location_state JOIN passive_craft_state ON location_state.entity_id = passive_craft_state.building_entity_id WHERE passive_craft_state.owner_entity_id = {u}"),
            // Active crafts (progress, recipe, count, building).
            format!("SELECT * FROM progressive_action_state WHERE owner_entity_id = {u}"),
            // The player's current / last action per layer (crafting:
            // target = building, recipe): finds crafts of other players
            // they help with.
            format!("SELECT * FROM player_action_state WHERE entity_id = {u}"),
            format!("SELECT crafting_recipe_desc.* FROM crafting_recipe_desc JOIN progressive_action_state ON crafting_recipe_desc.id = progressive_action_state.recipe_id WHERE progressive_action_state.owner_entity_id = {u}"),
            format!("SELECT building_state.* FROM building_state JOIN progressive_action_state ON building_state.entity_id = progressive_action_state.building_entity_id WHERE progressive_action_state.owner_entity_id = {u}"),
            format!("SELECT location_state.* FROM location_state JOIN progressive_action_state ON location_state.entity_id = progressive_action_state.building_entity_id WHERE progressive_action_state.owner_entity_id = {u}"),
            format!("SELECT * FROM placeable_state WHERE owner_entity_id = {u}"),
            format!("SELECT placeable_desc.* FROM placeable_desc JOIN placeable_state ON placeable_desc.id = placeable_state.placeable_id WHERE placeable_state.owner_entity_id = {u}"),
            // Growth end per plant (exact), and the catalog growth time
            // (fallback estimate while a timer row is missing).
            format!("SELECT placeable_growth_timer.* FROM placeable_growth_timer JOIN placeable_state ON placeable_growth_timer.entity_id = placeable_state.entity_id WHERE placeable_state.owner_entity_id = {u}"),
            format!("SELECT placeable_growth_desc.* FROM placeable_growth_desc JOIN placeable_state ON placeable_growth_desc.placeable_id = placeable_state.placeable_id WHERE placeable_state.owner_entity_id = {u}"),
            // What can be done with each owned placeable type (stage of
            // traps, trees, sifters, …; escaped fish rewards).
            format!("SELECT placeable_interaction_desc.* FROM placeable_interaction_desc JOIN placeable_state ON placeable_interaction_desc.placeable_id = placeable_state.placeable_id WHERE placeable_state.owner_entity_id = {u}"),
        ];
        // Food buffs: the character's active buffs + the food buff types'
        // descriptions (names).
        q.push(format!("SELECT * FROM active_buff_state WHERE entity_id = {u}"));
        // Character rows (move with the player, like buffs): stats (max
        // stamina/satiation) and online status.
        q.push(format!("SELECT * FROM character_stats_state WHERE entity_id = {u}"));
        q.push(format!("SELECT * FROM player_state WHERE entity_id = {u}"));
        q.push(format!("SELECT * FROM health_state WHERE entity_id = {u}"));
        q.push(format!("SELECT * FROM mobile_entity_state WHERE entity_id = {u}"));
        q.push(format!("SELECT * FROM experience_state WHERE entity_id = {u}"));
        q.push(format!("SELECT * FROM stamina_state WHERE entity_id = {u}"));
        q.push(format!("SELECT * FROM satiation_state WHERE entity_id = {u}"));
        q.push(format!("SELECT * FROM player_username_state WHERE entity_id = {u}"));
        // Prospecting: the current search (distance + pointer angle to the
        // next step at the last ping) and its name.
        q.push(format!("SELECT * FROM prospecting_state WHERE entity_id = {u}"));
        q.push(format!("SELECT prospecting_desc.* FROM prospecting_desc JOIN prospecting_state ON prospecting_desc.id = prospecting_state.prospecting_id WHERE prospecting_state.entity_id = {u}"));
        // Steps of the search already uncovered (prospecting window's map).
        q.push(format!("SELECT crumb_trail_exposed_state.* FROM crumb_trail_exposed_state JOIN prospecting_state ON crumb_trail_exposed_state.crumb_trail_entity_id = prospecting_state.crumb_trail_entity_id WHERE prospecting_state.entity_id = {u}"));
        // Gather target (last resource hit): health, type, in-game timer.
        // The joins follow the target, so they only ever hold its rows.
        q.push(format!("SELECT * FROM extract_outcome_state WHERE entity_id = {u}"));
        // `crumb_trail_contribution_lock_state` marks a prospecting prize
        // (Argent Ore, …): its attempts come from `prospecting_state`.
        for table in ["resource_state", "resource_health_state", "resource_growth_timer", "crumb_trail_contribution_lock_state"] {
            q.push(format!("SELECT {table}.* FROM {table} JOIN extract_outcome_state ON {table}.entity_id = extract_outcome_state.target_entity_id WHERE extract_outcome_state.entity_id = {u}"));
        }
        // Trades other players start with the character.
        q.push(format!("SELECT * FROM trade_session_state WHERE acceptor_entity_id = {u}"));
        // Filled market orders waiting at a market (region of the market).
        q.push(format!("SELECT * FROM closed_listing_state WHERE owner_entity_id = {u}"));
        // Dungeon entrances (every one in the region, ~6 per region):
        // location, collapsed / respawn time, building (→ name lookup).
        q.push("SELECT * FROM dungeon_state".to_string());
        for table in ["dimension_network_state", "building_state"] {
            q.push(format!("SELECT {table}.* FROM {table} JOIN dungeon_state ON {table}.entity_id = dungeon_state.entity_id"));
        }
        q.push("SELECT interior_player_count_state.* FROM interior_player_count_state JOIN dungeon_state ON interior_player_count_state.dimension_network_entity_id = dungeon_state.entity_id".to_string());
        // DPS meter: every player's contribution to the enemies the
        // character has hit (`contribution_state`, deleted when the enemy
        // dies).
        // Everyone sharing a claim with the character (DPS meter filter);
        // in the claim's region.
        q.push(format!("SELECT m2.* FROM claim_member_state m2 JOIN claim_member_state m ON m2.claim_entity_id = m.claim_entity_id WHERE m.player_entity_id = {u}"));
        // Combat dimensions (dungeon rooms; ~12 per region): the meter
        // window opens while the player is in one.
        q.push("SELECT * FROM combat_dimension_state".to_string());
        q.push(format!("SELECT c2.* FROM contribution_state c2 JOIN contribution_state c ON c2.enemy_entity_id = c.enemy_entity_id WHERE c.player_entity_id = {u}"));
        q.push(format!("SELECT * FROM buff_desc WHERE buff_type_id = {FOOD_REGEN_TYPE}"));
        q.push(format!("SELECT * FROM buff_desc WHERE buff_type_id = {FOOD_BUFFS_TYPE}"));
        q
    }

    /// Lookups the current rows need (joins can't chain these): crafted
    /// item and building names for the crafts and passive crafts, and the
    /// gather target's type (`resource_desc`, extraction recipe → skill,
    /// growth recipe → timer duration). Only what's referenced right now,
    /// so it never grows: one gather target at a time.
    fn wanted_lookups(&self) -> BTreeSet<String> {
        let mut q = BTreeSet::new();
        for id in self.store.rows("crafting_recipe_desc").filter_map(|r| crafted_item_id(r)) {
            q.insert(format!("SELECT * FROM item_desc WHERE id = {id}"));
        }
        for id in self.store.rows("building_state").filter_map(|r| r.get(3).and_then(int)) {
            q.insert(format!("SELECT * FROM building_desc WHERE id = {id}"));
        }
        // Crafts at the building the player acts on (another player's
        // craft they help with), and the ones found that way: the craft,
        // its recipe, building and position (the fixed set only has the
        // character's own).
        for (building, _, _) in self.recent_actions() {
            q.insert(format!("SELECT * FROM progressive_action_state WHERE building_entity_id = {building}"));
        }
        for id in self.helped.keys() {
            q.insert(format!("SELECT * FROM progressive_action_state WHERE entity_id = {id}"));
            if let Some(row) = self.store.get("progressive_action_state", id) {
                if let Some(recipe) = row.get(4).and_then(int) {
                    q.insert(format!("SELECT * FROM crafting_recipe_desc WHERE id = {recipe}"));
                }
                if let Some(building) = row.get(1).and_then(int) {
                    q.insert(format!("SELECT * FROM building_state WHERE entity_id = {building}"));
                    q.insert(format!("SELECT * FROM location_state WHERE entity_id = {building}"));
                }
            }
        }
        // Claim names of the crafting buildings (3-table joins are
        // refused, so a lookup per claim). Not the dungeons' buildings.
        let active = self.tracked_crafts().filter_map(|r| r.get(1));
        let passive = self.store.rows("passive_craft_state").filter_map(|r| r.get(3));
        let buildings: HashSet<String> = active.chain(passive).map(key).collect();
        for b in buildings {
            if let Some(claim) = self.store.get("building_state", &b).and_then(|b| b.get(1).and_then(int)).filter(|c| *c != 0) {
                q.insert(format!("SELECT * FROM claim_state WHERE entity_id = {claim}"));
            }
        }
        for id in self.store.rows("resource_state").filter_map(|r| r.get(1).and_then(int)) {
            q.insert(format!("SELECT * FROM resource_desc WHERE id = {id}"));
            q.insert(format!("SELECT * FROM extraction_recipe_desc WHERE resource_id = {id}"));
        }
        for id in self.store.rows("resource_growth_timer").filter_map(|r| r.get(3).and_then(int)) {
            q.insert(format!("SELECT * FROM resource_growth_recipe_desc WHERE id = {id}"));
        }
        // Escaped fish: what catching it awards (interaction, from the
        // fixed set → output items → rarity). Only fish types currently
        // out (other placeables' outputs aren't needed).
        let fish: HashSet<i64> = self.escaped_fish_rows().filter_map(|r| r.get(2).and_then(int)).collect();
        let fish_interactions = self.store.rows("placeable_interaction_desc").filter(|i| i.get(2).and_then(int).is_some_and(|id| fish.contains(&id)));
        for id in fish_interactions.flat_map(interaction_outputs) {
            q.insert(format!("SELECT * FROM item_desc WHERE id = {id}"));
        }
        // Dungeon respawn times, per dungeon type.
        for row in self.store.rows("dungeon_state") {
            if let Some(id) = self.store.get("building_state", &key(&row[0])).and_then(|b| b.get(3).and_then(int)) {
                q.insert(format!("SELECT * FROM interior_network_desc WHERE building_id = {id}"));
            }
        }
        // DPS meter: inside a dungeon room (or any interior), every fight
        // there, so the boss is seen from the pull, not only from the
        // player's first hit. Then per enemy its type and health, per type
        // its name and max health, per player their name.
        if let Some(d) = self.position().map(|p| p.dimension).filter(|d| *d != OVERWORLD) {
            q.insert(format!("SELECT contribution_state.* FROM contribution_state JOIN mobile_entity_state ON contribution_state.enemy_entity_id = mobile_entity_state.entity_id WHERE mobile_entity_state.dimension = {d}"));
        }
        // Final room presence: the room's dungeon (network), its rooms,
        // where its collapse triggers are (the final room), and the online
        // players in each room.
        if let Some(d) = self.position().map(|p| p.dimension).filter(|_| self.in_dungeon() == Some(true)) {
            q.insert(format!("SELECT * FROM dimension_description_state WHERE dimension_id = {d}"));
            // Mobs in the room: the enemies there now (their state, to
            // tell them from players, and position) and the room's spawn
            // catalog (herds) → each herd's size.
            q.insert(format!("SELECT enemy_state.* FROM enemy_state JOIN mobile_entity_state ON enemy_state.entity_id = mobile_entity_state.entity_id WHERE mobile_entity_state.dimension = {d}"));
            q.insert(format!("SELECT mobile_entity_state.* FROM mobile_entity_state JOIN enemy_state ON mobile_entity_state.entity_id = enemy_state.entity_id WHERE mobile_entity_state.dimension = {d}"));
            if let Some(instance) = self.instance_of(d) {
                q.insert(format!("SELECT * FROM interior_spawn_desc WHERE interior_instance_id = {instance}"));
                for herd in self.enemy_spawns(instance) {
                    q.insert(format!("SELECT * FROM enemy_ai_params_desc WHERE id = {herd}"));
                }
            }
            if let Some(network) = self.network_of(d) {
                q.insert(format!("SELECT * FROM dimension_description_state WHERE dimension_network_entity_id = {network}"));
                let rooms = self.rooms_of(&network);
                if rooms.len() > 1 {
                    q.insert(format!("SELECT location_state.* FROM location_state JOIN interior_collapse_trigger_state ON location_state.entity_id = interior_collapse_trigger_state.entity_id WHERE interior_collapse_trigger_state.dimension_network_entity_id = {network}"));
                    for room in &rooms {
                        q.insert(format!("SELECT mobile_entity_state.* FROM mobile_entity_state JOIN player_state ON mobile_entity_state.entity_id = player_state.entity_id WHERE mobile_entity_state.dimension = {room} AND player_state.signed_in = true"));
                    }
                    // The door to the boss room: the portal leading there
                    // and where it stands (T7 gathering line).
                    if let Some(last) = self.final_room(&rooms) {
                        q.insert(format!("SELECT * FROM portal_state WHERE destination_dimension = {last}"));
                        q.insert(format!("SELECT location_state.* FROM location_state JOIN portal_state ON location_state.entity_id = portal_state.entity_id WHERE portal_state.destination_dimension = {last}"));
                    }
                }
            }
        }
        let user = self.user.parse::<i64>().ok();
        for row in self.store.rows("contribution_state") {
            if let Some(enemy) = row.get(2).and_then(int) {
                q.insert(format!("SELECT * FROM enemy_state WHERE entity_id = {enemy}"));
                q.insert(format!("SELECT * FROM health_state WHERE entity_id = {enemy}"));
                // Its aggro list: who it aggroed on first (pulled it).
                q.insert(format!("SELECT * FROM threat_state WHERE owner_entity_id = {enemy}"));
                // Its windups (DPS window).
                q.insert(format!("SELECT * FROM attack_timer WHERE attacker_entity_id = {enemy}"));
            }
            if let Some(player) = row.get(1).and_then(int).filter(|p| Some(*p) != user) {
                q.insert(format!("SELECT * FROM player_username_state WHERE entity_id = {player}"));
            }
        }
        // The enemies' attacks being wound up: the action's name and
        // windup, and the target's name.
        for row in self.store.rows("attack_timer") {
            if let Some(action) = row.get(4).and_then(int) {
                q.insert(format!("SELECT * FROM combat_action_desc WHERE id = {action}"));
            }
            if let Some(target) = row.get(3).and_then(int).filter(|t| Some(*t) != user && row.get(2).and_then(int) != Some(*t)) {
                q.insert(format!("SELECT * FROM player_username_state WHERE entity_id = {target}"));
            }
        }
        // Players on those aggro lists (the puller may not have hit it).
        for row in self.store.rows("threat_state") {
            if let Some(player) = row.get(2).and_then(int).filter(|p| Some(*p) != user) {
                q.insert(format!("SELECT * FROM player_username_state WHERE entity_id = {player}"));
            }
        }
        for row in self.store.rows("enemy_state") {
            if let Some(kind) = row.get(5).and_then(tag) {
                q.insert(format!("SELECT * FROM enemy_desc WHERE enemy_type = {kind}"));
            }
        }
        // The T7 boss's weakness window: its buffs and queued casts.
        for nest in self.nests_here() {
            q.insert(format!("SELECT * FROM active_buff_state WHERE entity_id = {nest}"));
            q.insert(format!("SELECT * FROM attack_timer WHERE attacker_entity_id = {nest}"));
            q.insert(format!("SELECT * FROM ability_state WHERE owner_entity_id = {nest}"));
        }
        // Trade partner names.
        for row in self.store.rows("trade_session_state") {
            if let Some(id) = row.get(2).and_then(int) {
                q.insert(format!("SELECT * FROM player_username_state WHERE entity_id = {id}"));
            }
        }
        q
    }

    /// The player's actions in the last [`HELPED_KEEP`]:
    /// `player_action_state` = [auto_id, chunk_index, entity_id,
    /// start_time, duration, target (option), recipe_id (option),
    /// action_type, layer, …] → (target, recipe, start in seconds). The row
    /// keeps the last target and recipe after the action ends (seen live).
    /// Crafting: target = the building. start_time was ms in every row
    /// seen lately, µs in some earlier ones.
    fn recent_actions(&self) -> Vec<(i64, i64, f64)> {
        let now = now();
        // Option = sum: [0, value] (some) or [1, {}] (none).
        let some = |v: Option<&Value>| {
            let v = v?;
            if tag(v)? == 0 { v.as_array()?.get(1).and_then(int) } else { None }
        };
        self.store
            .rows("player_action_state")
            .filter_map(|r| {
                let start = r.get(3)?.as_f64()?;
                let start = if start > 1e14 { start / 1e6 } else { start / 1e3 };
                Some((some(r.get(5))?, some(r.get(6))?, start))
            })
            .filter(|(target, _, start)| *target != 0 && now - start <= HELPED_KEEP)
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
    fn update_helped(&mut self) {
        let now = now();
        let user = self.user.parse::<i64>().ok();
        let mut found = Vec::new();
        for (building, recipe, start) in self.recent_actions() {
            let here: Vec<&Vec<Value>> = self
                .store
                .rows("progressive_action_state")
                .filter(|r| r.get(1).and_then(int) == Some(building) && r.get(4).and_then(int) == Some(recipe))
                .collect();
            if here.iter().any(|r| r.get(7).and_then(int) == user) {
                continue;
            }
            found.extend(here.into_iter().map(|r| (key(&r[0]), start)));
        }
        for (id, start) in found {
            let at = self.helped.entry(id).or_insert(start);
            *at = at.max(start);
        }
        self.helped.retain(|_, at| now - *at <= HELPED_KEEP);
    }

    /// The character's own crafts and the ones they help with (the
    /// lookups also bring other players' crafts at that building).
    fn tracked_crafts(&self) -> impl Iterator<Item = &Vec<Value>> {
        let user = self.user.parse::<i64>().ok();
        self.store
            .rows("progressive_action_state")
            .filter(move |r| r.get(7).and_then(int) == user || self.helped.contains_key(&key(&r[0])))
    }

    fn next_id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id - 1
    }

    /// Messages that bring the lookups in line with [`Self::wanted_lookups`]:
    /// `SubscribeSingle` per new query, `Unsubscribe` per one no longer
    /// referenced. Nothing else is re-sent.
    fn sync_lookups(&mut self) -> Vec<Message> {
        self.update_helped();
        let wanted = self.wanted_lookups();
        let mut messages = Vec::new();
        let stale: Vec<String> = self.lookups.keys().filter(|q| !wanted.contains(*q)).cloned().collect();
        for query in stale {
            let Some(id) = self.lookups.remove(&query) else { continue };
            // If its reply is still on the way, the unsubscribe reply
            // (sent after it) removes those rows again.
            self.pending.remove(&id);
            let request = self.next_id();
            messages.push(json!({"Unsubscribe": {"request_id": request, "query_id": {"id": id}}}));
        }
        for query in wanted {
            if self.lookups.contains_key(&query) {
                continue;
            }
            let id = self.next_id();
            self.lookups.insert(query.clone(), id);
            self.pending.insert(id);
            messages.push(json!({"SubscribeSingle": {"query": query, "request_id": id, "query_id": {"id": id}}}));
        }
        messages.into_iter().map(|m| Message::text(m.to_string())).collect()
    }

    /// A new connection starts empty: the fixed set, then the lookups
    /// again as its rows come in.
    fn reset_connection(&mut self) {
        self.store = Store::default();
        self.lookups.clear();
        self.pending.clear();
        self.stable_pending = true;
    }

    fn stable_message(&self) -> Message {
        Message::text(json!({"SubscribeMulti": {"query_strings": self.stable_queries(), "request_id": STABLE_QUERY, "query_id": {"id": STABLE_QUERY}}}).to_string())
    }

    /// The resource last hit: `extract_outcome_state` = [entity_id,
    /// target_entity_id, last_timestamp, damage, is_crit] → target's
    /// `resource_state` = [entity_id, resource_id, direction],
    /// `resource_health_state` = [entity_id, health], `resource_desc` =
    /// [id, name, …, max_health (4), …, tier (13), tag (14), …],
    /// `extraction_recipe_desc` (by resource_id, column 1) column 15
    /// `experience_per_progress` = [[skill_id, xp], …], and
    /// `resource_growth_timer` = [scheduled_id, scheduled_at (1 = Time),
    /// entity_id, growth_recipe_id] → `resource_growth_recipe_desc` = [id,
    /// resource_id, time [min, max], …]. A used-up resource's rows are
    /// deleted: while the player's last hit still points at it, the last
    /// seen state is kept with health 0 (that's how it "dies"). None while
    /// its type isn't looked up yet, or for a target this feed never saw
    /// alive (e.g. right after traveling).
    fn gather(&mut self) -> Option<Gather> {
        let outcome = self.store.rows("extract_outcome_state").next()?;
        let target = key(outcome.get(1)?);
        let last_hit_at = outcome.get(2).and_then(date)?;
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
        let target = target.to_string();
        let resource_id = self.store.get("resource_state", &target)?.get(1).and_then(int)?;
        let desc = self.store.get("resource_desc", &resource_id.to_string())?;
        let skill = self
            .store
            .rows("extraction_recipe_desc")
            .find(|r| r.get(1).and_then(int) == Some(resource_id))
            .and_then(|r| r.get(15)?.as_array()?.first()?.as_array()?.first().and_then(int));
        let timer = self.store.rows("resource_growth_timer").find(|t| t.get(2).map(key).as_deref() == Some(target.as_str()));
        let ends_at = timer.and_then(|t| {
            let at = t.get(1)?.as_array()?;
            (at.first().and_then(int) == Some(1)).then(|| at.get(1).and_then(date)).flatten()
        });
        let timer_duration = timer
            .and_then(|t| t.get(3).and_then(int))
            .and_then(|id| self.store.get("resource_growth_recipe_desc", &id.to_string()))
            .and_then(|r| r.get(2)?.as_array()?.iter().filter_map(Value::as_f64).reduce(f64::max));
        Some(Gather {
            target: target.clone(),
            name: desc.get(1).and_then(Value::as_str).unwrap_or("Resource").to_string(),
            tier: desc.get(13).and_then(int).filter(|t| *t > 0),
            skill,
            health: self.store.get("resource_health_state", &target).and_then(|h| h.get(1)?.as_f64()),
            max_health: desc.get(4).and_then(Value::as_f64),
            ends_at,
            timer_duration,
            attempts: self.prize_attempts(&target),
            last_hit_at,
        })
    }

    /// Attempts left on a prospecting prize (user request: Argent Ore
    /// "doesn't use health of the resource but some amount of attempts").
    /// The prize resource has a `crumb_trail_contribution_lock_state` =
    /// [entity_id (the resource), crumb_trail_entity_id]; its health stays
    /// at max (`ignore_damage`). What the player can still take is their
    /// `prospecting_state.contribution` (column 8) for that trail: earned
    /// per step found (`prospecting_desc.contribution_per_visited_bread_crumb`,
    /// column 21; Argent Ore 3) and one less per hit; the row is deleted
    /// when it reaches 0 (seen live). So no row for the prize's trail (used
    /// up, or a new search started) = 0 left. Earned = steps found × per
    /// step, at least the most seen for this target.
    fn prize_attempts(&self, target: &str) -> Option<(i64, i64)> {
        let trail = self.store.get("crumb_trail_contribution_lock_state", target)?.get(1).map(key)?;
        let seen = self.last_gather.as_ref().filter(|g| g.target == target).and_then(|g| g.attempts).map_or(0, |a| a.1);
        let Some(row) = self.store.rows("prospecting_state").find(|r| r.get(2).map(key).as_deref() == Some(trail.as_str())) else {
            return Some((0, seen));
        };
        let left = row.get(8).and_then(int).unwrap_or(0).max(0);
        let per_step = row
            .get(1)
            .and_then(int)
            .and_then(|id| self.store.get("prospecting_desc", &id.to_string()))
            .and_then(|d| d.get(21).and_then(int))
            .unwrap_or(0);
        let found = row.get(3).and_then(int).unwrap_or(0);
        Some((left, (found * per_step).max(left).max(seen)))
    }

    /// `placeable_state` rows of escaped fish (`placeable_desc` tag
    /// [`ESCAPED_FISH_TAG`]).
    fn escaped_fish_rows(&self) -> impl Iterator<Item = &Vec<Value>> {
        self.store.rows("placeable_state").filter(|row| {
            let desc = row.get(2).and_then(int).and_then(|id| self.store.get("placeable_desc", &id.to_string()));
            desc.and_then(|d| d.get(2)?.as_str()) == Some(ESCAPED_FISH_TAG)
        })
    }

    /// Fish that escaped from an ocean fish school (user request): the
    /// character's own placeables of tag "Ocean Fishing Fish"
    /// (`placeable_desc` = [id, name, tag, tier, description, rarity, …]),
    /// despawn time from `placeable_growth_timer` (like plants). Reward =
    /// highest rarity among the items its interaction gives
    /// (`placeable_interaction_desc` = [id, verb, placeable_id, …,
    /// output_item_stacks (6) = [[item_id, quantity, …]], …] →
    /// `item_desc` rarity, column 11); "default" (the knowledge item the
    /// One That Got Away also gives) doesn't count.
    fn escaped_fish(&self) -> Vec<EscapedFish> {
        self.escaped_fish_rows()
            .filter_map(|row| {
                let id = key(row.first()?);
                let placeable_id = row.get(2).and_then(int)?;
                let desc = self.store.get("placeable_desc", &placeable_id.to_string())?;
                let reward = self
                    .store
                    .rows("placeable_interaction_desc")
                    .filter(|i| i.get(2).and_then(int) == Some(placeable_id))
                    .flat_map(interaction_outputs)
                    .filter_map(|item| self.store.get("item_desc", &item.to_string())?.get(11).and_then(tag))
                    .filter_map(Rarity::from_tag)
                    .max();
                let ends_at = self.store.rows("placeable_growth_timer").find_map(|t| {
                    (t.get(2).map(key).as_deref() == Some(id.as_str())).then_some(())?;
                    let at = t.get(1)?.as_array()?;
                    (at.first().and_then(int) == Some(1)).then(|| at.get(1).and_then(date)).flatten()
                });
                Some(EscapedFish {
                    id,
                    name: desc.get(1).and_then(Value::as_str).unwrap_or("Escaped fish").to_string(),
                    reward,
                    ends_at,
                })
            })
            .collect()
    }

    /// Drops (user request; see [`crate::core::drops`]): the character's
    /// own placeables whose `placeable_desc` tag is a drop kind (gem
    /// geode, magnetic rock chunk, tree seed, tree stash, animal lure),
    /// with the despawn time from `placeable_growth_timer`.
    fn drops(&self) -> Vec<Drop> {
        self.store
            .rows("placeable_state")
            .filter_map(|row| {
                let id = key(row.first()?);
                let desc = self.store.get("placeable_desc", &row.get(2).and_then(int)?.to_string())?;
                let kind = DropKind::from_tag(desc.get(2)?.as_str()?)?;
                let ends_at = self.store.rows("placeable_growth_timer").find_map(|t| {
                    (t.get(2).map(key).as_deref() == Some(id.as_str())).then_some(())?;
                    let at = t.get(1)?.as_array()?;
                    (at.first().and_then(int) == Some(1)).then(|| at.get(1).and_then(date)).flatten()
                });
                Some(Drop { id, kind, name: desc.get(1)?.as_str()?.to_string(), ends_at })
            })
            .collect()
    }

    /// Started buffs: `active_buff_state.active_buffs[]` =
    /// `[buff_id, [start (Unix s)], duration (s), values]`; inactive entries
    /// have start 0. Which are food: [`Self::food_descs`].
    fn buffs(&self) -> Vec<RawBuff> {
        // By id: the boss's buffs are in this table too.
        let Some(row) = self.store.get("active_buff_state", &self.user) else { return vec![] };
        row.get(1).and_then(super::parse_buffs).unwrap_or_default()
    }

    /// Only food types are subscribed in `buff_desc` = [id, buff_type_id,
    /// name, …].
    fn food_descs(&self) -> HashMap<i64, FoodBuffDesc> {
        self.store
            .rows("buff_desc")
            .filter_map(|d| {
                let id = d.first().and_then(int)?;
                let name = d.get(2).and_then(Value::as_str).unwrap_or("Food buff").to_string();
                Some((id, FoodBuffDesc { name, is_regen: d.get(1).and_then(int) == Some(FOOD_REGEN_TYPE) }))
            })
            .collect()
    }

    /// `player_state` = [teleport_location, entity_id, time_played,
    /// session_start_timestamp, time_signed_in, sign_in_timestamp,
    /// signed_in, traveler_tasks_expiration] (pk is column 1, but the
    /// filtered query returns at most one row). None: the player isn't in
    /// this region.
    fn signed_in(&self) -> Option<bool> {
        self.store.get("player_state", &self.user)?.get(6)?.as_bool()
    }

    /// `character_stats_state` = [entity_id, values]; same `values` as REST
    /// `players/<id>/stats` (1 = max stamina, 19 = max satiation).
    fn stats(&self) -> Option<Vec<f64>> {
        let values = self.store.rows("character_stats_state").next()?.get(1)?.as_array()?;
        Some(values.iter().filter_map(Value::as_f64).collect())
    }

    /// `health_state` = [entity_id, last_health_decrease_timestamp, health,
    /// died_timestamp]; max health is stats value 0.
    fn health(&self) -> Option<f64> {
        // By id: the DPS meter's lookups add enemies' rows.
        self.store.get("health_state", &self.user)?.get(2)?.as_f64()
    }

    /// `mobile_entity_state` = [entity_id, chunk_index, timestamp,
    /// location_x, location_z, destination_x, destination_z, dimension,
    /// is_walking, …]: current position, for movement detection.
    fn position(&self) -> Option<Position> {
        // By id (only the player's row is subscribed, but to be safe).
        let row = self.store.get("mobile_entity_state", &self.user)?;
        Some(Position { x: row.get(3).and_then(int)?, z: row.get(4).and_then(int)?, dimension: row.get(7).and_then(int)? })
    }

    /// The player is in a combat dimension (`combat_dimension_state` =
    /// [dimension_id]: dungeon rooms). None without a position.
    fn in_dungeon(&self) -> Option<bool> {
        let d = self.position()?.dimension;
        Some(d != OVERWORLD && self.store.get("combat_dimension_state", &d.to_string()).is_some())
    }

    /// `dimension_description_state` = [entity_id,
    /// dimension_network_entity_id, collapse_timestamp,
    /// interior_instance_id, ..., dimension_id (8), dimension_type (9)]: a
    /// room's dungeon (network = `dungeon_state.entity_id`).
    fn network_of(&self, dimension: i64) -> Option<String> {
        self.store
            .rows("dimension_description_state")
            .find(|r| r.get(8).and_then(int) == Some(dimension))
            .and_then(|r| r.get(1).map(key))
    }

    /// A room's interior type (`interior_instance_desc` id, column 3).
    fn instance_of(&self, dimension: i64) -> Option<i64> {
        self.store
            .rows("dimension_description_state")
            .find(|r| r.get(8).and_then(int) == Some(dimension))
            .and_then(|r| r.get(3).and_then(int))
    }

    /// The room type's enemy spawns: `interior_spawn_desc` = [id, name,
    /// interior_instance_id, x, z, direction, spawn_type (sum; 5 =
    /// enemy), …, column 13 = the herd's `enemy_ai_params_desc` id] (by
    /// position: the relay names that column `traveler_ruin_entity_id`,
    /// its schema is a version off; checked live, e.g. "5Skitch…" →
    /// params with avg_herd_size 5). One entry per herd.
    fn enemy_spawns(&self, instance: i64) -> Vec<i64> {
        self.store
            .rows("interior_spawn_desc")
            .filter(|r| r.get(2).and_then(int) == Some(instance) && r.get(6).and_then(tag) == Some(5))
            .filter_map(|r| r.get(13).and_then(int))
            .collect()
    }

    /// Enemies alive in the player's dungeon room, of how many it spawns
    /// (user request: percent of mobs still alive). Alive = enemies there
    /// now (dead ones' rows are deleted); total = the room's herds'
    /// `enemy_ai_params_desc` = [id, enemy_type, biome, avg_herd_size (3),
    /// var_herd_size (0 in dungeons), …] summed (checked live: room 382 of
    /// the Armory, 2 × 5 Skitch + 3 × 3 Jakyl = 19 = the live count; the
    /// boss room 1). Total None while the catalog isn't in.
    fn room_mobs(&self) -> Option<RoomMobs> {
        if self.in_dungeon() != Some(true) {
            return None;
        }
        let d = self.position()?.dimension;
        let enemies = self.enemy_ids();
        let alive = self
            .store
            .rows("mobile_entity_state")
            .filter(|r| r.get(7).and_then(int) == Some(d) && enemies.contains(&key(&r[0])))
            .count();
        let total = self.instance_of(d).and_then(|instance| {
            let herds = self.enemy_spawns(instance);
            let sizes: Option<Vec<i64>> = herds
                .iter()
                .map(|h| self.store.get("enemy_ai_params_desc", &h.to_string()).and_then(|p| p.get(3).and_then(int)))
                .collect();
            sizes.filter(|s| !s.is_empty()).map(|s| s.iter().sum::<i64>().max(0) as usize)
        });
        Some(RoomMobs { alive, total: total.map(|t| t.max(alive)) })
    }

    /// Araknir Nests (the T7 dungeon's boss) in the player's room.
    fn nests_here(&self) -> Vec<String> {
        let Some(d) = self.position().map(|p| p.dimension).filter(|_| self.in_dungeon() == Some(true)) else { return vec![] };
        self.store
            .rows("enemy_state")
            .filter(|r| r.get(5).and_then(tag) == Some(NEST_ENEMY_TYPE))
            .map(|r| key(&r[0]))
            .filter(|id| self.store.get("mobile_entity_state", id).and_then(|m| m.get(7).and_then(int)) == Some(d))
            .collect()
    }

    /// The nest's weakness window (user request): its `attack_timer` =
    /// [scheduled_id, scheduled_at (sum, 1 = Time), attacker_entity_id,
    /// defender_entity_id, combat_action_id, …] row for "Defenseless"
    /// (inserted at the cast, `scheduled_at` = when it lands, 1s lead-in;
    /// seen for other attacks: rows arrive the lead-in early) and its
    /// `active_buff_state` "Defenseless" entry (seen live: start + 15s).
    fn boss_weakness(&self) -> Option<BossWeakness> {
        let nests = self.nests_here();
        if nests.is_empty() {
            return None;
        }
        let casting_at = self
            .store
            .rows("attack_timer")
            .filter(|r| r.get(4).and_then(int) == Some(DEFENSELESS_ACTION) && r.get(2).is_some_and(|a| nests.contains(&key(a))))
            .filter_map(|r| date(r.get(1)?.get(1)?))
            .reduce(f64::max);
        let active = nests
            .iter()
            .filter_map(|n| self.store.get("active_buff_state", n)?.get(1).and_then(super::parse_buffs))
            .flatten()
            .filter(|b| b.id == DEFENSELESS_BUFF)
            .map(|b| (b.start, b.start + b.duration))
            .reduce(|a, b| if b.0 > a.0 { b } else { a });
        // `ability_state` = [entity_id, owner_entity_id, ability (sum,
        // 2 = combatAction(id)), cooldown {timestamp (Unix ms), cooldown
        // (s)}]: stamped when the cast lands (BitCraftPublic
        // `set_combat_action_cooldown`; seen live: 29.0 at the buff's start).
        let ready_at = self
            .store
            .rows("ability_state")
            .filter(|r| r.get(1).is_some_and(|o| nests.contains(&key(o))))
            .filter(|r| r.get(2).is_some_and(|a| tag(a) == Some(2) && a.get(1).and_then(int) == Some(DEFENSELESS_ACTION)))
            .filter_map(|r| {
                let cd = r.get(3)?;
                let field = |name: &str, index: usize| match cd {
                    Value::Object(o) => o.get(name),
                    Value::Array(a) => a.get(index),
                    _ => None,
                };
                let at = field("timestamp", 0)?.as_f64()? / 1000.0;
                Some(at + field("cooldown", 1)?.as_f64()?)
            })
            .reduce(f64::max);
        Some(BossWeakness { casting_at, active, ready_at })
    }

    /// Players sharing a claim with the character, the character included:
    /// `claim_member_state` = [entity_id, claim_entity_id,
    /// player_entity_id, user_name, permissions…].
    fn claim_mates(&self) -> Vec<String> {
        self.store.rows("claim_member_state").filter_map(|r| r.get(2).map(key)).collect()
    }

    /// Entities with an `enemy_state` row (to tell mobs' positions from
    /// players').
    fn enemy_ids(&self) -> HashSet<String> {
        self.store.rows("enemy_state").map(|r| key(&r[0])).collect()
    }

    /// The dungeon's rooms (dimension ids), ascending.
    fn rooms_of(&self, network: &str) -> Vec<i64> {
        let mut rooms: Vec<i64> = self
            .store
            .rows("dimension_description_state")
            .filter(|r| r.get(1).map(key).as_deref() == Some(network))
            .filter_map(|r| r.get(8).and_then(int))
            .collect();
        rooms.sort_unstable();
        rooms.dedup();
        rooms
    }

    /// Who's in the dungeon's final room (user request: is everyone at the
    /// boss). Final room = the room holding the dungeon's
    /// `interior_collapse_trigger_state` entities (their `location_state`,
    /// dimension column 4; all in one room, checked live: the Starseeker
    /// Armory's 174 in its boss room). Players = online players'
    /// `mobile_entity_state` rows in each room. Multi-room dungeons only.
    fn presence(&self) -> Option<DungeonPresence> {
        if self.in_dungeon() != Some(true) {
            return None;
        }
        let here = self.position()?.dimension;
        let network = self.network_of(here)?;
        let rooms = self.rooms_of(&network);
        if rooms.len() < 2 {
            return None;
        }
        // The network is the dungeon's `dungeon_state` entity (checked
        // live: the T7 Araknir Den in region 17, rooms 436 / 437).
        let tier = self.dungeons().into_iter().find(|d| d.id == network).and_then(|d| d.tier);
        let final_room = self.final_room(&rooms)?;
        let enemies = self.enemy_ids();
        // (room, x, z) of every online player in the dungeon.
        let players: Vec<(i64, f64, f64)> = self
            .store
            .rows("mobile_entity_state")
            .filter(|r| !enemies.contains(&key(&r[0])))
            .filter_map(|r| Some((r.get(7).and_then(int)?, r.get(3).and_then(int)? as f64 / 1000.0, r.get(4).and_then(int)? as f64 / 1000.0)))
            .filter(|(d, _, _)| rooms.contains(d))
            .collect();
        let in_final = players.iter().filter(|(d, _, _)| *d == final_room).count();
        // T7, in the room with the door to the boss room, all its mobs
        // dead (user request): who's at the door.
        let exit = self
            .exit_portal(final_room)
            .filter(|(room, _, _)| *room == here && tier == Some(crate::core::dungeons::BOSS_ROOM_ALERT_TIER))
            .filter(|_| self.room_mobs().is_some_and(|m| m.alive == 0 && m.total.is_some()))
            .map(|(room, x, z)| ExitGathering {
                near: players.iter().filter(|(d, px, pz)| *d == room && (px - x).hypot(pz - z) <= EXIT_RADIUS).count(),
                in_final,
                total: players.len(),
            });
        Some(DungeonPresence { final_room, in_final, total: players.len(), here: here == final_room, tier, exit })
    }

    /// The final room of these rooms: where the dungeon's
    /// `interior_collapse_trigger_state` entities are (their
    /// `location_state` = [entity_id, chunk_index, x, z, dimension]; portals'
    /// locations are in that table too and don't count).
    fn final_room(&self, rooms: &[i64]) -> Option<i64> {
        let portals: HashSet<String> = self.store.rows("portal_state").map(|r| key(&r[0])).collect();
        let mut triggers: HashMap<i64, usize> = HashMap::new();
        for d in self
            .store
            .rows("location_state")
            .filter(|r| !portals.contains(&key(&r[0])))
            .filter_map(|r| r.get(4).and_then(int))
            .filter(|d| rooms.contains(d))
        {
            *triggers.entry(d).or_default() += 1;
        }
        triggers.into_iter().max_by_key(|(d, n)| (*n, *d)).map(|(d, _)| d)
    }

    /// The door into the final room: `portal_state` = [entity_id,
    /// target_building_entity_id, destination_x, destination_z,
    /// destination_dimension, enabled, ...] leading there, at its
    /// `location_state` (room, x, z in small tiles). Checked live: the
    /// Araknir Den's (region 17) stands in room 436 at 37, 1 (the room's
    /// entrance at 46, 69) and leads to 437.
    fn exit_portal(&self, final_room: i64) -> Option<(i64, f64, f64)> {
        self.store
            .rows("portal_state")
            .filter(|p| p.get(4).and_then(int) == Some(final_room))
            .filter_map(|p| self.store.get("location_state", &key(&p[0])))
            .filter_map(|l| Some((l.get(4).and_then(int)?, l.get(2).and_then(int)? as f64, l.get(3).and_then(int)? as f64)))
            .find(|(room, _, _)| *room != final_room)
    }

    /// Remembers the current position with the time the player last moved
    /// (`mobile_entity_state.timestamp`, column 2, ms), overworld only.
    fn record_position(&mut self) {
        let Some(row) = self.store.get("mobile_entity_state", &self.user) else { return };
        let (Some(at), Some(x), Some(z)) = (row.get(2).and_then(int), row.get(3).and_then(int), row.get(4).and_then(int)) else {
            return;
        };
        if row.get(7).and_then(int) != Some(OVERWORLD) {
            return;
        }
        let entry = (at as f64 / 1000.0, x as f64 / 1000.0, z as f64 / 1000.0);
        if self.positions.back() != Some(&entry) {
            self.positions.push_back(entry);
            if self.positions.len() > POSITIONS_KEPT {
                self.positions.pop_front();
            }
        }
    }

    /// The current search (user request: estimated location of the next
    /// step; see `core::prospecting`). `prospecting_state` = [entity_id,
    /// prospecting_id, crumb_trail_entity_id, completed_steps,
    /// ongoing_step, total_steps, next_crumb_angle [radians],
    /// last_prospection_timestamp, contribution, to_next_node (distance,
    /// small tiles)], name from `prospecting_desc` (column 1). The estimate
    /// starts where the player stood at the ping: the last position whose
    /// movement time isn't after it.
    fn prospect(&mut self) -> Option<Prospect> {
        self.record_position();
        let row = self.store.rows("prospecting_state").next()?;
        let pinged_at = row.get(7).and_then(date)?;
        let name = row
            .get(1)
            .and_then(int)
            .and_then(|id| self.store.get("prospecting_desc", &id.to_string()))
            .and_then(|d| d.get(1)?.as_str().map(str::to_string))
            .unwrap_or_else(|| "Prospecting".into());
        let angles: Vec<f64> = row.get(6)?.as_array()?.iter().filter_map(Value::as_f64).collect();
        let distance = row.get(9).and_then(Value::as_f64)?;
        let origin = self.positions.iter().rev().find(|(at, _, _)| *at <= pinged_at + 0.5).map(|&(_, x, z)| (x, z));
        let target = origin.and_then(|o| prospecting::estimate(o, distance, &angles));
        let trail = row.get(2).map(key)?;
        // `crumb_trail_exposed_state` = [crumb_trail_entity_id,
        // exposed_locations [{x, z, dimension}], exposed_herd_entity_id]
        // (small tiles; locations are arrays in both reply shapes).
        let found = self
            .store
            .get("crumb_trail_exposed_state", &trail)
            .and_then(|r| r.get(1)?.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|l| {
                let l = l.as_array()?;
                Some((l.first()?.as_f64()?, l.get(1)?.as_f64()?))
            })
            .collect();
        Some(Prospect {
            trail,
            name,
            completed: row.get(3).and_then(int)?,
            total: row.get(5).and_then(int)?,
            pinged_at,
            origin,
            distance,
            angles: prospecting::angle_range(&angles).unwrap_or_default(),
            target,
            found,
            earlier_ping: false,
        })
    }

    /// `experience_state` = [entity_id, experience_stacks [[skill_id,
    /// quantity], …]].
    fn experience(&self) -> Option<Vec<(i64, i64)>> {
        let stacks = self.store.rows("experience_state").next()?.get(1)?.as_array()?;
        Some(stacks.iter().filter_map(|s| Some((int(s.get(0)?)?, int(s.get(1)?)?))).collect())
    }

    /// `stamina_state` = [entity_id, last_stamina_decrease_timestamp,
    /// stamina].
    fn stamina(&self) -> Option<f64> {
        self.store.rows("stamina_state").next()?.get(2)?.as_f64()
    }

    /// `satiation_state` = [entity_id, satiation].
    fn satiation(&self) -> Option<f64> {
        self.store.rows("satiation_state").next()?.get(1)?.as_f64()
    }

    /// `player_username_state` = [entity_id, username].
    /// (By id: trade partners' names are in the same table.)
    fn username(&self) -> Option<String> {
        self.store.get("player_username_state", &self.user)?.get(1)?.as_str().map(str::to_string)
    }

    /// Trades offered to the character: `trade_session_state` = [entity_id,
    /// status (0 sessionOffered, 1 sessionAccepted, 2 initiatorAccepted,
    /// 3 acceptorAccepted, 4 sessionResolved), initiator_entity_id,
    /// acceptor_entity_id, initiator_offer, acceptor_offer, updated_at,
    /// resolution_message]; only status 0. Name via `player_username_state`.
    fn trade_offers(&self) -> Vec<TradeOffer> {
        self.store
            .rows("trade_session_state")
            .filter(|r| r.get(1).and_then(tag) == Some(0))
            .map(|r| TradeOffer {
                id: key(&r[0]),
                from: r
                    .get(2)
                    .and_then(|i| self.store.get("player_username_state", &key(i)))
                    .and_then(|u| u.get(1)?.as_str().map(str::to_string)),
            })
            .collect()
    }

    /// Filled orders to collect: `closed_listing_state` = [entity_id,
    /// owner_entity_id, claim_entity_id, item_stack, timestamp], item_stack
    /// = {item_id, quantity, item_type (0 Item, 1 Cargo), durability}
    /// (object in subscribe replies, array in updates). Coins = item 1.
    /// None when there's nothing.
    fn market(&self, region: i64) -> Option<MarketCollect> {
        let mut m = MarketCollect { region, coins: 0, items: 0 };
        let mut any = false;
        for row in self.store.rows("closed_listing_state") {
            let Some(stack) = row.get(3) else { continue };
            let field = |name: &str, index: usize| match stack {
                Value::Object(o) => o.get(name),
                Value::Array(a) => a.get(index),
                _ => None,
            };
            let item = field("item_id", 0).and_then(int);
            let quantity = field("quantity", 1).and_then(int).unwrap_or(0);
            let cargo = field("item_type", 2).and_then(tag) == Some(1);
            any = true;
            if item == Some(1) && !cargo {
                m.coins += quantity;
            } else {
                m.items += quantity;
            }
        }
        any.then_some(m)
    }

    /// Dungeon entrances: `dungeon_state` = [entity_id, location {x, z,
    /// dimension}] (small hex tiles; an object in subscribe replies, an
    /// array in updates), `dimension_network_state` (same entity id) =
    /// [entity_id, building_id, collapse_respawn_timestamp, rent_entity_id,
    /// claim_entity_id, entrance_dimension_id, is_collapsed]. The timestamp
    /// (Unix ms) is 0 while open, the collapse time once cleared (still not
    /// collapsed), then the respawn time while collapsed (seen live).
    /// Name via `building_state` → `building_desc`, respawn time via
    /// `interior_network_desc` = [building_id, dimension_type,
    /// trigger_collapse_time, respawn_time, …], players inside via
    /// `interior_player_count_state` = [entity_id,
    /// dimension_network_entity_id, player_count]. Tier = `building_desc`
    /// functions (column 1, `[[function_type, level, …]]`) level: dungeons
    /// have one function (type 999) whose level orders them (1 Giant Skitch
    /// Dungeon … 7 Araknir Den; `interior_instance_desc.tier` is 1 for all).
    /// Skipped until its name and state are in.
    fn dungeons(&self) -> Vec<Dungeon> {
        self.store
            .rows("dungeon_state")
            .filter_map(|row| {
                let id = key(row.first()?);
                let location = row.get(1)?;
                let field = |name: &str, index: usize| match location {
                    Value::Object(o) => o.get(name).and_then(Value::as_f64),
                    Value::Array(a) => a.get(index).and_then(Value::as_f64),
                    _ => None,
                };
                let network = self.store.get("dimension_network_state", &id)?;
                let collapsed = network.get(6)?.as_bool()?;
                let timestamp = network.get(2).and_then(Value::as_f64).filter(|ms| *ms > 0.0).map(|ms| ms / 1000.0);
                let desc_id = self.store.get("building_state", &id).and_then(|b| b.get(3).and_then(int));
                let respawn_time = desc_id
                    .and_then(|d| self.store.get("interior_network_desc", &d.to_string()))
                    .and_then(|n| n.get(3).and_then(Value::as_f64));
                let tier = desc_id
                    .and_then(|d| self.store.get("building_desc", &d.to_string()))
                    .and_then(|b| b.get(1)?.as_array()?.first()?.as_array()?.get(1).and_then(int))
                    .filter(|t| *t > 0);
                let players = self
                    .store
                    .rows("interior_player_count_state")
                    .find(|p| p.get(1).map(key).as_deref() == Some(id.as_str()))
                    .and_then(|p| p.get(2).and_then(int));
                Some(Dungeon {
                    name: self.building_name(&row[0])?,
                    id,
                    x: field("x", 0)?,
                    z: field("z", 1)?,
                    collapsed,
                    collapses_at: timestamp.filter(|_| !collapsed),
                    respawn_at: timestamp.filter(|_| collapsed),
                    respawn_time,
                    players,
                    tier,
                })
            })
            .collect()
    }

    /// Enemies being fought, for the DPS meter: `contribution_state` =
    /// [entity_id, player_entity_id, enemy_entity_id, contribution (‰ of
    /// the enemy's max health)], the enemy's `enemy_state` = [entity_id,
    /// herd_entity_id, direction, status, last_ranged_attack_timestamp,
    /// enemy_type (sum; tag = `enemy_desc.enemy_type`)] → `enemy_desc` =
    /// [enemy_type, name, …, max_health (12), …], `health_state` = [entity_id,
    /// last_health_decrease_timestamp, health, died_timestamp], players'
    /// names from `player_username_state`.
    fn fights(&self) -> Vec<Fight> {
        let mut fights: std::collections::BTreeMap<String, Fight> = std::collections::BTreeMap::new();
        for row in self.store.rows("contribution_state") {
            let (Some(player), Some(enemy), Some(value)) = (row.get(1), row.get(2), row.get(3).and_then(Value::as_f64)) else { continue };
            let (player, enemy) = (key(player), key(enemy));
            let fight = fights.entry(enemy.clone()).or_insert_with(|| {
                let kind = self.store.get("enemy_state", &enemy).and_then(|e| e.get(5).and_then(tag));
                let desc = kind.and_then(|kind| self.store.get("enemy_desc", &kind.to_string()));
                Fight {
                    kind,
                    name: desc.and_then(|d| d.get(1)?.as_str().map(str::to_string)),
                    max_health: desc.and_then(|d| d.get(12)?.as_f64()).filter(|h| *h > 0.0),
                    health: self.store.get("health_state", &enemy).and_then(|h| h.get(2)?.as_f64()),
                    enemy,
                    contributions: Vec::new(),
                    threat: Vec::new(),
                    casts: Vec::new(),
                }
            });
            let name = self.player_name(&player);
            let row = row.first().and_then(int).unwrap_or(i64::MAX);
            fight.contributions.push(Contribution { row, player, name, value });
        }
        // `threat_state` = [entity_id, owner_entity_id (the enemy),
        // target_entity_id (the player), threat]; ids only go up.
        for row in self.store.rows("threat_state") {
            let (Some(id), Some(owner), Some(target)) = (row.first().and_then(int), row.get(1), row.get(2)) else { continue };
            if let Some(fight) = fights.get_mut(&key(owner)) {
                let player = key(target);
                let name = self.player_name(&player);
                let threat = row.get(3).and_then(Value::as_f64).unwrap_or(0.0);
                fight.threat.push(Threat { row: id, player, name, threat });
            }
        }
        // `attack_timer` = [scheduled_id, scheduled_at (sum, 1 = Time),
        // attacker_entity_id, defender_entity_id, combat_action_id, …]:
        // inserted at the cast, deleted when it lands. `combat_action_desc`
        // = [name, id, …, lead_in_time (7), …] (pk is the name, so found
        // by id).
        for row in self.store.rows("attack_timer") {
            let (Some(attacker), Some(lands_at)) = (row.get(2).map(key), row.get(1).and_then(|s| date(s.get(1)?))) else { continue };
            let Some(fight) = fights.get_mut(&attacker) else { continue };
            let action = row.get(4).and_then(int);
            let desc = self.store.rows("combat_action_desc").find(|d| d.get(1).and_then(int) == action);
            let target = row.get(3).map(key).filter(|t| *t != attacker);
            fight.casts.push(Cast {
                name: desc.and_then(|d| d.first()?.as_str().map(str::to_string)),
                lands_at,
                lead_in: desc.and_then(|d| d.get(7)?.as_f64()).filter(|l| *l > 0.0),
                target_name: target.as_deref().and_then(|t| self.player_name(t)),
                target,
            });
        }
        fights.into_values().collect()
    }

    fn player_name(&self, player: &str) -> Option<String> {
        self.store.get("player_username_state", player).and_then(|u| u.get(1)?.as_str().map(str::to_string))
    }

    /// Building name via `building_state` → `building_desc`.
    fn building_name(&self, building_entity: &Value) -> Option<String> {
        self.store
            .get("building_state", &key(building_entity))
            .and_then(|b| b.get(3).and_then(int))
            .and_then(|id| self.store.get("building_desc", &id.to_string()))
            .and_then(|d| d.get(2)?.as_str().map(str::to_string))
    }

    /// Claim and overworld position of a crafting building:
    /// `building_state` = [entity_id, claim_entity_id, …] → `claim_state` =
    /// [entity_id, owner_player, owner_building, name, neutral];
    /// `location_state` = [entity_id, chunk_index, x, z, dimension] (small
    /// tiles, like `dungeon_state`).
    fn site(&self, building_entity: &Value) -> Site {
        let building = key(building_entity);
        let claim_id = self.store.get("building_state", &building).and_then(|b| b.get(1)).filter(|c| int(c).is_some_and(|c| c != 0)).map(key);
        let claim = claim_id.as_ref().and_then(|c| self.store.get("claim_state", c)).and_then(|c| c.get(3)?.as_str()).filter(|n| !n.is_empty()).map(str::to_string);
        let location = self.store.get("location_state", &building).and_then(|l| {
            let dimension = l.get(4).and_then(int)?;
            (dimension == OVERWORLD).then_some((l.get(2)?.as_f64()?, l.get(3)?.as_f64()?))
        });
        Site { claim_id, claim, location }
    }

    /// Active crafts: `progressive_action_state` = [entity_id,
    /// building_entity_id, function_type, progress, recipe_id, craft_count,
    /// last_crit_outcome, owner, lock_expiration, preparation]. Total =
    /// recipe `actions_required` (column 14) × craft_count (matches REST
    /// `totalActionsRequired`).
    fn crafts(&self) -> Vec<CraftInfo> {
        self.tracked_crafts()
            .map(|row| {
                let recipe = self.store.get("crafting_recipe_desc", &key(&row[4]));
                let item = recipe
                    .and_then(|r| crafted_item_id(r))
                    .and_then(|id| self.store.get("item_desc", &id.to_string()));
                let item_name = item.and_then(|r| r.get(1)?.as_str());
                let (kind, tier) = item_kind(item);
                let progress = row.get(3).and_then(int).unwrap_or(0);
                let count = row.get(5).and_then(int).unwrap_or(1);
                let per_item = recipe.and_then(|r| r.get(14).and_then(int)).unwrap_or(0);
                let total = per_item * count;
                CraftInfo {
                    id: key(&row[0]),
                    name: PassiveCraftTracker::display_name(recipe.and_then(|r| r.get(1)?.as_str()), item_name),
                    building: self.building_name(&row[1]),
                    progress,
                    total,
                    completed: progress >= total,
                    kind,
                    tier,
                    // `experience_per_progress` (column 12) = [[skill_id, xp], …].
                    skill: recipe.and_then(|r| r.get(12)?.as_array()?.first()?.as_array()?.first().and_then(int)),
                    site: self.site(&row[1]),
                }
            })
            // Recipe not loaded yet: total unknown (0 would look finished).
            .filter(|c| c.total > 0)
            .collect()
    }

    fn passive_crafts(&self) -> Vec<PassiveCraft> {
        self.store
            .rows("passive_craft_state")
            .map(|row| {
                let recipe = self.store.get("crafting_recipe_desc", &key(&row[2]));
                let item_id = recipe.and_then(|r| crafted_item_id(r));
                let item = item_id.and_then(|id| self.store.get("item_desc", &id.to_string()));
                let item_name = item.and_then(|r| r.get(1)?.as_str());
                let (kind, tier) = item_kind(item);
                let building = self.building_name(&row[3]);
                // status: 0 Queued, 1 Processing, 2 Complete.
                let status = row.get(5).and_then(tag);
                PassiveCraft {
                    id: key(&row[0]),
                    name: PassiveCraftTracker::display_name(recipe.and_then(|r| r.get(1)?.as_str()), item_name),
                    building: building.unwrap_or_else(|| "Building".into()),
                    // Queued: not started; end unknown until Processing.
                    started_at: if status == Some(0) { None } else { row.get(4).and_then(date) },
                    reported_complete: status == Some(2),
                    duration: recipe.and_then(|r| r.get(2)?.as_f64()),
                    kind,
                    tier,
                    site: self.site(&row[3]),
                }
            })
            .collect()
    }

    /// Plants: `placeable_state` = [entity_id, owner, placeable_id,
    /// direction] → `placeable_desc` = [id, name, tag, tier, …]. Growth end:
    /// `placeable_growth_timer` = [scheduled_id, scheduled_at (sum: 0
    /// Interval, 1 Time), entity_id, growth_recipe_id]. Catalog duration:
    /// `placeable_growth_desc` = [id, placeable_id, time [min, max], …].
    fn plants(&mut self, initial: bool) -> Vec<Plant> {
        let now = now();
        let mut growing = HashSet::new();
        let mut plants = Vec::new();
        let ends: HashMap<String, f64> = self
            .store
            .rows("placeable_growth_timer")
            .filter_map(|t| {
                let at = t.get(1)?.as_array()?;
                if at.first().and_then(int) != Some(1) {
                    return None;
                }
                Some((key(t.get(2)?), at.get(1).and_then(date)?))
            })
            .collect();
        let durations: HashMap<i64, f64> = self
            .store
            .rows("placeable_growth_desc")
            .filter_map(|d| {
                let max = d.get(2)?.as_array()?.iter().filter_map(Value::as_f64).reduce(f64::max)?;
                Some((d.get(1).and_then(int)?, max))
            })
            .collect();
        let rows: Vec<Vec<Value>> = self.store.rows("placeable_state").cloned().collect();
        for row in rows {
            let id = key(&row[0]);
            let Some(placeable_id) = row.get(2).and_then(int) else { continue };
            let Some(desc) = self.store.get("placeable_desc", &placeable_id.to_string()) else { continue };
            let Some(name) = desc.get(1).and_then(Value::as_str).map(str::to_string) else { continue };
            // Escaped fish and the other tracked placeables (a "Growing
            // Sagi Bird" isn't a crop) have their own lists.
            let tag = desc.get(2).and_then(Value::as_str).unwrap_or_default();
            if tag == ESCAPED_FISH_TAG || Category::from_tag(tag).is_some() || DropKind::from_tag(tag).is_some() {
                continue;
            }
            let tier = desc.get(3).and_then(int).unwrap_or(0);
            if name.starts_with("Growing ") {
                growing.insert(id.clone());
                if !initial && !self.growing_ids.contains(&id) {
                    self.growing_since.entry(id.clone()).or_insert(now);
                }
            } else {
                self.growing_since.remove(&id);
            }
            plants.push(Plant {
                name,
                tier,
                reported_end: ends.get(&id).copied(),
                started_growing_at: self.growing_since.get(&id).copied(),
                growth_duration: durations.get(&placeable_id).copied(),
            });
        }
        self.growing_ids = growing;
        plants
    }

    /// Placeables other than crops (trees, animals, traps, lobster traps,
    /// sifters, …; [`Category::from_tag`]). Stage from the catalog
    /// ([`placeables::classify`]): `placeable_growth_desc` = [id,
    /// placeable_id, time [min, max], outcomes, show_time_left,
    /// outcomes_v_2 (option of [[probability, placeable_id, …]])],
    /// `placeable_interaction_desc` = [id, verb_phrase, placeable_id, …,
    /// output_item_stacks (6), …, on_destroy_outcomes (19, like
    /// outcomes_v_2)]. Timer end: `placeable_growth_timer`, like plants.
    fn placeables(&mut self, initial: bool) -> Vec<Placeable> {
        let now = now();
        let ends: HashMap<String, f64> = self
            .store
            .rows("placeable_growth_timer")
            .filter_map(|t| {
                let at = t.get(1)?.as_array()?;
                (at.first().and_then(int) == Some(1)).then_some(())?;
                Some((key(t.get(2)?), at.get(1).and_then(date)?))
            })
            .collect();
        let mut growth: HashMap<i64, (Vec<i64>, Option<f64>)> = HashMap::new();
        for d in self.store.rows("placeable_growth_desc") {
            let Some(id) = d.get(1).and_then(int) else { continue };
            let max = d.get(2).and_then(Value::as_array).and_then(|t| t.iter().filter_map(Value::as_f64).reduce(f64::max));
            let outcomes = match d.get(5).map(outcome_ids) {
                Some(Some(ids)) => ids,
                // No v2 outcomes: the old list ([[probability, id]]).
                _ => d.get(3).and_then(Value::as_array).into_iter().flatten().filter_map(entry_placeable).filter(|id| *id != 0).collect(),
            };
            let g = growth.entry(id).or_default();
            g.0.extend(outcomes);
            g.1 = match (g.1, max) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            };
        }
        let mut interactions: HashMap<i64, Vec<Interaction>> = HashMap::new();
        for i in self.store.rows("placeable_interaction_desc") {
            let Some(id) = i.get(2).and_then(int) else { continue };
            interactions.entry(id).or_default().push(Interaction {
                verb: i.get(1).and_then(Value::as_str).unwrap_or_default().to_string(),
                gives_items: i.get(6).and_then(Value::as_array).is_some_and(|a| !a.is_empty()),
                turns_into: i.get(19).and_then(outcome_ids).unwrap_or_default(),
            });
        }
        let mut list = Vec::new();
        let mut seen = HashMap::new();
        for row in self.store.rows("placeable_state") {
            let id = key(&row[0]);
            let Some(placeable_id) = row.get(2).and_then(int) else { continue };
            let Some(desc) = self.store.get("placeable_desc", &placeable_id.to_string()) else { continue };
            let tag = desc.get(2).and_then(Value::as_str).unwrap_or_default();
            let Some(category) = Category::from_tag(tag) else { continue };
            let name = desc.get(1).and_then(Value::as_str).unwrap_or_default().to_string();
            // Same stage as before: keep when it was seen starting.
            let started_at = match self.stage_seen.get(&id) {
                Some((pid, at)) if *pid == placeable_id => *at,
                _ => (!initial).then_some(now),
            };
            seen.insert(id.clone(), (placeable_id, started_at));
            let timer = growth.get(&placeable_id);
            let stage = placeables::classify(timer.map(|g| g.0.as_slice()), interactions.get(&placeable_id).map_or(&[], Vec::as_slice));
            list.push(Placeable {
                kind: placeables::kind(category, tag, &name),
                tier: desc.get(3).and_then(int).filter(|t| *t > 0),
                category,
                stage,
                ends_at: ends.get(&id).copied(),
                started_at,
                duration: timer.and_then(|g| g.1),
                name,
                id,
            });
        }
        self.stage_seen = seen;
        list
    }
}

/// Placeable ids of an outcome list: option `[0 (some), [[probability,
/// placeable_id, radius_min, radius_max], …]]` (entries may be objects);
/// despawn (0) left out. None: the option is none.
fn outcome_ids(v: &Value) -> Option<Vec<i64>> {
    let list = match v {
        Value::Array(a) if a.len() == 2 && a[0].is_number() => (int(&a[0]) == Some(0)).then(|| a[1].as_array()).flatten()?,
        Value::Object(o) => o.get("some")?.as_array()?,
        _ => return None,
    };
    Some(list.iter().filter_map(entry_placeable).filter(|id| *id != 0).collect())
}

/// `placeable_id` of an outcome entry: `[probability, placeable_id, …]` or
/// an object.
fn entry_placeable(entry: &Value) -> Option<i64> {
    match entry {
        Value::Array(a) => a.get(1).and_then(int),
        Value::Object(o) => o.get("placeable_id").and_then(int),
        _ => None,
    }
}

/// Item ids a `placeable_interaction_desc` row gives (column 6,
/// `output_item_stacks` = [[item_id, quantity, …], …]).
fn interaction_outputs(row: &Vec<Value>) -> Vec<i64> {
    let stacks = row.get(6).and_then(Value::as_array).into_iter().flatten();
    stacks.filter_map(|s| s.as_array()?.first().and_then(int)).collect()
}

/// `item_desc` tag (column 10, "Ingot") and tier (column 9).
fn item_kind(item: Option<&Vec<Value>>) -> (Option<String>, Option<i64>) {
    let Some(item) = item else { return (None, None) };
    (item.get(10).and_then(Value::as_str).map(str::to_string), item.get(9).and_then(int))
}

/// Everything one region's database has for the character, after an update.
#[derive(Default)]
pub struct RegionData {
    pub crafts: Vec<CraftInfo>,
    pub passive: Vec<PassiveCraft>,
    pub plants: Vec<Plant>,
    /// Placeables other than crops (trees, traps, sifters, …).
    pub placeables: Vec<Placeable>,
    /// Player's started buffs (meaningful in the player's region only).
    pub buffs: Vec<RawBuff>,
    pub food_descs: HashMap<i64, FoodBuffDesc>,
    /// Character rows; Some only in the region the player is in.
    pub signed_in: Option<bool>,
    pub stats: Option<Vec<f64>>,
    pub health: Option<f64>,
    pub position: Option<Position>,
    pub in_dungeon: Option<bool>,
    pub presence: Option<DungeonPresence>,
    pub room_mobs: Option<RoomMobs>,
    pub weakness: Option<BossWeakness>,
    /// Players sharing a claim with the character (claims in this region).
    pub claim_mates: Vec<String>,
    pub experience: Option<Vec<(i64, i64)>>,
    pub stamina: Option<f64>,
    pub satiation: Option<f64>,
    pub username: Option<String>,
    pub gather: Option<Gather>,
    pub prospect: Option<Prospect>,
    pub trades: Vec<TradeOffer>,
    /// Filled orders at this region's markets.
    pub market: Option<MarketCollect>,
    pub escaped_fish: Vec<EscapedFish>,
    /// Geodes, tree stashes, animal lures, … (see `core::drops`).
    pub drops: Vec<Drop>,
    pub dungeons: Vec<Dungeon>,
    /// Enemies with contribution rows (DPS meter).
    pub fights: Vec<Fight>,
}

pub enum RegionUpdate {
    State(RelayState),
    Data(RegionData),
}

/// "module is still loading its initial state from upstream; retry shortly"
/// (relay restarting) vs a lasting refusal (e.g. region not mirrored).
pub fn is_transient(reason: &str) -> bool {
    reason.contains("loading") || reason.contains("retry")
}

/// Follows `user`'s rows in one region's database until cancelled.
pub async fn run(user: String, region: i64, emit: impl Fn(RegionUpdate)) {
    let mut feed = Feed::new(user);
    let mut backoff = Duration::from_secs(1);
    loop {
        emit(RegionUpdate::State(RelayState::Connecting));
        let wait = match session(&mut feed, region, &emit, &mut backoff).await {
            Err(reason) => {
                // "module is still loading its initial state from upstream;
                // retry shortly" happens while the relay restarts.
                let transient = is_transient(&reason);
                emit(RegionUpdate::State(RelayState::Unavailable(reason)));
                if transient { backoff.max(Duration::from_secs(5)) } else { REFUSED_RETRY }
            }
            // Dropped or couldn't connect: disconnected until the retry.
            Ok(()) => {
                emit(RegionUpdate::State(RelayState::Disconnected));
                backoff
            }
        };
        tokio::time::sleep(wait).await;
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

/// Ok(()) = connection dropped (retry); Err = subscription refused.
async fn session(
    feed: &mut Feed,
    region: i64,
    emit: &impl Fn(RegionUpdate),
    backoff: &mut Duration,
) -> Result<(), String> {
    let port = PORT_BASE + region;
    let url = format!("wss://{HOST}:{port}/v1/database/idc-{region}/subscribe?compression=None");
    let Ok(mut request) = url.into_client_request() else { return Ok(()) };
    request.headers_mut().insert("Sec-WebSocket-Protocol", "v1.json.spacetimedb".parse().expect("header"));
    let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(64 << 20))
        .max_frame_size(Some(64 << 20));
    let connect = tokio_tungstenite::connect_async_with_config(request, Some(config), false);
    let ws = match timeout(Duration::from_secs(20), connect).await {
        Ok(Ok((ws, _))) => ws,
        // Ports without a mirrored region behind them answer nginx 502:
        // a lasting refusal (retried every 5 min), not a dropped connection.
        Ok(Err(tokio_tungstenite::tungstenite::Error::Http(response))) if response.status().as_u16() == 502 => {
            return Err(format!("region {region} not mirrored (HTTP 502)"));
        }
        _ => return Ok(()),
    };
    let (mut sink, mut stream) = ws.split();
    feed.reset_connection();
    if sink.send(feed.stable_message()).await.is_err() {
        return Ok(());
    }
    let mut ping = interval(Duration::from_secs(15));
    ping.tick().await;
    let mut awaiting_pong: Option<tokio::time::Instant> = None;
    // First data of this connection: plants already growing weren't just
    // seen switching to growing.
    let mut first_data = true;

    loop {
        tokio::select! {
            message = stream.next() => {
                let text = match message {
                    Some(Ok(Message::Text(t))) => t.to_string(),
                    Some(Ok(Message::Binary(b))) => String::from_utf8_lossy(&b).into_owned(),
                    Some(Ok(Message::Pong(_))) => { awaiting_pong = None; continue }
                    Some(Ok(_)) => continue,
                    Some(Err(_)) | None => return Ok(()),
                };
                let Ok(message) = serde_json::from_str::<Value>(&text) else { continue };
                let kind = message.as_object().and_then(|o| o.keys().next().cloned()).unwrap_or_default();
                let body = &message[kind.as_str()];
                let query_id = body.pointer("/query_id/id").and_then(Value::as_u64).map(|id| id as u32);
                // BITCRAFT_DEBUG: log everything except the frequent updates.
                if std::env::var_os("BITCRAFT_DEBUG").is_some() && kind != "TransactionUpdate" {
                    let tables: Vec<String> = changes(&kind, body)
                        .iter()
                        .map(|t| format!("{}:{}", t["table_name"].as_str().unwrap_or("?"), t["num_rows"]))
                        .collect();
                    let extra = if tables.is_empty() { text.chars().take(300).collect::<String>() } else { String::new() };
                    eprintln!("relay idc-{region}: {kind} {query_id:?} {tables:?} {extra}");
                }
                match kind.as_str() {
                    "SubscriptionError" => {
                        let error = body["error"].as_str().unwrap_or("subscription refused").to_string();
                        match query_id {
                            // A lookup failed: drop it, keep the connection.
                            Some(id) if id != STABLE_QUERY => {
                                eprintln!("relay idc-{region}: lookup {id} refused: {error}");
                                feed.lookups.retain(|_, q| *q != id);
                                feed.pending.remove(&id);
                            }
                            // The fixed set (or the connection) was refused.
                            _ => return Err(error),
                        }
                    }
                    "SubscribeMultiApplied" if query_id == Some(STABLE_QUERY) => feed.stable_pending = false,
                    "SubscribeApplied" => {
                        if let Some(id) = query_id {
                            feed.pending.remove(&id);
                        }
                    }
                    "UnsubscribeApplied" | "TransactionUpdate" => {}
                    _ => continue,
                }
                feed.store.apply(&changes(&kind, body));
                *backoff = Duration::from_secs(1);
                for m in feed.sync_lookups() {
                    if sink.send(m).await.is_err() {
                        return Ok(());
                    }
                }
                // Hold the data until the fixed set and every pending lookup
                // are in, so names never show half-resolved.
                if feed.stable_pending || !feed.pending.is_empty() {
                    continue;
                }
                emit(RegionUpdate::State(RelayState::Live));
                emit(RegionUpdate::Data(RegionData {
                    crafts: feed.crafts(),
                    passive: feed.passive_crafts(),
                    plants: feed.plants(first_data),
                    placeables: feed.placeables(first_data),
                    buffs: feed.buffs(),
                    food_descs: feed.food_descs(),
                    signed_in: feed.signed_in(),
                    stats: feed.stats(),
                    health: feed.health(),
                    position: feed.position(),
                    in_dungeon: feed.in_dungeon(),
                    presence: feed.presence(),
                    room_mobs: feed.room_mobs(),
                    weakness: feed.boss_weakness(),
                    claim_mates: feed.claim_mates(),
                    experience: feed.experience(),
                    stamina: feed.stamina(),
                    satiation: feed.satiation(),
                    username: feed.username(),
                    gather: feed.gather(),
                    prospect: feed.prospect(),
                    trades: feed.trade_offers(),
                    market: feed.market(region),
                    escaped_fish: feed.escaped_fish(),
                    drops: feed.drops(),
                    dungeons: feed.dungeons(),
                    fights: feed.fights(),
                }));
                first_data = false;
            },
            _ = ping.tick() => {
                if awaiting_pong.is_some_and(|sent| sent.elapsed() >= Duration::from_secs(10)) {
                    return Ok(());
                }
                if sink.send(Message::Ping(Vec::new().into())).await.is_err() {
                    return Ok(());
                }
                awaiting_pong.get_or_insert_with(tokio::time::Instant::now);
            },
        }
    }
}

/// The table updates a server message carries: `SubscribeMultiApplied` /
/// `UnsubscribeMultiApplied` → `update.tables`, `SubscribeApplied` /
/// `UnsubscribeApplied` → `rows.table_rows` (one table),
/// `TransactionUpdate` → `status.Committed.tables`.
fn changes(kind: &str, body: &Value) -> Vec<Value> {
    let list = match kind {
        "SubscribeMultiApplied" | "UnsubscribeMultiApplied" => body.pointer("/update/tables"),
        "SubscribeApplied" | "UnsubscribeApplied" => {
            return body.pointer("/rows/table_rows").cloned().into_iter().collect();
        }
        "TransactionUpdate" => body.pointer("/status/Committed/tables"),
        _ => None,
    };
    list.and_then(Value::as_array).cloned().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `TransactionUpdate` table update for `table`.
    fn update(table: &str, deletes: &[&str], inserts: &[&str]) -> Value {
        json!({"table_name": table, "updates": [{"deletes": deletes, "inserts": inserts}]})
    }

    fn sent(messages: Vec<Message>) -> Vec<String> {
        messages
            .into_iter()
            .map(|m| {
                let v: Value = serde_json::from_str(m.to_text().unwrap()).unwrap();
                match v.get("SubscribeSingle") {
                    Some(s) => format!("+{}", s["query"].as_str().unwrap()),
                    None => format!("-{}", v["Unsubscribe"]["query_id"]["id"]),
                }
            })
            .collect()
    }

    #[test]
    fn lookups_follow_the_current_target_only() {
        let mut feed = Feed::new("7".into());
        // Gathering a Young Beech Tree (resource 12).
        feed.store.apply(&[update("resource_state", &[], &["[100, 12, 0]"])]);
        assert_eq!(
            sent(feed.sync_lookups()),
            ["+SELECT * FROM extraction_recipe_desc WHERE resource_id = 12", "+SELECT * FROM resource_desc WHERE id = 12"]
        );
        assert_eq!(feed.pending.len(), 2);
        // Another tree of the same type: nothing to send.
        feed.store.apply(&[update("resource_state", &["[100, 12, 0]"], &["[101, 12, 0]"])]);
        assert!(feed.sync_lookups().is_empty());
        // A different type: the old lookups go, the new ones come.
        feed.store.apply(&[update("resource_state", &["[101, 12, 0]"], &["[102, 19, 0]"])]);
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
            let mut ids: Vec<String> = feed.tracked_crafts().map(|r| key(&r[0])).collect();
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
        let drops = feed.drops();
        assert_eq!(drops.len(), 2);
        assert_eq!(drops.iter().find(|d| d.id == "800").map(|d| (d.kind, d.ends_at)), Some((DropKind::GemGeode, Some(1795970773.0))));
        assert_eq!(drops.iter().find(|d| d.id == "801").map(|d| (d.kind, d.ends_at)), Some((DropKind::AnimalLure, None)));
        // Not plants.
        assert_eq!(feed.plants(true).iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Growing Basic Embergrain"]);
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
        assert_eq!(feed.plants(true).iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Growing Basic Embergrain"]);
        // Reward unknown until the interaction (fixed set) and its items
        // (lookup) are in.
        assert!(feed.stable_queries().iter().any(|q| q.starts_with("SELECT placeable_interaction_desc.*")));
        assert_eq!(feed.escaped_fish()[0].reward, None);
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
            feed.escaped_fish(),
            vec![EscapedFish {
                id: "900".into(),
                name: "Azure Fleeing Fish".into(),
                reward: Some(Rarity::Uncommon),
                ends_at: Some(1795970773.781186),
            }]
        );
    }

    #[test]
    fn prospect_from_the_ping_position() {
        let mut feed = Feed::new("7".into());
        // Live shapes (region 18): standing still since before the ping.
        feed.store.apply(&[
            update("mobile_entity_state", &[], &[
                r#"{"entity_id": 7, "chunk_index": 1, "timestamp": 1796151599742, "location_x": 17907510, "location_z": 24598066, "destination_x": 17907510, "destination_z": 24598066, "dimension": 1, "is_walking": false}"#,
            ]),
            update("prospecting_state", &[], &[
                r#"{"entity_id": 7, "prospecting_id": 126942728, "crumb_trail_entity_id": 9, "completed_steps": 0, "ongoing_step": 0, "total_steps": 11, "next_crumb_angle": [-2.7807488, -2.5668578], "last_prospection_timestamp": {"__timestamp_micros_since_unix_epoch__": 1796151618414053}, "contribution": 0, "to_next_node": 61.543}"#,
            ]),
            update("prospecting_desc", &[], &[r#"{"id": 126942728, "name": "Argent Ore Prospecting"}"#]),
        ]);
        let p = feed.prospect().unwrap();
        assert_eq!((p.short_name().as_str(), p.completed, p.total, p.trail.as_str()), ("Argent Ore", 0, 11, "9"));
        assert!(p.found.is_empty());
        assert_eq!(p.target_string().as_deref(), Some("N 8190 E 5951"));
        // Walked off, then pinged again (step found): the estimate starts
        // where the player stood at that ping, not where they are now.
        feed.store.apply(&[update(
            "mobile_entity_state",
            &["[7, 1, 1796151599742, 17907510, 24598066, 17907510, 24598066, 1, false]"],
            &["[7, 1, 1796151640000, 17853000, 24570000, 17853000, 24570000, 1, false]"],
        )]);
        feed.prospect();
        feed.store.apply(&[update(
            "mobile_entity_state",
            &["[7, 1, 1796151640000, 17853000, 24570000, 17853000, 24570000, 1, false]"],
            &["[7, 1, 1796151660000, 17800000, 24500000, 17800000, 24500000, 1, true]"],
        )]);
        feed.store.apply(&[update(
            "prospecting_state",
            &[],
            &["[7, 126942728, 9, 1, 1, 11, [0.0], [1796151650000000], 3, 30.0]"],
        )]);
        feed.store.apply(&[update(
            "crumb_trail_exposed_state",
            &[],
            &[r#"{"crumb_trail_entity_id": 9, "exposed_locations": [[17853, 24570, 1]], "exposed_herd_entity_id": 0}"#],
        )]);
        let p = feed.prospect().unwrap();
        assert_eq!(p.completed, 1);
        assert_eq!(p.found, vec![(17853.0, 24570.0)]);
        assert_eq!(p.origin, Some((17853.0, 24570.0)));
        let (x, z) = p.target.unwrap();
        assert!((x - 17883.0).abs() < 0.01 && (z - 24570.0).abs() < 0.01, "{x}, {z}");
        // Pinged before the first known position: unknown.
        let mut fresh = Feed::new("7".into());
        fresh.store.apply(&[
            update("mobile_entity_state", &[], &["[7, 1, 1796151660000, 17800000, 24500000, 17800000, 24500000, 1, false]"]),
            update("prospecting_state", &[], &["[7, 126942728, 9, 1, 1, 11, [0.0], [1796151650000000], 3, 30.0]"]),
        ]);
        assert_eq!(fresh.prospect().unwrap().target, None);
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
        assert!(feed.plants(true).is_empty());
        let mut list = feed.placeables(true);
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
        assert_eq!(list[4].category, Category::Animals);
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
        let oak = feed.placeables(false).into_iter().find(|p| p.id == "903").unwrap();
        assert_eq!((oak.kind.as_str(), &oak.stage), ("Oak", &Stage::Ready("Chop".into())));
        assert!(oak.started_at.is_some());
    }

    #[test]
    fn trade_offers_with_initiator_name() {
        let mut feed = Feed::new("7".into());
        feed.store.apply(&[
            update("trade_session_state", &[], &[
                // Offered by 9 (status 0) and an already accepted one (1).
                "[500, [0, {}], 9, 7, [], [], [1700000000000000], \"\"]",
                "[501, [1, {}], 8, 7, [], [], [1700000000000000], \"\"]",
            ]),
            update("player_username_state", &[], &["[9, \"Trader\"]", "[7, \"Me\"]"]),
        ]);
        assert_eq!(feed.trade_offers(), vec![TradeOffer { id: "500".into(), from: Some("Trader".into()) }]);
        // The character's own name isn't confused with the partner's.
        assert_eq!(feed.username().as_deref(), Some("Me"));
        // Both partners' names are looked up.
        let wanted = feed.wanted_lookups();
        assert!(wanted.contains("SELECT * FROM player_username_state WHERE entity_id = 9"));
        assert!(wanted.contains("SELECT * FROM player_username_state WHERE entity_id = 8"));
    }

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
    fn boss_weakness_from_cast_and_buff() {
        let mut feed = Feed::new("7".into());
        // The player and the nest (enemy type 40) in boss room 437; row
        // shapes as seen live in region 17.
        feed.store.apply(&[
            update("mobile_entity_state", &[], &[
                "[7, 1, 0, 1, 1, 1, 1, 437, false, 0, 0, 0]",
                "[60, 1, 0, 12500, 13000, 12500, 13000, 437, false, 0, 0, 0]",
            ]),
            update("combat_dimension_state", &[], &["[437]"]),
            update("enemy_state", &[], &["[60, 59, 8, [0, []], [0], [40, []]]"]),
            update("active_buff_state", &[], &[
                "[7, [[1887542232, [5], 15, [-1.0]]]]",
                "[60, [[1887542232, [1796531819], 15, [-1.0]], [285775040, [1796531809], 5, [-0.5]]]]",
            ]),
        ]);
        let wanted = feed.wanted_lookups();
        assert!(wanted.contains("SELECT * FROM active_buff_state WHERE entity_id = 60"));
        assert!(wanted.contains("SELECT * FROM attack_timer WHERE attacker_entity_id = 60"));
        assert_eq!(
            feed.boss_weakness(),
            Some(BossWeakness { casting_at: None, active: Some((1796531819.0, 1796531834.0)), ready_at: None })
        );
        assert!(wanted.contains("SELECT * FROM ability_state WHERE owner_entity_id = 60"));
        // Its cooldown, as seen live (object in subscribe replies, array
        // in updates); other abilities don't count.
        feed.store.apply(&[update("ability_state", &[], &[
            r#"{"entity_id":3,"owner_entity_id":60,"ability":[2,1996470085],"cooldown":{"timestamp":1796531819456,"cooldown":29.0}}"#,
            "[4, 60, [2, 341023858], [1796589119009, 7.65]]",
        ])]);
        let ready = feed.boss_weakness().and_then(|w| w.ready_at).unwrap();
        assert!((ready - 1796531848.456).abs() < 1e-3);
        feed.store.apply(&[update("ability_state", &[r#"{"entity_id":3,"owner_entity_id":60,"ability":[2,1996470085],"cooldown":{"timestamp":1796531819456,"cooldown":29.0}}"#], &[
            "[3, 60, [2, 1996470085], [1796531900000, 29.0]]",
        ])]);
        assert_eq!(feed.boss_weakness().and_then(|w| w.ready_at), Some(1796531929.0));
        // The player's own buffs aren't mixed up with the nest's.
        assert_eq!(feed.buffs().len(), 1);
        // Casting: the timer lands 1s later; other attacks don't count.
        feed.store.apply(&[update("attack_timer", &[], &[
            "[1, [1, [1796531900000000]], 60, 60, 1996470085, [2, []], [2, []]]",
            "[2, [1, [1796531901000000]], 60, 7, 341023858, [2, []], [1, []]]",
        ])]);
        assert_eq!(feed.boss_weakness().and_then(|w| w.casting_at), Some(1796531900.0));
    }

    #[test]
    fn exit_portal_to_the_final_room() {
        let mut feed = Feed::new("7".into());
        // Seen live (region 17): the door in room 436 leads to the boss
        // room 437, which has one back; its location isn't a trigger.
        feed.store.apply(&[
            update("portal_state", &[], &["[501, 0, 12, 25, 437, true, false]", "[547, 0, 37, 1, 436, true, false]"]),
            update("location_state", &[], &["[501, 1, 37, 1, 436]", "[547, 1, 12, 25, 437]", "[50, 1, 41, 31, 437]"]),
        ]);
        assert_eq!(feed.final_room(&[436, 437]), Some(437));
        assert_eq!(feed.exit_portal(437), Some((436, 37.0, 1.0)));
    }

    #[test]
    fn final_room_presence() {
        let mut feed = Feed::new("7".into());
        // In room 382 of a 3-room dungeon (network 900); seen live: the
        // collapse triggers are all in the boss room (385).
        feed.store.apply(&[
            update("mobile_entity_state", &[], &[
                "[7, 1, 0, 1, 1, 1, 1, 382, false, 0, 0, 0]",
                "[8, 1, 0, 1, 1, 1, 1, 385, false, 0, 0, 0]",
                "[9, 1, 0, 1, 1, 1, 1, 385, false, 0, 0, 0]",
                "[10, 1, 0, 1, 1, 1, 1, 379, false, 0, 0, 0]",
            ]),
            update("combat_dimension_state", &[], &["[382]", "[385]"]),
            update("dimension_description_state", &[], &[
                "[1, 900, 0, 69, 0, 0, 0, 0, 379, [4, {}]]",
                "[2, 900, 0, 72, 0, 0, 0, 0, 382, [4, {}]]",
                "[3, 900, 0, 68, 0, 0, 0, 0, 385, [4, {}]]",
            ]),
            update("location_state", &[], &["[50, 1, 41, 31, 385]", "[51, 1, 40, 30, 385]", "[60, 1, 5, 5, 1]"]),
        ]);
        let wanted = feed.wanted_lookups();
        for q in [
            "SELECT * FROM dimension_description_state WHERE dimension_id = 382",
            "SELECT * FROM dimension_description_state WHERE dimension_network_entity_id = 900",
            "SELECT location_state.* FROM location_state JOIN interior_collapse_trigger_state ON location_state.entity_id = interior_collapse_trigger_state.entity_id WHERE interior_collapse_trigger_state.dimension_network_entity_id = 900",
            "SELECT mobile_entity_state.* FROM mobile_entity_state JOIN player_state ON mobile_entity_state.entity_id = player_state.entity_id WHERE mobile_entity_state.dimension = 385 AND player_state.signed_in = true",
        ] {
            assert!(wanted.contains(q), "{q}");
        }
        assert_eq!(feed.presence(), Some(DungeonPresence { final_room: 385, in_final: 2, total: 4, here: false, tier: None, exit: None }));
        // Mobs in room 382: two herds in the catalog (5 + 3), 6 alive; their
        // positions don't count as players.
        let mut moves = Vec::new();
        let mut states = Vec::new();
        for id in 100..106 {
            moves.push(format!("[{id}, 1, 0, 1, 1, 1, 1, 382, false, 0, 0, 0]"));
            states.push(format!("[{id}, 99, 0, [0, {{}}], [0], [34, {{}}]]"));
        }
        let moves: Vec<&str> = moves.iter().map(String::as_str).collect();
        let states: Vec<&str> = states.iter().map(String::as_str).collect();
        feed.store.apply(&[
            update("mobile_entity_state", &[], &moves),
            update("enemy_state", &[], &states),
            update("interior_spawn_desc", &[], &[
                "[1, \"5Skitch\", 72, 0, 0, 0, [5, {}], 0, 0, [], 0, [0, {}], [0, {}], 823717894, true, false, 0]",
                "[2, \"3Jakyl\", 72, 0, 0, 0, [5, {}], 0, 0, [], 0, [0, {}], [0, {}], 417676810, true, false, 0]",
                "[3, \"Dungeon Brazier\", 72, 0, 0, 0, [3, {}], 0, 0, [], 0, [0, {}], [0, {}], 0, true, false, 0]",
            ]),
        ]);
        let wanted = feed.wanted_lookups();
        assert!(wanted.contains("SELECT * FROM interior_spawn_desc WHERE interior_instance_id = 72"));
        assert!(wanted.contains("SELECT * FROM enemy_ai_params_desc WHERE id = 823717894"));
        assert!(!wanted.contains("SELECT * FROM enemy_ai_params_desc WHERE id = 0"));
        assert_eq!(feed.room_mobs(), Some(RoomMobs { alive: 6, total: None }));
        feed.store.apply(&[update("enemy_ai_params_desc", &[], &[
            "[823717894, [34, {}], [0, {}], 5, 0.0, 0.0, 5, 0.5, 0.0, 0.0, 0.0]",
            "[417676810, [33, {}], [0, {}], 3, 0.0, 0.0, 5, 0.5, 0.0, 0.0, 0.0]",
        ])]);
        assert_eq!(feed.room_mobs(), Some(RoomMobs { alive: 6, total: Some(8) }));
        assert_eq!(feed.presence().map(|p| p.total), Some(4));
        // Claim mates: everyone in the character's claims.
        feed.store.apply(&[update("claim_member_state", &[], &[
            "[1, 500, 7, \"Me\", true, true, false, false]",
            "[2, 500, 9, \"Mate\", true, false, false, false]",
        ])]);
        let mut mates = feed.claim_mates();
        mates.sort();
        assert_eq!(mates, ["7", "9"]);
        // Other players' rows don't move the player.
        assert_eq!(feed.position().map(|p| p.dimension), Some(382));
    }

    #[test]
    fn dungeons_with_name_and_respawn() {
        let mut feed = Feed::new("7".into());
        // Rows seen live (region 14): one open, one collapsed.
        feed.store.apply(&[
            update("dungeon_state", &[], &[
                r#"{"entity_id": 1, "location": {"x": 28080, "z": 19031, "dimension": 1}}"#,
                "[2, [25685, 19631, 1]]",
            ]),
            update("dimension_network_state", &[], &[
                "[1, 1, 0, 0, 11, 399, false]",
                "[2, 2, 1796045791814, 0, 12, 407, true]",
            ]),
            update("building_state", &[], &["[1, 11, 8, 1785852446, 5]", "[2, 12, 10, 853770752, 5]"]),
            update("interior_player_count_state", &[], &["[1, 1, 2]"]),
        ]);
        // Names are a lookup; nothing until they're in.
        let wanted = feed.wanted_lookups();
        assert!(wanted.contains("SELECT * FROM building_desc WHERE id = 853770752"));
        assert!(wanted.contains("SELECT * FROM interior_network_desc WHERE building_id = 853770752"));
        assert!(feed.dungeons().is_empty());
        feed.store.apply(&[update("building_desc", &[], &[
            "[1785852446, [[999, 1, 0, 0, 0, 0, 0, 6000, 6000, 0, [], 0, false, 0, 0]], \"Giant Skitch Dungeon\"]",
            "[853770752, [[999, 2, 0, 0, 0, 0, 0, 6000, 6000, 0, [], 0, false, 0, 0]], \"Abandoned Immortal Outpost\"]",
        ])]);
        feed.store.apply(&[update("interior_network_desc", &[], &["[853770752, [4, {}], 120, 300, [81], false, false]"])]);
        let mut list = feed.dungeons();
        list.sort_by(|a, b| a.id.cmp(&b.id));
        assert_eq!(list, vec![
            Dungeon {
                id: "1".into(),
                name: "Giant Skitch Dungeon".into(),
                x: 28080.0,
                z: 19031.0,
                collapsed: false,
                collapses_at: None,
                respawn_at: None,
                respawn_time: None,
                players: Some(2),
                tier: Some(1),
            },
            Dungeon {
                id: "2".into(),
                name: "Abandoned Immortal Outpost".into(),
                x: 25685.0,
                z: 19631.0,
                collapsed: true,
                collapses_at: None,
                respawn_at: Some(1796045791.814),
                respawn_time: Some(300.0),
                players: None,
                tier: Some(2),
            },
        ]);
        // Cleared (boss beaten): the timestamp is the collapse time first.
        feed.store.apply(&[update("dimension_network_state", &["[1, 1, 0, 0, 11, 399, false]"], &["[1, 1, 1796045748047, 0, 11, 399, false]"])]);
        let cleared = feed.dungeons().into_iter().find(|d| d.id == "1").unwrap();
        assert_eq!((cleared.collapses_at, cleared.respawn_at, cleared.is_open()), (Some(1796045748.047), None, false));
    }

    #[test]
    fn market_collect_sums_coins_and_items() {
        let mut feed = Feed::new("7".into());
        assert_eq!(feed.market(14), None);
        feed.store.apply(&[update("closed_listing_state", &[], &[
            // Subscribe reply (object stack) and update (array stack).
            "{\"entity_id\":1,\"owner_entity_id\":7,\"claim_entity_id\":3,\"item_stack\":{\"item_id\":1,\"quantity\":942,\"item_type\":[0,{}],\"durability\":[1,{}]},\"timestamp\":{\"__timestamp_micros_since_unix_epoch__\":1}}",
            "[2, 7, 3, [686903785, 2, [0, {}], [1, {}]], [1]]",
            // Cargo with id 1 isn't coins.
            "[3, 7, 3, [1, 5, [1, {}], [1, {}]], [1]]",
        ])]);
        assert_eq!(feed.market(14), Some(MarketCollect { region: 14, coins: 942, items: 7 }));
    }

    #[test]
    fn subscribe_replies_carry_table_updates() {
        let single = json!({"rows": {"table_id": 1, "table_name": "resource_desc", "table_rows": update("resource_desc", &[], &["[12, \"Young Beech Tree\"]"])}});
        let mut store = Store::default();
        store.apply(&changes("SubscribeApplied", &single));
        assert!(store.get("resource_desc", "12").is_some());
        let gone = json!({"rows": {"table_id": 1, "table_name": "resource_desc", "table_rows": update("resource_desc", &["[12, \"Young Beech Tree\"]"], &[])}});
        store.apply(&changes("UnsubscribeApplied", &gone));
        assert!(store.get("resource_desc", "12").is_none());
        let multi = json!({"update": {"tables": [update("player_state", &[], &["[0, 7, 0, 0, 0, 0, true]"])]}});
        store.apply(&changes("SubscribeMultiApplied", &multi));
        assert!(store.get("player_state", "7").is_some());
    }

    #[test]
    fn rows_from_arrays_and_objects() {
        // Updates: arrays; initial rows: objects in column order.
        let update = json!([
            "[1, 7, [1700000000000000]]",
            "{\"entity_id\":2,\"owner_entity_id\":7,\"timestamp\":{\"__timestamp_micros_since_unix_epoch__\":1700000000000000}}"
        ]);
        let rows = rows(&update);
        assert_eq!(rows[0][0], json!(1));
        assert_eq!(rows[1][0], json!(2));
        assert_eq!(rows[1][1], json!(7));
        assert_eq!(date(&rows[0][2]), Some(1_700_000_000.0));
        assert_eq!(date(&rows[1][2]), Some(1_700_000_000.0));
    }
}
