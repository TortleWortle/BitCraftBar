//! Data passed from the network layer to the trackers. Times are Unix
//! seconds (`f64`), see [`now`].

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

pub fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Where a craft's building stands (user request: name the claim on
/// hover when it matters, see `badges::Claims`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Site {
    /// Claim entity id and name (None: not in a claim, or not loaded).
    pub claim_id: Option<String>,
    pub claim: Option<String>,
    /// Overworld position in small tiles (None: unknown or an interior).
    pub location: Option<(f64, f64)>,
}

/// One active (non-passive) craft (relay `progressive_action_state`).
#[derive(Clone, Debug, PartialEq)]
pub struct CraftInfo {
    pub id: String,
    pub name: String,
    pub building: Option<String>,
    pub progress: i64,
    pub total: i64,
    pub completed: bool,
    /// Crafted item's tag ("Ingot", "Rope") and tier, for badges.
    pub kind: Option<String>,
    pub tier: Option<i64>,
    /// Skill the recipe trains (`Skill` id): progress only counts as the
    /// player's own when they gained XP in it (others can work on it too).
    pub skill: Option<i64>,
    pub site: Site,
}

/// One passive craft (relay `passive_craft_state`).
#[derive(Clone, Debug, PartialEq)]
pub struct PassiveCraft {
    pub id: String,
    pub name: String,
    pub building: String,
    /// None while queued (not started) or unknown.
    pub started_at: Option<f64>,
    pub reported_complete: bool,
    /// Recipe duration in seconds, if known.
    pub duration: Option<f64>,
    /// Crafted item's tag and tier, for badges.
    pub kind: Option<String>,
    pub tier: Option<i64>,
    pub site: Site,
}

impl PassiveCraft {
    pub fn ends_at(&self) -> Option<f64> {
        Some(self.started_at? + self.duration?)
    }

    pub fn is_finished(&self, now: f64) -> bool {
        self.reported_complete || self.ends_at().is_some_and(|end| end <= now)
    }
}

/// One placeable (relay `placeable_state`); only crops matter.
#[derive(Clone, Debug, PartialEq)]
pub struct Plant {
    pub name: String,
    pub tier: i64,
    /// Growth end (relay `placeable_growth_timer`).
    pub reported_end: Option<f64>,
    /// When it started growing, if known (for the estimate).
    pub started_growing_at: Option<f64>,
    /// Catalog growth duration (max), if looked up.
    pub growth_duration: Option<f64>,
}

/// Character location (relay `mobile_entity_state`): thousandths of a
/// small hex tile, and the dimension ([`OVERWORLD`], else an interior such
/// as a dungeon or a building).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Position {
    pub x: i64,
    pub z: i64,
    pub dimension: i64,
}

/// The T7 dungeon boss (Araknir Nest) lowering its defenses: its
/// "Defenseless" cast (1s lead-in) and buff (15s, armor -100%).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BossWeakness {
    /// When the cast lands (`attack_timer.scheduled_at`), while it's
    /// being cast.
    pub casting_at: Option<f64>,
    /// The buff's (start, end), the latest one.
    pub active: Option<(f64, f64)>,
    /// When the boss can start casting it again (its `ability_state`
    /// cooldown: last landing + 29s, so the buff comes ≥ 1s later). Past =
    /// ready; when it actually casts is up to the game's enemy AI.
    pub ready_at: Option<f64>,
}

/// Defenseless's cooldown counted from the cast's landing (30s − 1s
/// lead-in, as the server stores it), for the countdown bar.
pub const DEFENSELESS_COOLDOWN: f64 = 29.0;

/// What the weakness countdown shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WeaknessPhase {
    /// Being cast: lands at this time.
    Casting(f64),
    /// The buff is on until this time.
    Active(f64),
    /// On cooldown until this time.
    Cooldown(f64),
    /// Off cooldown: can come any moment.
    Ready,
}

