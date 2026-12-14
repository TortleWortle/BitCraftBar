//! The hub: one character's region feeds combined into one picture. It
//! holds each region's last rows and connection state, and turns every
//! change into the [`NetEvent`]s the character's model needs. No I/O: the
//! network loop (`net::relay_hub`) runs the feeds and passes what they send
//! in here.
//!
//! Lists are sent once every followed region delivered its rows (so a
//! region still loading never looks like missing crafts or plants), then
//! on every change. A region that's reconnecting keeps its last rows.
//! Regions that refuse for good (not mirrored) are ignored.

use std::collections::{BTreeSet, HashMap};

use super::relay::{self, RegionData};
use super::{NetEvent, RelayPlayer, RelayState};
use crate::core::combat::Fight;
use crate::core::dungeons::Dungeon;
use crate::core::placeables::OwnedPlaceables;
use crate::core::slayer::SlayerData;
use crate::core::traderun::Dropoff;
use crate::core::types::{CraftInfo, FoodBuffDesc, MarketCollect, PassiveCraft, RawBuff, TradeOffer};

/// What one change produced.
#[derive(Debug, Default)]
pub struct HubOutput {
    /// Events to hand to the model, in order (the model relies on parts
    /// of it, e.g. the player's rows before XP).
    pub events: Vec<NetEvent>,
    /// Where the player is now (rounded; the last overworld spot while
    /// inside), for the feeds' slayer lookups. Only when it changed.
    pub near: Option<(f64, f64)>,
}

pub struct Hub {
    regions: BTreeSet<i64>,
    states: HashMap<i64, RelayState>,
    data: HashMap<i64, RegionData>,
    loaded: bool,
    near: Option<(f64, f64)>,
    // Last value sent per event: each is only sent when it changes.
    sent_state: Latch<RelayState>,
    sent_player: Latch<Option<RelayPlayer>>,
    sent_crafts: Latch<Vec<CraftInfo>>,
    sent_passive: Latch<Vec<PassiveCraft>>,
    sent_owned: Latch<OwnedPlaceables>,
    sent_buffs: Latch<Vec<RawBuff>>,
    sent_descs: Latch<HashMap<i64, FoodBuffDesc>>,
    sent_xp: Latch<Vec<(i64, i64)>>,
    sent_stamina: Latch<f64>,
    sent_satiation: Latch<f64>,
    sent_trades: Latch<Vec<TradeOffer>>,
    sent_market: Latch<Vec<MarketCollect>>,
    sent_dungeons: Latch<Vec<Dungeon>>,
    sent_mates: Latch<Vec<String>>,
    sent_fights: Latch<Vec<Fight>>,
    sent_slayer: Latch<SlayerData>,
    sent_dropoffs: Latch<Vec<Dropoff>>,
}

impl Hub {
    pub fn new() -> Self {
        Hub {
            regions: BTreeSet::new(),
            states: HashMap::new(),
            data: HashMap::new(),
            loaded: false,
            near: None,
            sent_state: Latch::default(),
            // No player is what the model assumes at first: not sent.
            sent_player: Latch(Some(None)),
            sent_crafts: Latch::default(),
            sent_passive: Latch::default(),
            sent_owned: Latch::default(),
            sent_buffs: Latch::default(),
            sent_descs: Latch::default(),
            sent_xp: Latch::default(),
            sent_stamina: Latch::default(),
            sent_satiation: Latch::default(),
            sent_trades: Latch::default(),
            sent_market: Latch::default(),
            sent_dungeons: Latch::default(),
            sent_mates: Latch::default(),
            sent_fights: Latch::default(),
            sent_slayer: Latch::default(),
            sent_dropoffs: Latch::default(),
        }
    }

    /// The regions to follow now; the others' rows and states are dropped.
    pub fn set_regions(&mut self, all: BTreeSet<i64>) -> HubOutput {
        self.states.retain(|r, _| all.contains(r));
        self.data.retain(|r, _| all.contains(r));
        self.regions = all;
        self.update()
    }

