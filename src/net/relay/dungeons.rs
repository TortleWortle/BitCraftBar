//! Dungeons: the entrances in the region (respawns, nearby list) and,
//! inside one, the room the player is in: who's in the final room, mobs
//! left, the boss door, a boss mechanic's state ([`DungeonRoom`]).

use std::collections::{BTreeSet, HashMap, HashSet};

use super::{Feed, Regions};
use crate::net::NetEvent;
use super::tables::{
    AbilityState, ActiveBuffState, AttackTimer, BuildingState, CombatDimensionState, DimensionDescriptionState,
    DimensionNetworkState, DungeonState, EnemyAiParamsDesc, EnemyState, InteriorNetworkDesc, InteriorPlayerCountState,
    InteriorSpawnDesc, LocationState, MobileEntityState, PortalState,
};
use crate::core::dungeon_run::{
    self, BossMechanic, BossWeakness, DungeonPresence, DungeonProfile, DungeonRoom, EXIT_RADIUS, ExitGathering, RoomMobs,
};
use crate::core::dungeons::Dungeon;
use crate::core::types::OVERWORLD;

/// `interior_spawn_desc.spawn_type` of enemy herds.
const ENEMY_SPAWN: i64 = 5;

pub(super) fn queries(_u: &str) -> Vec<String> {
    let mut q = vec!["SELECT * FROM dungeon_state".to_string()];
    // Every entrance in the region (~6 per region): location, collapsed /
    // respawn time, building (→ name, tier), players inside.
    for table in ["dimension_network_state", "building_state"] {
        q.push(format!("SELECT {table}.* FROM {table} JOIN dungeon_state ON {table}.entity_id = dungeon_state.entity_id"));
    }
    q.push("SELECT interior_player_count_state.* FROM interior_player_count_state JOIN dungeon_state ON interior_player_count_state.dimension_network_entity_id = dungeon_state.entity_id".to_string());
    // Dungeon rooms (~12 per region): the player is in a dungeon while
    // in one of these.
    q.push("SELECT * FROM combat_dimension_state".to_string());
    q
}

/// Merge rule: dungeons stay in their region; a player near a region's
/// edge can be close to the next region's.
pub(in crate::net) fn merge_dungeons(regions: &Regions) -> Option<NetEvent> {
    Some(NetEvent::Dungeons(regions.merge_by(|d| &d.dungeons, |d| d.id.as_str())))
}

impl Feed {
    pub(super) fn dungeons_lookups(&self, q: &mut BTreeSet<String>) {
        // Respawn times, per dungeon type.
        for dungeon in self.store.all::<DungeonState>() {
            if let Some(id) = self.store.by_id::<BuildingState>(&dungeon.id).and_then(|b| b.desc) {
                q.insert(format!("SELECT * FROM interior_network_desc WHERE building_id = {id}"));
            }
        }
        let Some(d) = self.dungeon_room_id() else { return };
        // The room's dungeon (network) and type.
        q.insert(format!("SELECT * FROM dimension_description_state WHERE dimension_id = {d}"));
        // Mobs in the room: the enemies there now (their state, to tell
        // them from players, and position) and the room's spawn catalog
        // (herds) → each herd's size.
        q.insert(format!("SELECT enemy_state.* FROM enemy_state JOIN mobile_entity_state ON enemy_state.entity_id = mobile_entity_state.entity_id WHERE mobile_entity_state.dimension = {d}"));
        q.insert(format!("SELECT mobile_entity_state.* FROM mobile_entity_state JOIN enemy_state ON mobile_entity_state.entity_id = enemy_state.entity_id WHERE mobile_entity_state.dimension = {d}"));
        if let Some(instance) = self.instance_of(d) {
            q.insert(format!("SELECT * FROM interior_spawn_desc WHERE interior_instance_id = {instance}"));
            for herd in self.enemy_spawns(instance) {
                q.insert(format!("SELECT * FROM enemy_ai_params_desc WHERE id = {herd}"));
            }
        }
        // Final room presence: the dungeon's rooms, where its collapse
        // triggers are (the final room), and the online players in each
        // room.
        if let Some(network) = self.network_of(d) {
            q.insert(format!("SELECT * FROM dimension_description_state WHERE dimension_network_entity_id = {network}"));
            let rooms = self.rooms_of(&network);
            if rooms.len() > 1 {
                q.insert(format!("SELECT location_state.* FROM location_state JOIN interior_collapse_trigger_state ON location_state.entity_id = interior_collapse_trigger_state.entity_id WHERE interior_collapse_trigger_state.dimension_network_entity_id = {network}"));
                for room in &rooms {
                    q.insert(format!("SELECT mobile_entity_state.* FROM mobile_entity_state JOIN player_state ON mobile_entity_state.entity_id = player_state.entity_id WHERE mobile_entity_state.dimension = {room} AND player_state.signed_in = true"));
                }
                // The door to the boss room: the portal leading there and
                // where it stands (boss door line).
                if let Some(last) = self.final_room(&rooms) {
                    q.insert(format!("SELECT * FROM portal_state WHERE destination_dimension = {last}"));
                    q.insert(format!("SELECT location_state.* FROM location_state JOIN portal_state ON location_state.entity_id = portal_state.entity_id WHERE portal_state.destination_dimension = {last}"));
                }
            }
        }
        // Boss mechanics (the T7 boss's weakness window): the bosses'
        // buffs, queued casts and cooldowns.
        for boss in dungeon_run::mechanics().flat_map(|m| self.bosses_here(d, m)) {
            q.insert(format!("SELECT * FROM active_buff_state WHERE entity_id = {boss}"));
            q.insert(format!("SELECT * FROM attack_timer WHERE attacker_entity_id = {boss}"));
            q.insert(format!("SELECT * FROM ability_state WHERE owner_entity_id = {boss}"));
        }
    }