impl BossWeakness {
    pub fn phase(&self, now: f64) -> Option<WeaknessPhase> {
        if let Some(at) = self.casting_at.filter(|at| *at > now - 0.5) {
            return Some(WeaknessPhase::Casting(at));
        }
        if let Some((_, end)) = self.active.filter(|(start, end)| *start <= now + 1.0 && *end > now) {
            return Some(WeaknessPhase::Active(end));
        }
        match self.ready_at {
            Some(at) if at > now => Some(WeaknessPhase::Cooldown(at)),
            Some(_) => Some(WeaknessPhase::Ready),
            None => None,
        }
    }
}

/// Online players in the dungeon the player is in, and in its final
/// (boss) room (user request: is everyone at the boss?).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DungeonPresence {
    pub final_room: i64,
    pub in_final: usize,
    pub total: usize,
    /// The player is in the final room.
    pub here: bool,
    /// The dungeon's tier (`Dungeon::tier`; 7 = Araknir Den).
    pub tier: Option<i64>,
    /// T7, once the room before the boss room is cleared: who's gathered
    /// at its exit (user request).
    pub exit: Option<ExitGathering>,
}

/// Players gathered at the door to the boss room (user request, T7: once
/// the first room is cleared, are all players near its exit? "allow 5
/// players to be missing when in a group > 80"). Players already in the
/// boss room count as there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExitGathering {
    /// Online players within `EXIT_RADIUS` of the exit portal.
    pub near: usize,
    /// Online players already in the boss room.
    pub in_final: usize,
    /// Online players in the dungeon.
    pub total: usize,
}

/// Small tiles from the exit portal that count as "at the door".
pub const EXIT_RADIUS: f64 = 12.0;

impl ExitGathering {
    pub fn gathered(&self) -> usize {
        (self.near + self.in_final).min(self.total)
    }

    pub fn missing(&self) -> usize {
        self.total - self.gathered()
    }

    /// Players allowed to be missing: 5 in a group of more than 80, else
    /// none (the user's rule).
    pub fn allowed_missing(&self) -> usize {
        if self.total > 80 { 5 } else { 0 }
    }

    pub fn ready(&self) -> bool {
        self.total > 0 && self.missing() <= self.allowed_missing()
    }
}

impl DungeonPresence {
    pub fn everyone(&self) -> bool {
        self.total > 0 && self.in_final >= self.total
    }

    pub fn percent(&self) -> f64 {
        if self.total == 0 { 0.0 } else { self.in_final as f64 / self.total as f64 * 100.0 }
    }
}

/// Mobs alive in the player's dungeon room, of how many it spawns (user
/// request).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoomMobs {
    pub alive: usize,
    /// Sum of the room's herds (None while the catalog isn't in).
    pub total: Option<usize>,
}

impl RoomMobs {
    /// How much of the room is cleared, 0–100 (user request: count up to
    /// 100% cleared rather than down from 100% alive).
    pub fn percent_cleared(&self) -> Option<f64> {
        let total = self.total.filter(|t| *t > 0)?;
        Some(total.saturating_sub(self.alive) as f64 / total as f64 * 100.0)
    }
}

#[cfg(test)]
mod presence_tests {
    use super::DungeonPresence;

    #[test]
    fn everyone_and_percent() {
        let p = DungeonPresence { final_room: 385, in_final: 12, total: 15, here: true, tier: Some(3), exit: None };
        assert!(!p.everyone());
        assert_eq!(p.percent(), 80.0);
        assert!(DungeonPresence { in_final: 15, ..p }.everyone());
        assert!(!DungeonPresence { in_final: 0, total: 0, ..p }.everyone());
        let mobs = super::RoomMobs { alive: 7, total: Some(19) };
        // 12 of 19 killed.
        assert!((mobs.percent_cleared().unwrap() - 63.16).abs() < 0.01);
        assert_eq!(super::RoomMobs { alive: 0, total: Some(19) }.percent_cleared(), Some(100.0));
        assert_eq!(super::RoomMobs { alive: 0, total: None }.percent_cleared(), None);
    }