    /// A region's connection state changed. Ignored for regions not
    /// followed (a feed's last message after it was dropped).
    pub fn on_state(&mut self, region: i64, state: RelayState) -> HubOutput {
        if !self.regions.contains(&region) {
            return HubOutput::default();
        }
        self.states.insert(region, state);
        self.update()
    }

    /// A region sent its rows (all of them, after every update).
    pub fn on_data(&mut self, region: i64, data: RegionData) -> HubOutput {
        if !self.regions.contains(&region) {
            return HubOutput::default();
        }
        self.data.insert(region, data);
        self.update()
    }

    fn update(&mut self) -> HubOutput {
        let mut out = HubOutput::default();
        let events = &mut out.events;
        let data = &self.data;
        if let Some(state) = self.sent_state.changed(overall_state(&self.regions, &self.states)) {
            events.push(NetEvent::Relay(state));
        }
        if !all_delivered(&self.regions, &self.states, data) {
            return out;
        }
        // Crafting stations and placeables stay in their region (escaped
        // fish and drops: where they spawned).
        if let Some(list) = self.sent_crafts.changed(merge_by(data, |d| &d.crafts, |c| c.id.as_str())) {
            events.push(NetEvent::RelayCrafts(list));
        }
        if let Some(list) = self.sent_passive.changed(merge_by(data, |d| &d.passive, |c| c.id.as_str())) {
            events.push(NetEvent::RelayPassiveCrafts(list));
        }
        let owned = OwnedPlaceables {
            plants: merge_by(data, |d| &d.owned.plants, |p| p.id.as_str()),
            placeables: merge_by(data, |d| &d.owned.placeables, |p| p.id.as_str()),
            drops: merge_by(data, |d| &d.owned.drops, |d| d.id.as_str()),
            escaped_fish: merge_by(data, |d| &d.owned.escaped_fish, |f| f.id.as_str()),
        };
        if let Some(owned) = self.sent_owned.changed(owned) {
            events.push(NetEvent::Placeables(owned));
        }
        // The player's own rows (XP, stamina, buffs, stats, online status)
        // are in the region the player is in: the one that has
        // `player_state`. After traveling, the old region can still hold a
        // stale copy while it's reconnecting, so a live region wins.
        let player_region = data
            .iter()
            .filter(|(_, d)| d.signed_in.is_some())
            .max_by_key(|(r, _)| self.states.get(r) == Some(&RelayState::Live))
            .map(|(r, _)| *r);
        let player = player_region.and_then(|r| data.get(&r));
        let player_info = player.and_then(|d| {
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
                region: player_region?,
            })
        });
        // Slayer: where the player is (rounded; the last overworld spot
        // while inside), for the feeds' nearby lookups.
        if let Some(near) = player.and_then(|d| d.position).and_then(|p| p.overworld_tiles()).map(crate::core::slayer::round_near)
            && self.near != Some(near)
        {
            self.near = Some(near);
            out.near = Some(near);
        }
        if let Some(info) = self.sent_player.changed(player_info) {
            events.push(NetEvent::RelayPlayer(info));
        }
        if let Some(d) = player {
            if let Some(xp) = d.experience.clone().and_then(|xp| self.sent_xp.changed(xp)) {
                events.push(NetEvent::Experience(xp));
            }
            if let Some(v) = d.stamina.and_then(|v| self.sent_stamina.changed(v)) {
                events.push(NetEvent::Stamina(v));
            }
            if let Some(v) = d.satiation.and_then(|v| self.sent_satiation.changed(v)) {
                events.push(NetEvent::Satiation(v));
            }
            if let Some(buffs) = self.sent_buffs.changed(d.buffs.clone()) {
                events.push(NetEvent::RelayBuffs(buffs));
            }
        }
        // Sessions live in the region the players are in.
        if let Some(trades) = self.sent_trades.changed(merge_by(data, |d| &d.trades, |t| t.id.as_str())) {
            events.push(NetEvent::TradeOffers(trades));
        }
        // Filled orders sit in the market's region.
        let mut market: Vec<MarketCollect> = data.values().filter_map(|d| d.market.clone()).collect();
        market.sort_by_key(|m| m.region);
        if let Some(market) = self.sent_market.changed(market) {
            events.push(NetEvent::MarketCollect(market));
        }
        // Dungeons stay in their region; a player near a region's edge
        // can be close to the next region's.
        if let Some(dungeons) = self.sent_dungeons.changed(merge_by(data, |d| &d.dungeons, |d| d.id.as_str())) {
            events.push(NetEvent::Dungeons(dungeons));
        }
        // Claim members live in the claim's region.
        if let Some(mates) = self.sent_mates.changed(merge_by(data, |d| &d.claim_mates, |m| m.as_str())) {
            events.push(NetEvent::ClaimMates(mates));
        }
        // Enemies stay in their region (the dungeon's).
        if let Some(fights) = self.sent_fights.changed(merge_by(data, |d| &d.fights, |f| f.enemy.as_str())) {
            events.push(NetEvent::Fights(fights));
        }
        // Dens, herds and mobs stay in their region; the spawn catalog is
        // the same in every region.
        let mut homes: std::collections::BTreeMap<i64, Vec<String>> = Default::default();
        for d in data.values() {
            for (t, biomes) in &d.slayer.homes {
                let list = homes.entry(*t).or_default();
                list.extend(biomes.iter().cloned());
                list.sort();
                list.dedup();
            }
        }
        let slayer = SlayerData {
            dens: merge_by(data, |d| &d.slayer.dens, |d| d.id.as_str()),
            herds: merge_by(data, |d| &d.slayer.herds, |h| h.id.as_str()),
            mobs: merge_by(data, |d| &d.slayer.mobs, |m| m.id.as_str()),
            homes: homes.into_iter().collect(),
            region: player_region,
        };
        if let Some(slayer) = self.sent_slayer.changed(slayer) {
            events.push(NetEvent::Slayer(slayer));
        }
        // Drop-off nodes stay in their region.
        if let Some(dropoffs) = self.sent_dropoffs.changed(merge_by(data, |d| &d.dropoffs, |d| d.id.as_str())) {
            events.push(NetEvent::Dropoffs(dropoffs));
        }
        let descs: HashMap<i64, FoodBuffDesc> = data.values().flat_map(|d| d.food_descs.clone()).collect();
        if let Some(descs) = Some(descs).filter(|d| !d.is_empty()).and_then(|d| self.sent_descs.changed(d)) {
            events.push(NetEvent::FoodBuffDescs(descs));
        }
        if !self.loaded {
            events.push(NetEvent::RelayLoaded);
            self.loaded = true;
        }
        out
    }
}