    /// A dungeon's tier: its building type's function level (1 Giant
    /// Skitch Dungeon … 7 Araknir Den; `interior_instance_desc.tier` is 1
    /// for all).
    fn dungeon_tier(&self, id: &str) -> Option<i64> {
        let desc = self.store.by_id::<BuildingState>(id)?.desc?;
        self.store.by_num::<super::tables::BuildingDesc>(desc)?.level
    }

    /// Dungeon entrances in this feed's `region`. Skipped until its name
    /// and state are in.
    pub(super) fn dungeons(&self, region: i64) -> Vec<Dungeon> {
        self.store
            .all::<DungeonState>()
            .filter_map(|dungeon| {
                let id = dungeon.id;
                let network = self.store.by_id::<DimensionNetworkState>(&id)?;
                let collapsed = network.collapsed?;
                let respawn_time = self
                    .store
                    .by_id::<BuildingState>(&id)
                    .and_then(|b| b.desc)
                    .and_then(|d| self.store.by_num::<InteriorNetworkDesc>(d))
                    .and_then(|n| n.respawn_time);
                let players = self
                    .store
                    .all::<InteriorPlayerCountState>()
                    .find(|p| p.network.as_ref() == Some(&id))
                    .and_then(|p| p.players);
                Some(Dungeon {
                    name: self.building_name(&id)?,
                    tier: self.dungeon_tier(&id),
                    x: dungeon.x?,
                    z: dungeon.z?,
                    collapsed,
                    collapses_at: network.timestamp.filter(|_| !collapsed),
                    respawn_at: network.timestamp.filter(|_| collapsed),
                    respawn_time,
                    players,
                    region: Some(region),
                    id,
                })
            })
            .collect()
    }

    /// The player is in a combat dimension (dungeon rooms). None without a
    /// position.
    pub(super) fn in_dungeon(&self) -> Option<bool> {
        let d = self.position()?.dimension;
        Some(d != OVERWORLD && self.store.by_num::<CombatDimensionState>(d).is_some())
    }

    /// The dungeon room (dimension) the player is in.
    fn dungeon_room_id(&self) -> Option<i64> {
        self.position().map(|p| p.dimension).filter(|_| self.in_dungeon() == Some(true))
    }

    /// Everything about the dungeon room the player is in; None outside.
    pub(super) fn dungeon_room(&self) -> Option<DungeonRoom> {
        let room = self.dungeon_room_id()?;
        let mobs = self.room_mobs(room);
        Some(DungeonRoom { presence: self.presence(room, mobs), mobs, weakness: self.boss_weakness(room) })
    }