    #[test]
    fn exit_gathering_allows_five_missing_over_80() {
        use super::ExitGathering;
        let g = |near, in_final, total| ExitGathering { near, in_final, total };
        // 80 players: everyone must be there.
        assert!(!g(79, 0, 80).ready());
        assert!(g(78, 2, 80).ready());
        // 81+: 5 may be missing.
        assert!(g(76, 0, 81).ready());
        assert!(!g(75, 0, 81).ready());
        assert_eq!(g(75, 0, 81).missing(), 6);
        // Small groups: all of them; nobody: not ready.
        assert!(g(4, 0, 4).ready());
        assert!(!g(3, 0, 4).ready());
        assert!(!g(0, 0, 0).ready());
    }
}

/// The overworld's dimension id (dungeon entrances and the player outside).
pub const OVERWORLD: i64 = 1;

impl Position {
    /// Small hex tiles (the unit dungeon locations use), overworld only.
    pub fn overworld_tiles(&self) -> Option<(f64, f64)> {
        (self.dimension == OVERWORLD).then(|| (self.x as f64 / 1000.0, self.z as f64 / 1000.0))
    }
}

/// A dungeon entrance (relay `dungeon_state` + `dimension_network_state`;
/// user request: alert when nearby ones respawn).
#[derive(Clone, Debug, PartialEq)]
pub struct Dungeon {
    /// The entrance building's entity id.
    pub id: String,
    /// `building_desc.name`, e.g. "Abandoned Immortal Outpost".
    pub name: String,
    /// Entrance location, small hex tiles (overworld).
    pub x: f64,
    pub z: f64,
    /// Closed until it respawns.
    pub collapsed: bool,
    /// Cleared (boss beaten), collapses at this time; then `collapsed`.
    pub collapses_at: Option<f64>,
    /// When a collapsed dungeon opens again.
    pub respawn_at: Option<f64>,
    /// Catalog time from collapse to respawn (`interior_network_desc`).
    pub respawn_time: Option<f64>,
    /// Players inside (`interior_player_count_state`).
    pub players: Option<i64>,
    /// `building_desc.functions[0].level` (1 Giant Skitch Dungeon, 2
    /// Abandoned Immortal Outpost, 3 Starseeker Armory, 7 Araknir Den).
    pub tier: Option<i64>,
}

impl Dungeon {
    pub fn is_open(&self) -> bool {
        !self.collapsed && self.collapses_at.is_none()
    }

    /// When it's open again: the respawn time once collapsed; while it's
    /// collapsing, its collapse time + the catalog respawn time.
    pub fn opens_at(&self) -> Option<f64> {
        if self.collapsed { self.respawn_at } else { Some(self.collapses_at? + self.respawn_time?) }
    }

    /// Fraction of the way from collapse to respawn (bars, chips).
    pub fn respawn_progress(&self, now: f64) -> Option<f64> {
        let (end, total) = (self.respawn_at.filter(|_| self.collapsed)?, self.respawn_time.filter(|t| *t > 0.0)?);
        Some((1.0 - (end - now) / total).clamp(0.0, 1.0))
    }

    /// Straight-line distance in small hex tiles (an approximation on hex
    /// coordinates; fine for a range filter).
    pub fn distance(&self, from: (f64, f64)) -> f64 {
        (self.x - from.0).hypot(self.z - from.1)
    }
}

/// One active food buff (relay `active_buff_state` + `buff_desc`).
#[derive(Clone, Debug, PartialEq)]
pub struct FoodBuff {
    /// e.g. "Level 3 Food Regen", "Level 2 Deluxe Action Speed".
    pub name: String,
    /// Buff type "Food Regen" (the stamina/health regen every food gives);
    /// otherwise "Food Buffs" (extra effects of better food).
    pub is_regen: bool,
    pub ends_at: f64,
    /// Full length in seconds (for the bar).
    pub duration: f64,
}

/// The character's active food buffs. (Food names were dropped: several
/// foods give the same buffs and the names are long; the user preferred a
/// summary of the buffs.)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FoodState {
    pub buffs: Vec<FoodBuff>,
}