/// The last value sent for one event, so it's only sent again when it
/// changes (every region update re-sends everything).
struct Latch<T>(Option<T>);

impl<T> Default for Latch<T> {
    fn default() -> Self {
        Latch(None)
    }
}

impl<T: PartialEq + Clone> Latch<T> {
    /// `value` when it differs from the last one (now remembered as sent).
    fn changed(&mut self, value: T) -> Option<T> {
        if self.0.as_ref() == Some(&value) {
            return None;
        }
        self.0 = Some(value.clone());
        Some(value)
    }
}

/// One list from every region's `list`, sorted and deduplicated by `key`
/// (a reconnecting region can still hold a copy of a row that moved).
fn merge_by<T: Clone, K: Ord + ?Sized>(data: &HashMap<i64, RegionData>, list: impl Fn(&RegionData) -> &Vec<T>, key: impl Fn(&T) -> &K) -> Vec<T> {
    let mut merged: Vec<T> = data.values().flat_map(|d| list(d).iter().cloned()).collect();
    merged.sort_by(|a, b| key(a).cmp(key(b)));
    merged.dedup_by(|a, b| key(a) == key(b));
    merged
}

/// A region that refuses for good (not mirrored): left out.
fn refused_for_good(state: Option<&RelayState>) -> bool {
    matches!(state, Some(RelayState::Unavailable(reason)) if !relay::is_transient(reason))
}