    fn room(&self, dimension: i64) -> Option<DimensionDescriptionState> {
        self.store.all::<DimensionDescriptionState>().find(|r| r.dimension == Some(dimension))
    }

    /// A room's dungeon (network = `dungeon_state.entity_id`).
    fn network_of(&self, dimension: i64) -> Option<String> {
        self.room(dimension)?.network
    }

    /// A room's interior type (`interior_instance_desc` id).
    fn instance_of(&self, dimension: i64) -> Option<i64> {
        self.room(dimension)?.instance
    }

    /// The room type's enemy herds (`enemy_ai_params_desc` ids).
    fn enemy_spawns(&self, instance: i64) -> Vec<i64> {
        self.store
            .all::<InteriorSpawnDesc>()
            .filter(|s| s.instance == Some(instance) && s.spawn_type == Some(ENEMY_SPAWN))
            .filter_map(|s| s.herd)
            .collect()
    }

    /// The dungeon's rooms (dimension ids), ascending.
    fn rooms_of(&self, network: &str) -> Vec<i64> {
        let mut rooms: Vec<i64> = self
            .store
            .all::<DimensionDescriptionState>()
            .filter(|r| r.network.as_deref() == Some(network))
            .filter_map(|r| r.dimension)
            .collect();
        rooms.sort_unstable();
        rooms.dedup();
        rooms
    }

    /// Entities with an `enemy_state` row (to tell mobs' positions from
    /// players').
    fn enemy_ids(&self) -> HashSet<String> {
        self.store.all::<EnemyState>().map(|e| e.id).collect()
    }

    /// Enemies alive in the player's dungeon room, of how many it spawns
    /// (user request: percent of mobs still alive). Alive = enemies there
    /// now (dead ones' rows are deleted); total = the room's herds' average
    /// sizes summed (checked live: room 382 of the Armory, 2 × 5 Skitch +
    /// 3 × 3 Jakyl = 19 = the live count; the boss room 1). Total None
    /// while the catalog isn't in.
    fn room_mobs(&self, d: i64) -> Option<RoomMobs> {
        let enemies = self.enemy_ids();
        let alive = self.store.all::<MobileEntityState>().filter(|m| m.dimension == Some(d) && enemies.contains(&m.id)).count();
        let total = self.instance_of(d).and_then(|instance| {
            let sizes: Option<Vec<i64>> = self
                .enemy_spawns(instance)
                .into_iter()
                .map(|h| self.store.by_num::<EnemyAiParamsDesc>(h).and_then(|p| p.avg_herd_size))
                .collect();
            sizes.filter(|s| !s.is_empty()).map(|s| s.iter().sum::<i64>().max(0) as usize)
        });
        Some(RoomMobs { alive, total: total.map(|t| t.max(alive)) })
    }

    /// Enemies in `room` that cast `mechanic` (the Araknir Nest, the T7
    /// dungeon's boss).
    fn bosses_here(&self, room: i64, mechanic: &BossMechanic) -> Vec<String> {
        self.store
            .all::<EnemyState>()
            .filter(|e| e.enemy_type == Some(mechanic.enemy_type))
            .map(|e| e.id)
            .filter(|id| self.store.by_id::<MobileEntityState>(id).and_then(|m| m.dimension) == Some(room))
            .collect()
    }

    /// The first boss mechanic whose boss is in `room` (user request: the
    /// T7 boss's weakness window).
    fn boss_weakness(&self, room: i64) -> Option<BossWeakness> {
        dungeon_run::mechanics().find_map(|m| self.mechanic_state(room, m))
    }

    /// A mechanic's cast (its `attack_timer` row, inserted at the cast;
    /// seen for other attacks: rows arrive the lead-in early), its buff on
    /// the boss (seen live: start + 15s) and its cooldown.
    fn mechanic_state(&self, room: i64, mechanic: &'static BossMechanic) -> Option<BossWeakness> {
        let bosses = self.bosses_here(room, mechanic);
        if bosses.is_empty() {
            return None;
        }
        let is_boss = |id: &Option<String>| id.as_ref().is_some_and(|id| bosses.contains(id));
        let casting_at = self
            .store
            .all::<AttackTimer>()
            .filter(|t| t.action == Some(mechanic.action) && is_boss(&t.attacker))
            .filter_map(|t| t.lands_at)
            .reduce(f64::max);
        let active = bosses
            .iter()
            .filter_map(|b| self.store.by_id::<ActiveBuffState>(b))
            .flat_map(|b| b.buffs)
            .filter(|b| b.id == mechanic.buff)
            .map(|b| (b.start, b.start + b.duration))
            .reduce(|a, b| if b.0 > a.0 { b } else { a });
        let ready_at = self
            .store
            .all::<AbilityState>()
            .filter(|a| is_boss(&a.owner) && a.action == Some(mechanic.action))
            .filter_map(|a| a.ready_at)
            .reduce(f64::max);
        Some(BossWeakness { mechanic, casting_at, active, ready_at })
    }