impl FoodBuff {
    /// "Level 3 Food Regen" → "Regen 3", "Level 2 Deluxe Action Speed" →
    /// "Deluxe Action Speed 2"; other names ("Mining Pie") unchanged.
    pub fn short_name(&self) -> String {
        let Some(rest) = self.name.strip_prefix("Level ") else { return self.name.clone() };
        let Some((level, what)) = rest.split_once(' ') else { return self.name.clone() };
        let what = if what == "Food Regen" { "Regen" } else { what };
        format!("{what} {level}")
    }
}

/// One started entry of the relay's `active_buff_state.active_buffs`;
/// which buffs are food comes from [`FoodBuffDesc`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RawBuff {
    pub id: i64,
    /// Unix seconds.
    pub start: f64,
    /// Seconds.
    pub duration: f64,
}

/// A food buff type (relay `buff_desc` rows of the two food buff types).
/// Cached in settings: the live channel only has buff ids, and the relay
/// can be down for a long time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoodBuffDesc {
    pub name: String,
    pub is_regen: bool,
}

impl FoodState {
    /// Food buffs among `buffs` (ids found in `descs`).
    pub fn from_raw(buffs: &[RawBuff], descs: &HashMap<i64, FoodBuffDesc>) -> Self {
        let buffs = buffs
            .iter()
            .filter_map(|b| {
                let desc = descs.get(&b.id)?;
                Some(FoodBuff { name: desc.name.clone(), is_regen: desc.is_regen, ends_at: b.start + b.duration, duration: b.duration })
            })
            .collect();
        Self { buffs }
    }

    /// When the food regen runs out, if it's active.
    pub fn regen_ends_at(&self, now: f64) -> Option<f64> {
        self.buffs.iter().filter(|b| b.is_regen && b.ends_at > now).map(|b| b.ends_at).reduce(f64::max)
    }

    /// Share of the food regen left (0...1), for the bar.
    pub fn regen_fraction(&self, now: f64) -> Option<f64> {
        let buff = self.buffs.iter().filter(|b| b.is_regen && b.ends_at > now).max_by(|a, b| a.ends_at.total_cmp(&b.ends_at))?;
        (buff.duration > 0.0).then(|| ((buff.ends_at - now) / buff.duration).clamp(0.0, 1.0))
    }

    pub fn active(&self, now: f64) -> impl Iterator<Item = &FoodBuff> {
        self.buffs.iter().filter(move |b| b.ends_at > now)
    }

    /// Active buffs, regen first: "Regen 3 · Deluxe Action Speed 2".
    pub fn summary(&self, now: f64) -> String {
        let mut buffs: Vec<&FoodBuff> = self.active(now).collect();
        buffs.sort_by_key(|b| (!b.is_regen, b.name.clone()));
        buffs.iter().map(|b| b.short_name()).collect::<Vec<_>>().join(" · ")
    }
}