/// Worst of the followed regions, ignoring those that refuse for good:
/// any disconnected → Disconnected, all live → Live, else Connecting
/// (also "still loading" refusals).
fn overall_state(regions: &BTreeSet<i64>, states: &HashMap<i64, RelayState>) -> RelayState {
    if regions.is_empty() {
        return RelayState::Off;
    }
    let relevant: Vec<Option<&RelayState>> = regions.iter().map(|r| states.get(r)).filter(|s| !refused_for_good(*s)).collect();
    if relevant.is_empty() {
        RelayState::Unavailable("no mirrored region".into())
    } else if relevant.iter().any(|s| *s == Some(&RelayState::Disconnected)) {
        RelayState::Disconnected
    } else if relevant.iter().all(|s| *s == Some(&RelayState::Live)) {
        RelayState::Live
    } else {
        RelayState::Connecting
    }
}

/// Every followed region (except those refusing for good) has sent its
/// rows at least once.
fn all_delivered(regions: &BTreeSet<i64>, states: &HashMap<i64, RelayState>, data: &HashMap<i64, RegionData>) -> bool {
    !data.is_empty() && regions.iter().all(|r| data.contains_key(r) || refused_for_good(states.get(r)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::types::Position;

    fn hub(regions: &[i64]) -> Hub {
        let mut hub = Hub::new();
        hub.set_regions(regions.iter().copied().collect());
        hub
    }

    fn mates(names: &[&str]) -> RegionData {
        RegionData { claim_mates: names.iter().map(|m| m.to_string()).collect(), ..Default::default() }
    }

    fn player(stamina: f64) -> RegionData {
        RegionData { signed_in: Some(true), stamina: Some(stamina), experience: Some(vec![(1, 10)]), ..Default::default() }
    }

    fn sent_mates(out: &HubOutput) -> Option<&Vec<String>> {
        out.events.iter().find_map(|e| match e {
            NetEvent::ClaimMates(m) => Some(m),
            _ => None,
        })
    }

    fn position(out: &HubOutput, wanted: fn(&NetEvent) -> bool) -> Option<usize> {
        out.events.iter().position(wanted)
    }

    #[test]
    fn waits_until_every_region_delivered() {
        let mut hub = hub(&[13, 14]);
        let first = hub.on_data(13, mates(&["a"]));
        assert!(sent_mates(&first).is_none());
        assert!(!first.events.iter().any(|e| matches!(e, NetEvent::RelayLoaded)));
        let second = hub.on_data(14, mates(&["b"]));
        assert_eq!(sent_mates(&second).unwrap(), &["a", "b"]);
    }

    #[test]
    fn lasting_refusal_is_skipped_but_still_loading_blocks() {
        let mut hub = hub(&[13, 14]);
        hub.on_state(14, RelayState::Unavailable("module is still loading its initial state from upstream; retry shortly".into()));
        assert!(sent_mates(&hub.on_data(13, mates(&["a"]))).is_none());
        let refused = hub.on_state(14, RelayState::Unavailable("nginx 502 Bad Gateway".into()));
        assert_eq!(sent_mates(&refused).unwrap(), &["a"]);
    }

    #[test]
    fn live_player_region_wins_over_a_stale_copy() {
        let mut hub = hub(&[13, 14]);
        hub.on_state(13, RelayState::Disconnected);
        hub.on_state(14, RelayState::Live);
        hub.on_data(13, player(10.0));
        let out = hub.on_data(14, player(50.0));
        assert!(out.events.iter().any(|e| matches!(e, NetEvent::Stamina(v) if *v == 50.0)));
        assert!(!out.events.iter().any(|e| matches!(e, NetEvent::Stamina(v) if *v == 10.0)));
        assert!(out.events.iter().any(|e| matches!(e, NetEvent::RelayPlayer(Some(p)) if p.region == 14)));
    }

    #[test]
    fn an_unchanged_update_sends_nothing() {
        let mut hub = hub(&[13]);
        hub.on_state(13, RelayState::Live);
        assert!(!hub.on_data(13, player(50.0)).events.is_empty());
        let again = hub.on_data(13, player(50.0));
        assert!(again.events.is_empty(), "{:?}", again.events);
    }

    #[test]
    fn loaded_is_sent_once_and_last() {
        let mut hub = hub(&[13]);
        let first = hub.on_data(13, player(50.0));
        assert!(matches!(first.events.last(), Some(NetEvent::RelayLoaded)));
        let next = hub.on_data(13, player(40.0));
        assert!(!next.events.iter().any(|e| matches!(e, NetEvent::RelayLoaded)));
    }

    #[test]
    fn player_rows_come_before_experience() {
        let mut hub = hub(&[13]);
        let out = hub.on_data(13, player(50.0));
        let player = position(&out, |e| matches!(e, NetEvent::RelayPlayer(_))).unwrap();
        let xp = position(&out, |e| matches!(e, NetEvent::Experience(_))).unwrap();
        assert!(player < xp);
    }

    #[test]
    fn connection_state_follows_the_worst_region() {
        let state = |out: HubOutput| {
            out.events.into_iter().find_map(|e| match e {
                NetEvent::Relay(s) => Some(s),
                _ => None,
            })
        };
        let mut hub = Hub::new();
        assert_eq!(state(hub.set_regions(BTreeSet::from([13, 14]))), Some(RelayState::Connecting));
        hub.on_state(13, RelayState::Live);
        assert_eq!(state(hub.on_state(14, RelayState::Live)), Some(RelayState::Live));
        assert_eq!(state(hub.on_state(14, RelayState::Disconnected)), Some(RelayState::Disconnected));
        // A region that refuses for good doesn't count.
        assert_eq!(state(hub.on_state(14, RelayState::Unavailable("nginx 502".into()))), Some(RelayState::Live));
        assert_eq!(state(hub.on_state(13, RelayState::Unavailable("nginx 502".into()))), Some(RelayState::Unavailable("no mirrored region".into())));
    }

    #[test]
    fn a_dropped_region_leaves_the_merged_lists() {
        let mut hub = hub(&[13, 14]);
        hub.on_data(13, mates(&["b", "a"]));
        assert_eq!(sent_mates(&hub.on_data(14, mates(&["a", "c"]))).unwrap(), &["a", "b", "c"]);
        assert_eq!(sent_mates(&hub.set_regions(BTreeSet::from([13]))).unwrap(), &["a", "b"]);
        // Its feed's last message is ignored.
        assert!(hub.on_data(14, mates(&["z"])).events.is_empty());
    }

    #[test]
    fn near_follows_the_overworld_position() {
        let at = |x: i64, dimension: i64| RegionData { signed_in: Some(true), position: Some(Position { x, z: 200_000, dimension }), ..Default::default() };
        let mut hub = hub(&[13]);
        let near = hub.on_data(13, at(100_000, 1)).near;
        assert_eq!(near, Some(crate::core::slayer::round_near((100.0, 200.0))));
        assert_eq!(hub.on_data(13, at(100_000, 1)).near, None);
        // Inside (a dungeon, a building): the last overworld spot stays.
        assert_eq!(hub.on_data(13, at(500_000, 7)).near, None);
    }

    #[test]
    fn absent_values_are_not_sent_as_clears() {
        let mut hub = hub(&[13]);
        // No player yet: the model already assumes none.
        let first = hub.on_data(13, mates(&["a"]));
        assert!(!first.events.iter().any(|e| matches!(e, NetEvent::RelayPlayer(_))));
        // Nor empty food buff types.
        assert!(!first.events.iter().any(|e| matches!(e, NetEvent::FoodBuffDescs(_))));
        hub.on_data(13, player(50.0));
        // XP and stamina missing from an update keep their last value.
        let out = hub.on_data(13, RegionData { signed_in: Some(true), ..Default::default() });
        assert!(!out.events.iter().any(|e| matches!(e, NetEvent::Experience(_) | NetEvent::Stamina(_))));
    }
}