    /// Who's in the dungeon's final room (user request: is everyone at the
    /// boss). Players = online players' positions in each room.
    /// Multi-room dungeons only.
    fn presence(&self, here: i64, mobs: Option<RoomMobs>) -> Option<DungeonPresence> {
        let network = self.network_of(here)?;
        let rooms = self.rooms_of(&network);
        if rooms.len() < 2 {
            return None;
        }
        // The network is the dungeon's `dungeon_state` entity (checked
        // live: the T7 Araknir Den in region 17, rooms 436 / 437).
        let tier = self.dungeon_tier(&network);
        let final_room = self.final_room(&rooms)?;
        let enemies = self.enemy_ids();
        // (room, x, z) of every online player in the dungeon.
        let players: Vec<(i64, f64, f64)> = self
            .store
            .all::<MobileEntityState>()
            .filter(|m| !enemies.contains(&m.id))
            .filter_map(|m| Some((m.dimension?, m.x? as f64 / 1000.0, m.z? as f64 / 1000.0)))
            .filter(|(d, _, _)| rooms.contains(d))
            .collect();
        let in_final = players.iter().filter(|(d, _, _)| *d == final_room).count();
        // Dungeons with a boss door (T7), in the room with the door to the
        // boss room, all its mobs dead (user request): who's at the door.
        let exit = self
            .exit_portal(final_room)
            .filter(|(room, _, _)| *room == here && DungeonProfile::of_tier(tier).is_some_and(|p| p.boss_door))
            .filter(|_| mobs.is_some_and(|m| m.alive == 0 && m.total.is_some()))
            .map(|(room, x, z)| ExitGathering {
                near: players.iter().filter(|(d, px, pz)| *d == room && (px - x).hypot(pz - z) <= EXIT_RADIUS).count(),
                in_final,
                total: players.len(),
            });
        Some(DungeonPresence { final_room, in_final, total: players.len(), here: here == final_room, tier, exit })
    }

    /// The final room of these rooms: where the dungeon's collapse
    /// triggers stand (all in one room, checked live: the Starseeker
    /// Armory's 174 in its boss room). Portals' locations are in the same
    /// table and don't count.
    fn final_room(&self, rooms: &[i64]) -> Option<i64> {
        let portals: HashSet<String> = self.store.all::<PortalState>().map(|p| p.id).collect();
        let mut triggers: HashMap<i64, usize> = HashMap::new();
        for d in self
            .store
            .all::<LocationState>()
            .filter(|l| !portals.contains(&l.id))
            .filter_map(|l| l.dimension)
            .filter(|d| rooms.contains(d))
        {
            *triggers.entry(d).or_default() += 1;
        }
        triggers.into_iter().max_by_key(|(d, n)| (*n, *d)).map(|(d, _)| d)
    }