/// A relay `/player?name=` search result.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct PlayerSummary {
    pub entity_id: String,
    pub username: String,
    pub signed_in: Option<bool>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weakness_phases() {
        // Landed at 100: buff 100–115, castable again at 129.
        let w = BossWeakness { casting_at: Some(100.0), active: Some((100.0, 115.0)), ready_at: Some(129.0) };
        assert_eq!(w.phase(99.5), Some(WeaknessPhase::Casting(100.0)));
        assert_eq!(w.phase(101.0), Some(WeaknessPhase::Active(115.0)));
        assert_eq!(w.phase(120.0), Some(WeaknessPhase::Cooldown(129.0)));
        assert_eq!(w.phase(130.0), Some(WeaknessPhase::Ready));
        // The next cast wins over the cooldown.
        let next = BossWeakness { casting_at: Some(131.0), ..w };
        assert_eq!(next.phase(130.2), Some(WeaknessPhase::Casting(131.0)));
        assert_eq!(BossWeakness { casting_at: None, active: None, ready_at: None }.phase(0.0), None);
    }

    #[test]
    fn rough_durations() {
        let r = |secs: f64| rough_duration_string(secs);
        assert_eq!([r(5.0), r(15.0), r(30.0), r(61.0), r(599.0), r(601.0), r(3500.0), r(3700.0), r(8000.0)], [
            "<15s", "<30s", "<1m", "2m", "10m", "15m", "1h", "1h 15m", "2h 15m"
        ]);
    }

    #[test]
    fn short_durations() {
        let s = |secs: f64| short_duration_string(secs);
        assert_eq!([s(0.0), s(14.2), s(59.0), s(61.0), s(299.0), s(3599.0), s(3600.0), s(4500.0), s(4501.0), s(7200.0)], [
            "0s", "15s", "59s", "2m", "5m", "1h", "1h", "1h 15m", "1h 16m", "2h"
        ]);
    }

    #[test]
    fn parses_relay_player_search() {
        let json = r#"[{"entity_id":"648518346633885895","last_active_timestamp":1795629491,"region":14,"signed_in":true,"username":"Tortle"}]"#;
        let players: Vec<PlayerSummary> = serde_json::from_str(json).unwrap();
        assert_eq!(players, vec![PlayerSummary { entity_id: "648518346633885895".into(), username: "Tortle".into(), signed_in: Some(true) }]);
    }

    #[test]
    fn food_regen_and_label() {
        let buff = |name: &str, is_regen, ends_at| FoodBuff { name: name.into(), is_regen, ends_at, duration: 100.0 };
        let food = FoodState {
            buffs: vec![
                buff("Level 2 Deluxe Action Speed", false, 200.0),
                buff("Level 3 Food Regen", true, 100.0),
                buff("Mining Pie", false, 200.0),
            ],
        };
        assert_eq!(food.regen_ends_at(50.0), Some(100.0));
        assert_eq!(food.regen_fraction(50.0), Some(0.5));
        assert_eq!(food.summary(50.0), "Regen 3 · Deluxe Action Speed 2 · Mining Pie");
        // The extra buffs alone don't count as food regen.
        assert_eq!(food.regen_ends_at(150.0), None);
        assert_eq!(food.summary(150.0), "Deluxe Action Speed 2 · Mining Pie");
    }
}

/// All timers: "1h 05m", "4m", or "42s" (seconds only under a minute;
/// user preference).
pub fn duration_string(seconds: f64) -> String {
    let total = seconds.max(0.0).ceil() as i64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}h {m:02}m")
    } else if m > 0 {
        // Round up so it never shows "0m" with time left.
        match m + (s > 0) as i64 {
            60 => "1h 00m".to_string(),
            rounded => format!("{rounded}m"),
        }
    } else {
        format!("{s}s")
    }
}

/// "1,234,567".
pub fn group_thousands(n: i64) -> String {
    let digits = n.abs().to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    if n < 0 { format!("-{out}") } else { out }
}

/// Compact timers (user request, compact floating window): "15s", "5m",
/// "1h 15m", "2h". Minutes round up like `duration_string` (never "0m"
/// with time left).
pub fn short_duration_string(seconds: f64) -> String {
    let total = seconds.max(0.0).ceil() as i64;
    if total < 60 {
        return format!("{total}s");
    }
    let minutes = (total + 59) / 60;
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h {m}m"),
    }
}

/// A rough estimate (craft time left; no "~", user: it's implied):
/// "<15s", "<30s", "<1m", "4m", "25m" (5-minute steps from 10m), "1h 15m"
/// (15-minute steps from an hour). Coarse so it doesn't tick with every
/// action.
pub fn rough_duration_string(seconds: f64) -> String {
    let step = |s: f64, unit: f64| (s / unit).ceil() * unit;
    match seconds.max(0.0) {
        s if s < 15.0 => "<15s".to_string(),
        s if s < 30.0 => "<30s".to_string(),
        s if s < 60.0 => "<1m".to_string(),
        s if s < 600.0 => short_duration_string(step(s, 60.0)),
        s if s < 3600.0 => short_duration_string(step(s, 300.0)),
        s => short_duration_string(step(s, 900.0)),
    }
}

/// Another player offering the character a trade (relay
/// `trade_session_state`, status `sessionOffered`).
#[derive(Clone, Debug, PartialEq)]
pub struct TradeOffer {
    /// The session's entity id.
    pub id: String,
    /// The initiator's username, once looked up.
    pub from: Option<String>,
}

