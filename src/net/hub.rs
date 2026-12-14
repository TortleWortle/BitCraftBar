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
use std::mem::{Discriminant, discriminant};

use super::relay::{self, RegionData, Regions, combat, crafts, dungeons, market, placeables, player, slayer, traderun};
use super::{NetEvent, RelayState};

/// One kind of data combined across regions: its event, or None to send
/// nothing (nothing to say yet; never a clear).
type MergeRule = fn(&Regions) -> Option<NetEvent>;

/// Every merge rule, in the order their events are sent: the model relies
/// on parts of it (the player's rows before XP …). A new relay-backed
/// list adds its rule here, next to its reader in `relay/<feature>.rs`.
const MERGE_RULES: &[MergeRule] = &[
    crafts::merge_crafts,
    crafts::merge_passive,
    placeables::merge_owned,
    player::merge_player,
    player::merge_experience,
    player::merge_stamina,
    player::merge_satiation,
    player::merge_buffs,
    market::merge_trades,
    market::merge_market,
    dungeons::merge_dungeons,
    combat::merge_claim_mates,
    combat::merge_fights,
    slayer::merge_slayer,
    traderun::merge_dropoffs,
    player::merge_food_descs,
];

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
    sent: Latch,
    loaded: bool,
    near: Option<(f64, f64)>,
}

impl Hub {
    pub fn new() -> Self {
        let mut sent = Latch::default();
        // No player is what the model assumes at first: not sent.
        sent.changed(NetEvent::RelayPlayer(None));
        Hub { regions: BTreeSet::new(), states: HashMap::new(), data: HashMap::new(), sent, loaded: false, near: None }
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
        out.events.extend(self.sent.changed(NetEvent::Relay(overall_state(&self.regions, &self.states))));
        if !all_delivered(&self.regions, &self.states, &self.data) {
            return out;
        }
        let regions = Regions::new(&self.data, player_region(&self.data, &self.states));
        for rule in MERGE_RULES {
            out.events.extend(rule(&regions).and_then(|event| self.sent.changed(event)));
        }
        if let Some(near) = regions.player().and_then(|(_, d)| d.position?.overworld_tiles()).map(crate::core::slayer::round_near)
            && self.near != Some(near)
        {
            self.near = Some(near);
            out.near = Some(near);
        }
        if !self.loaded {
            out.events.push(NetEvent::RelayLoaded);
            self.loaded = true;
        }
        out
    }
}

/// The last event sent of each kind, so each is only sent again when it
/// changes (every region update re-sends everything).
#[derive(Default)]
struct Latch(HashMap<Discriminant<NetEvent>, NetEvent>);

impl Latch {
    /// `event` when it differs from the last of its kind (now remembered
    /// as sent).
    fn changed(&mut self, event: NetEvent) -> Option<NetEvent> {
        let kind = discriminant(&event);
        if self.0.get(&kind) == Some(&event) {
            return None;
        }
        self.0.insert(kind, event.clone());
        Some(event)
    }
}

/// The player region: the one that has `player_state`. After traveling,
/// the old region can still hold a stale copy while it's reconnecting, so
/// a live region wins.
fn player_region(data: &HashMap<i64, RegionData>, states: &HashMap<i64, RelayState>) -> Option<i64> {
    data.iter()
        .filter(|(_, d)| d.signed_in.is_some())
        .max_by_key(|(r, _)| states.get(r) == Some(&RelayState::Live))
        .map(|(r, _)| *r)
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