    /// The door into the final room: the portal leading there, at its
    /// location (room, x, z in small tiles). Checked live: the Araknir
    /// Den's (region 17) stands in room 436 at 37, 1 (the room's entrance
    /// at 46, 69) and leads to 437.
    fn exit_portal(&self, final_room: i64) -> Option<(i64, f64, f64)> {
        self.store
            .all::<PortalState>()
            .filter(|p| p.destination == Some(final_room))
            .filter_map(|p| self.store.by_id::<LocationState>(&p.id))
            .filter_map(|l| Some((l.dimension?, l.x?, l.z?)))
            .find(|(room, _, _)| *room != final_room)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::relay::testing::update;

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
            feed.dungeon_room().and_then(|r| r.weakness),
            Some(BossWeakness { mechanic: dungeon_run::ARAKNIR_DEN.mechanic.as_ref().unwrap(), casting_at: None, active: Some((1796531819.0, 1796531834.0)), ready_at: None })
        );
        assert!(wanted.contains("SELECT * FROM ability_state WHERE owner_entity_id = 60"));
        // Its cooldown, as seen live (object in subscribe replies, array
        // in updates); other abilities don't count.
        feed.store.apply(&[update("ability_state", &[], &[
            r#"{"entity_id":3,"owner_entity_id":60,"ability":[2,1996470085],"cooldown":{"timestamp":1796531819456,"cooldown":29.0}}"#,
            "[4, 60, [2, 341023858], [1796589119009, 7.65]]",
        ])]);
        let ready = feed.dungeon_room().and_then(|r| r.weakness).and_then(|w| w.ready_at).unwrap();
        assert!((ready - 1796531848.456).abs() < 1e-3);
        feed.store.apply(&[update("ability_state", &[r#"{"entity_id":3,"owner_entity_id":60,"ability":[2,1996470085],"cooldown":{"timestamp":1796531819456,"cooldown":29.0}}"#], &[
            "[3, 60, [2, 1996470085], [1796531900000, 29.0]]",
        ])]);
        assert_eq!(feed.dungeon_room().and_then(|r| r.weakness).and_then(|w| w.ready_at), Some(1796531929.0));
        // The player's own buffs aren't mixed up with the nest's.
        assert_eq!(feed.buffs().len(), 1);
        // Casting: the timer lands 1s later; other attacks don't count.
        feed.store.apply(&[update("attack_timer", &[], &[
            "[1, [1, [1796531900000000]], 60, 60, 1996470085, [2, []], [2, []]]",
            "[2, [1, [1796531901000000]], 60, 7, 341023858, [2, []], [1, []]]",
        ])]);
        assert_eq!(feed.dungeon_room().and_then(|r| r.weakness).and_then(|w| w.casting_at), Some(1796531900.0));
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
        assert_eq!(feed.dungeon_room().and_then(|r| r.presence), Some(DungeonPresence { final_room: 385, in_final: 2, total: 4, here: false, tier: None, exit: None }));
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
        assert_eq!(feed.dungeon_room().and_then(|r| r.mobs), Some(RoomMobs { alive: 6, total: None }));
        feed.store.apply(&[update("enemy_ai_params_desc", &[], &[
            "[823717894, [34, {}], [0, {}], 5, 0.0, 0.0, 5, 0.5, 0.0, 0.0, 0.0]",
            "[417676810, [33, {}], [0, {}], 3, 0.0, 0.0, 5, 0.5, 0.0, 0.0, 0.0]",
        ])]);
        assert_eq!(feed.dungeon_room().and_then(|r| r.mobs), Some(RoomMobs { alive: 6, total: Some(8) }));
        assert_eq!(feed.dungeon_room().and_then(|r| r.presence).map(|p| p.total), Some(4));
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
        assert!(feed.dungeons(9).is_empty());
        feed.store.apply(&[update("building_desc", &[], &[
            "[1785852446, [[999, 1, 0, 0, 0, 0, 0, 6000, 6000, 0, [], 0, false, 0, 0]], \"Giant Skitch Dungeon\"]",
            "[853770752, [[999, 2, 0, 0, 0, 0, 0, 6000, 6000, 0, [], 0, false, 0, 0]], \"Abandoned Immortal Outpost\"]",
        ])]);
        feed.store.apply(&[update("interior_network_desc", &[], &["[853770752, [4, {}], 120, 300, [81], false, false]"])]);
        let mut list = feed.dungeons(9);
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
                region: Some(9),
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
                region: Some(9),
            },
        ]);
        // Cleared (boss beaten): the timestamp is the collapse time first.
        feed.store.apply(&[update("dimension_network_state", &["[1, 1, 0, 0, 11, 399, false]"], &["[1, 1, 1796045748047, 0, 11, 399, false]"])]);
        let cleared = feed.dungeons(9).into_iter().find(|d| d.id == "1").unwrap();
        assert_eq!((cleared.collapses_at, cleared.respawn_at, cleared.is_open()), (Some(1796045748.047), None, false));
    }
}