/// Filled market orders waiting to be collected in one region (relay
/// `closed_listing_state`: coins from sell orders, items from buy orders,
/// held at the market until the owner collects them).
#[derive(Clone, Debug, PartialEq)]
pub struct MarketCollect {
    pub region: i64,
    /// Hex Coins (item 1).
    pub coins: i64,
    /// Every other item, summed quantities.
    pub items: i64,
}

/// The game's `Rarity` (schema order: default, common, uncommon, rare,
/// epic, legendary, mythic; the relay sends the index as a sum tag).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rarity {
    Common = 1,
    Uncommon = 2,
    Rare = 3,
    Epic = 4,
    Legendary = 5,
    Mythic = 6,
}

impl Rarity {
    /// The rarities an escaped fish can award, lowest first.
    pub const FISH_REWARDS: [Rarity; 5] = [Rarity::Uncommon, Rarity::Rare, Rarity::Epic, Rarity::Legendary, Rarity::Mythic];

    /// Sum tag → rarity; None for "default" (0) and unknown tags.
    pub fn from_tag(tag: i64) -> Option<Self> {
        Some(match tag {
            1 => Rarity::Common,
            2 => Rarity::Uncommon,
            3 => Rarity::Rare,
            4 => Rarity::Epic,
            5 => Rarity::Legendary,
            6 => Rarity::Mythic,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Rarity::Common => "Common",
            Rarity::Uncommon => "Uncommon",
            Rarity::Rare => "Rare",
            Rarity::Epic => "Epic",
            Rarity::Legendary => "Legendary",
            Rarity::Mythic => "Mythic",
        }
    }
}

/// A fish that escaped from an ocean fish school (user request): a
/// placeable of tag "Ocean Fishing Fish" owned by the character, e.g.
/// "Azure Fleeing Fish", "… Scattering Swimmers", "… Wandering
/// Waterlife", "… Fishy Fugitives", "The … One That Got Away". It
/// disappears when its timer runs out (30s / 120s) or when it's caught.
#[derive(Clone, Debug, PartialEq)]
pub struct EscapedFish {
    /// The placeable's entity id.
    pub id: String,
    pub name: String,
    /// Rarity of the fish it awards when caught (Fleeing Fish → Uncommon,
    /// …, One That Got Away → Mythic). None until looked up.
    pub reward: Option<Rarity>,
    /// When it swims off (relay `placeable_growth_timer`).
    pub ends_at: Option<f64>,
}

/// How long after the last hit a gather target still shows (hits come
/// every ~1–2s; a bar that blinks between them was "flickery" before).
pub const GATHER_WINDOW: f64 = 30.0;

/// The resource the player is gathering (relay `extract_outcome_state`
/// target): tree, plant, ore, fish school, …
#[derive(Clone, Debug, PartialEq)]
pub struct Gather {
    /// The resource's entity id.
    pub target: String,
    /// `resource_desc.name`, e.g. "Young Beech Tree".
    pub name: String,
    pub tier: Option<i64>,
    /// Skill its extraction recipe trains (`Skill` id).
    pub skill: Option<i64>,
    pub health: Option<f64>,
    pub max_health: Option<f64>,
    /// End of the resource's in-game timer (`resource_growth_timer`), e.g.
    /// a baited fish school turning dormant.
    pub ends_at: Option<f64>,
    /// That timer's catalog duration (max), for the bar.
    pub timer_duration: Option<f64>,
    /// A prospecting prize (Argent Ore, a Hexite fragment, …; user
    /// request): (left, earned) attempts. Its health never goes down, the
    /// player's earned attempts do (relay `prospecting_state.contribution`).
    pub attempts: Option<(i64, i64)>,
    pub last_hit_at: f64,
}

impl Gather {
    pub fn is_active(&self, now: f64) -> bool {
        now - self.last_hit_at <= GATHER_WINDOW
    }

    /// Used up: the shown value reached 0 (fishing timer ran out, no
    /// attempts left on a prize, or health 0, which is also how a resource
    /// whose rows are gone looks).
    pub fn is_dead(&self, now: f64) -> bool {
        if self.shows_timer() {
            self.ends_at.is_some_and(|end| end <= now)
        } else if let Some((left, _)) = self.attempts {
            left <= 0 || self.health.is_some_and(|h| h <= 0.0)
        } else {
            self.health.is_some_and(|h| h <= 0.0)
        }
    }

    /// Bar fill and text: fishing shows the spot's time left (user
    /// request), a prospecting prize the attempts left ("12 left"),
    /// everything else the resource's health left in percent (rounded up,
    /// so it never shows 0% before it's gone).
    /// Fishing with an in-game timer: the bar shows time left, not health.
    pub fn shows_timer(&self) -> bool {
        self.skill == Some(super::skill::Skill::Fishing as i64) && self.ends_at.is_some()
    }

    pub fn bar(&self, now: f64) -> Option<(f64, String)> {
        if self.shows_timer()
            && let Some(end) = self.ends_at
        {
            let left = (end - now).max(0.0);
            let total = self.timer_duration.unwrap_or(left).max(left);
            let fraction = if total > 0.0 { left / total } else { 0.0 };
            return Some((fraction, duration_string(left)));
        }
        if let Some((left, earned)) = self.attempts {
            let fraction = if earned > 0 { (left as f64 / earned as f64).clamp(0.0, 1.0) } else { 0.0 };
            return Some((fraction, format!("{} left", left.max(0))));
        }
        let (health, max) = (self.health?, self.max_health.filter(|m| *m > 0.0)?);
        let fraction = (health / max).clamp(0.0, 1.0);
        Some((fraction, format!("{}%", (fraction * 100.0).ceil() as i64)))
    }
}

#[cfg(test)]
mod gather_tests {
    use super::*;

    fn gather(skill: i64) -> Gather {
        Gather {
            target: "1".into(),
            name: "Young Beech Tree".into(),
            tier: Some(1),
            skill: Some(skill),
            health: Some(2640.0),
            max_health: Some(3000.0),
            ends_at: Some(1250.0),
            timer_duration: Some(500.0),
            attempts: None,
            last_hit_at: 1000.0,
        }
    }

    #[test]
    fn prize_shows_attempts_left() {
        // Argent Ore: health stays at max, attempts count down.
        let mut ore = gather(5);
        ore.health = Some(250_000.0);
        ore.max_health = Some(250_000.0);
        ore.attempts = Some((12, 36));
        assert_eq!(ore.bar(1000.0), Some((12.0 / 36.0, "12 left".into())));
        assert!(!ore.is_dead(1000.0));
        ore.attempts = Some((0, 36));
        assert_eq!(ore.bar(1000.0), Some((0.0, "0 left".into())));
        assert!(ore.is_dead(1000.0));
    }

    #[test]
    fn health_bar_and_fishing_timer() {
        // Forestry: health left, timer ignored.
        assert_eq!(gather(2).bar(1000.0), Some((0.88, "88%".into())));
        // Fishing: the spot's time left (4m 10s → "5m"; seconds under 1m).
        assert_eq!(gather(12).bar(1000.0), Some((0.5, "5m".into())));
        assert_eq!(gather(12).bar(1208.0), Some((42.0 / 500.0, "42s".into())));
        // Fishing spot without a timer: health.
        let mut no_timer = gather(12);
        no_timer.ends_at = None;
        assert_eq!(no_timer.bar(1000.0).map(|b| b.1), Some("88%".into()));
        assert!(gather(2).is_active(1030.0) && !gather(2).is_active(1031.0));
    }

    #[test]
    fn dies_at_zero_health_or_timer() {
        let mut tree = gather(2);
        assert!(!tree.is_dead(2000.0)); // timer ignored for non-fishing
        tree.health = Some(0.0);
        assert!(tree.is_dead(1000.0));
        let fish = gather(12);
        assert!(!fish.is_dead(1249.0) && fish.is_dead(1250.0));
    }
}
