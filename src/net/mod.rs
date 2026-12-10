//! Networking on a background Tokio runtime. The UI sends [`Command`]s and
//! receives [`Outgoing`] messages; per-character events carry the user id
//! (several characters are tracked at once; events for one that was
//! removed are dropped). Everything comes
//! from the relay (`relay.bitcraftsync.app`): websocket feeds per region
//! (`relay/`) and its HTTP API (`api.rs`: player search, region list).

pub mod api;
pub mod relay;
pub mod terrain;

use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

use crate::core::combat::Fight;
use crate::core::dungeons::Dungeon;
use crate::core::placeables::OwnedPlaceables;
use crate::core::prospecting::Prospect;
use crate::core::slayer::{Interest, Picked, SlayerData};
use crate::core::traderun::Dropoff;
use crate::core::types::{
    CraftInfo, FoodBuffDesc, Gather, MarketCollect, PassiveCraft, PlayerSummary, Position, RawBuff,
    TradeOffer,
};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub enum RelayState {
    Off,
    Connecting,
    /// Initial subscription received; data is current.
    Live,
    /// Connection dropped or failed; retrying with backoff.
    Disconnected,
    /// Refused (still loading, or region not mirrored); retried.
    Unavailable(String),
}

#[derive(Debug)]
pub enum NetEvent {
    /// The player's rows below are sent when they change (every region
    /// update re-sends its data). The first XP list is a snapshot.
    Experience(Vec<(i64, i64)>),
    Stamina(f64),
    Satiation(f64),
    Relay(RelayState),
    /// Every followed region delivered its rows (sent once per character).
    RelayLoaded,
    RelayCrafts(Vec<CraftInfo>),
    RelayPassiveCrafts(Vec<PassiveCraft>),
    /// Everything the character owns: crops, placeables (trees, traps,
    /// sifters, …), drops (geodes, tree stashes, animal lures, …) and
    /// fish escaped from an ocean school (all regions, by id), on change.
    Placeables(OwnedPlaceables),
    /// The player's started buffs (`active_buff_state`).
    RelayBuffs(Vec<RawBuff>),
    /// Food buff types (`buff_desc`).
    FoodBuffDescs(HashMap<i64, FoodBuffDesc>),
    /// The player's own rows (region the player is in). None: no region
    /// has them.
    RelayPlayer(Option<RelayPlayer>),
    /// Open trade offers to the character (all regions), on change.
    TradeOffers(Vec<TradeOffer>),
    /// Filled market orders to collect, per region (ascending), on change.
    MarketCollect(Vec<MarketCollect>),
    /// Dungeon entrances (all regions, by id), on change.
    Dungeons(Vec<Dungeon>),
    /// Players sharing a claim with the character (all regions), on
    /// change (DPS meter filter).
    ClaimMates(Vec<String>),
    /// Enemies being fought with every player's contribution (all
    /// regions, by enemy), on change (DPS meter).
    Fights(Vec<Fight>),
    /// The picked monster kinds' dens and live mobs (all regions), on
    /// change (slayer window; empty unless this character's is on).
    Slayer(SlayerData),
    /// Every traderun drop-off node (all regions, by id), on change.
    Dropoffs(Vec<Dropoff>),
}

/// Relay `active_buff_state.active_buffs` (`[buff_id, [start (Unix s)],
/// duration (s), values]`, start possibly `{"…": n}`) → started buffs.
/// None if `list` isn't an array.
pub fn parse_buffs(list: &Value) -> Option<Vec<RawBuff>> {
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

#[derive(Clone, Debug, PartialEq)]
pub struct RelayPlayer {
    pub signed_in: bool,
    /// `player_username_state.username`.
    pub username: Option<String>,
    /// `character_stats_state.values` (1 = max stamina, 19 = max satiation).
    pub stats: Option<Vec<f64>>,
    /// `health_state.health` (max = stats value 0).
    pub health: Option<f64>,
    /// `mobile_entity_state` location (x, z), for "moved recently".
    pub position: Option<Position>,
    /// The dungeon room the player is in (`combat_dimension_state`; the
    /// DPS meter opens): presence, mobs, boss mechanic. None outside.
    pub dungeon: Option<crate::core::dungeon_run::DungeonRoom>,
    /// The resource last hit (`extract_outcome_state` target).
    pub gather: Option<Gather>,
    /// The current prospecting search, with the next step's estimate.
    pub prospect: Option<Prospect>,
    /// Traderun shipments carried (cargo ids).
    pub shipments: Vec<i64>,
    /// How the character moves (route planning); None while looking up.
    pub mount: Option<crate::core::route::Mover>,
    /// The region the player is in (route planning: whose terrain to ask
    /// first).
    pub region: i64,
}

pub enum Outgoing {
    Event { user: String, event: NetEvent },
    SearchResults { query: String, result: Result<Vec<PlayerSummary>, String> },
    /// A GitHub release newer than this build (update check).
    UpdateAvailable(api::Release),
    /// Answer to `Command::CheckUpdates`: the newer release, None when
    /// up to date, or the error.
    UpdateChecked(Result<Option<api::Release>, String>),
    /// Answer to `Command::FetchTerrain`.
    Terrain(terrain::Fetched),
}

pub enum Command {
    /// Start tracking a character (no-op if already tracked).
    Track(String),
    /// Stop tracking a character (closes its relay feeds).
    Untrack(String),
    Search(String),
    /// Look for a new release now (main window "Check for updates").
    CheckUpdates,
    /// Slayer window: look up these monster kinds' mobs / dens for this
    /// character only (None / empty: for nobody).
    Slayer { user: Option<String>, picked: Picked },
    /// Traderun routes: download these terrain chunks, asking the
    /// `prefer` regions first, then every other mirrored one.
    FetchTerrain { prefer: Vec<i64>, chunks: Vec<u64> },
}

/// How often to re-read the relay's region list (`/health`); regions are
/// only added, rarely change, and the relay asks not to poll tightly.
const REGIONS_INTERVAL: Duration = Duration::from_secs(5 * 60);
/// Retry after `/health` failed (nothing is followed until it answers).
const REGIONS_RETRY: Duration = Duration::from_secs(15);
/// How often to look for a new release (also once at startup).
const UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(12 * 60 * 60);

/// Starts the network thread; messages for the UI go to `out`.
pub fn start(out: async_channel::Sender<Outgoing>) -> mpsc::UnboundedSender<Command> {
    let (tx, rx) = mpsc::unbounded_channel();
    std::thread::Builder::new()
        .name("network".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("tokio runtime");
            runtime.block_on(manager(rx, out));
        })
        .expect("network thread");
    tx
}

async fn manager(mut commands: mpsc::UnboundedReceiver<Command>, out: async_channel::Sender<Outgoing>) {
    tokio::spawn(check_updates(out.clone()));
    // One task per tracked character; dropping it aborts it (and its
    // relay feeds). With it, what its slayer lookups are.
    let mut tracked: HashMap<String, (AbortOnDrop, watch::Sender<Picked>)> = HashMap::new();
    // The slayer window's character and kinds.
    let mut slayer: (Option<String>, Picked) = (None, Picked::default());
    let types_for = |slayer: &(Option<String>, Picked), user: &str| {
        if slayer.0.as_deref() == Some(user) { slayer.1.clone() } else { Picked::default() }
    };
    while let Some(command) = commands.recv().await {
        match command {
            Command::Track(user) => {
                if !tracked.contains_key(&user) {
                    let (types, types_rx) = watch::channel(types_for(&slayer, &user));
                    let task = AbortOnDrop(tokio::spawn(track(user.clone(), types_rx, out.clone())));
                    tracked.insert(user, (task, types));
                }
            }
            Command::Slayer { user, picked } => {
                slayer = (user, picked);
                for (user, (_, types)) in &tracked {
                    types.send_if_modified(|current| {
                        let wanted = types_for(&slayer, user);
                        let changed = *current != wanted;
                        *current = wanted;
                        changed
                    });
                }
            }
            Command::Untrack(user) => {
                tracked.remove(&user);
            }
            Command::CheckUpdates => {
                let out = out.clone();
                tokio::spawn(async move {
                    let _ = out.send(Outgoing::UpdateChecked(newer_release().await)).await;
                });
            }
            Command::FetchTerrain { prefer, chunks } => {
                let out = out.clone();
                tokio::spawn(async move {
                    let mut regions = prefer;
                    if let Ok(all) = api::relay_regions().await {
                        for r in all {
                            if !regions.contains(&r) {
                                regions.push(r);
                            }
                        }
                    }
                    let _ = out.send(Outgoing::Terrain(terrain::fetch(regions, chunks).await)).await;
                });
            }
            Command::Search(query) => {
                let out = out.clone();
                tokio::spawn(async move {
                    let result = api::search_players(&query).await.map_err(|e| e.to_string());
                    let _ = out.send(Outgoing::SearchResults { query, result }).await;
                });
            }
        }
    }
}

/// Startup + every 12h: tell the UI when GitHub has a newer release.
/// Errors (offline, no releases yet, rate limit) are ignored.
async fn check_updates(out: async_channel::Sender<Outgoing>) {
    loop {
        match newer_release().await {
            Ok(Some(release)) => {
                let _ = out.send(Outgoing::UpdateAvailable(release)).await;
            }
            Ok(None) => {}
            Err(e) => {
                if std::env::var_os("BITCRAFT_DEBUG").is_some() {
                    eprintln!("update check: {e}");
                }
            }
        }
        tokio::time::sleep(UPDATE_CHECK_INTERVAL).await;
    }
}

/// The latest GitHub release if it's newer than this build.
async fn newer_release() -> Result<Option<api::Release>, String> {
    let release = api::latest_release().await.map_err(|e| e.to_string())?;
    Ok(crate::core::version::is_newer(&release.tag_name, env!("CARGO_PKG_VERSION")).then_some(release))
}

/// Follows one character: the relay hub, fed with the regions the relay
/// mirrors (its `/health`). Every region is followed because placeables and
/// crafting stations stay in their region while the player travels.
async fn track(user: String, slayer: watch::Receiver<Picked>, out: async_channel::Sender<Outgoing>) {
    let emit = {
        let user = user.clone();
        move |event: NetEvent| {
            let _ = out.try_send(Outgoing::Event { user: user.clone(), event });
        }
    };
    let (hub, rx) = mpsc::unbounded_channel();
    let _hub_task = AbortOnDrop(tokio::spawn(relay_hub(user, rx, slayer, emit)));
    let mut regions: BTreeSet<i64> = BTreeSet::new();
    loop {
        let wait = match api::relay_regions().await {
            Ok(list) => {
                // Only added: a region missing from one /health answer
                // keeps its feed (and last rows).
                regions.extend(list);
                let _ = hub.send(HubCommand::Regions { all: regions.clone() });
                REGIONS_INTERVAL
            }
            Err(e) => {
                eprintln!("relay regions: {e}");
                REGIONS_RETRY
            }
        };
        tokio::time::sleep(wait).await;
    }
}

enum HubCommand {
    /// Regions to follow.
    Regions { all: BTreeSet<i64> },
}

/// One relay feed per region; merges their data. Lists are sent once every
/// followed region delivered its rows at least once (so a region still
/// loading never looks like missing crafts/plants), then on every change.
/// A region that's reconnecting keeps its last rows. Regions that refuse
/// for good (not mirrored) are ignored.
async fn relay_hub(
    user: String,
    mut commands: mpsc::UnboundedReceiver<HubCommand>,
    mut slayer_types: watch::Receiver<Picked>,
    emit: impl Fn(NetEvent),
) {
    let (tx, mut updates) = mpsc::unbounded_channel::<(i64, relay::RegionUpdate)>();
    // Slayer lookups for every feed: the picked kinds (from the manager)
    // and where the player is (from the player's region). Declared before
    // the feeds so it outlives them.
    let (interest, interest_rx) = watch::channel(Interest { picked: slayer_types.borrow_and_update().clone(), near: None });
    let mut slayer_types_open = true;
    let mut feeds: HashMap<i64, AbortOnDrop> = HashMap::new();
    let mut states: HashMap<i64, RelayState> = HashMap::new();
    let mut data: HashMap<i64, relay::RegionData> = HashMap::new();
    // Last value sent per event: each is only sent when it changes.
    let mut sent_state: Latch<RelayState> = Latch::default();
    // No player is what the model assumes at first: not sent.
    let mut sent_player: Latch<Option<RelayPlayer>> = Latch(Some(None));
    let mut sent_crafts: Latch<Vec<CraftInfo>> = Latch::default();
    let mut sent_passive: Latch<Vec<PassiveCraft>> = Latch::default();
    let mut sent_owned: Latch<OwnedPlaceables> = Latch::default();
    let mut sent_buffs: Latch<Vec<RawBuff>> = Latch::default();
    let mut sent_descs: Latch<HashMap<i64, FoodBuffDesc>> = Latch::default();
    let mut sent_xp: Latch<Vec<(i64, i64)>> = Latch::default();
    let mut sent_stamina: Latch<f64> = Latch::default();
    let mut sent_satiation: Latch<f64> = Latch::default();
    let mut sent_trades: Latch<Vec<TradeOffer>> = Latch::default();
    let mut sent_market: Latch<Vec<MarketCollect>> = Latch::default();
    let mut sent_dungeons: Latch<Vec<Dungeon>> = Latch::default();
    let mut sent_mates: Latch<Vec<String>> = Latch::default();
    let mut sent_fights: Latch<Vec<Fight>> = Latch::default();
    let mut sent_slayer: Latch<SlayerData> = Latch::default();
    let mut sent_dropoffs: Latch<Vec<Dropoff>> = Latch::default();
    let mut loaded = false;
    loop {
        let mut data_changed = false;
        tokio::select! {
            command = commands.recv() => match command {
                None => return,
                Some(HubCommand::Regions { all }) => {
                    feeds.retain(|r, _| all.contains(r));
                    states.retain(|r, _| all.contains(r));
                    data.retain(|r, _| all.contains(r));
                    for region in all {
                        if feeds.contains_key(&region) {
                            continue;
                        }
                        let tx = tx.clone();
                        let task = tokio::spawn(relay::run(user.clone(), region, interest_rx.clone(), move |update| {
                            let _ = tx.send((region, update));
                        }));
                        feeds.insert(region, AbortOnDrop(task));
                    }
                    data_changed = true;
                }
            },
            changed = slayer_types.changed(), if slayer_types_open => {
                if changed.is_err() {
                    slayer_types_open = false;
                    continue;
                }
                let picked = slayer_types.borrow_and_update().clone();
                interest.send_if_modified(|i| {
                    let changed = i.picked != picked;
                    i.picked = picked;
                    changed
                });
                continue;
            },
            Some((region, update)) = updates.recv() => {
                if !feeds.contains_key(&region) {
                    continue;
                }
                match update {
                    relay::RegionUpdate::State(state) => {
                        states.insert(region, state);
                    }
                    relay::RegionUpdate::Data(d) => {
                        data.insert(region, d);
                        data_changed = true;
                    }
                }
            },
        }

        if let Some(state) = sent_state.changed(overall_state(&feeds, &states)) {
            emit(NetEvent::Relay(state));
        }
        if !all_delivered(&feeds, &states, &data) {
            continue;
        }
        if data_changed || !loaded {
            // Crafting stations and placeables stay in their region (escaped
            // fish and drops: where they spawned).
            if let Some(list) = sent_crafts.changed(merge_by(&data, |d| &d.crafts, |c| c.id.as_str())) {
                emit(NetEvent::RelayCrafts(list));
            }
            if let Some(list) = sent_passive.changed(merge_by(&data, |d| &d.passive, |c| c.id.as_str())) {
                emit(NetEvent::RelayPassiveCrafts(list));
            }
            let owned = OwnedPlaceables {
                plants: merge_by(&data, |d| &d.owned.plants, |p| p.id.as_str()),
                placeables: merge_by(&data, |d| &d.owned.placeables, |p| p.id.as_str()),
                drops: merge_by(&data, |d| &d.owned.drops, |d| d.id.as_str()),
                escaped_fish: merge_by(&data, |d| &d.owned.escaped_fish, |f| f.id.as_str()),
            };
            if let Some(owned) = sent_owned.changed(owned) {
                emit(NetEvent::Placeables(owned));
            }
        }
        // The player's own rows (XP, stamina, buffs, stats, online status)
        // are in the region the player is in: the one that has
        // `player_state`. After traveling, the old region can still hold a
        // stale copy while it's reconnecting, so a live region wins.
        let player_region = data
            .iter()
            .filter(|(_, d)| d.signed_in.is_some())
            .max_by_key(|(r, _)| states.get(r) == Some(&RelayState::Live))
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
        if let Some(near) = player.and_then(|d| d.position).and_then(|p| p.overworld_tiles()).map(crate::core::slayer::round_near) {
            interest.send_if_modified(|i| {
                let changed = i.near != Some(near);
                i.near = Some(near);
                changed
            });
        }
        if let Some(info) = sent_player.changed(player_info) {
            emit(NetEvent::RelayPlayer(info));
        }
        if let Some(d) = player {
            if let Some(xp) = d.experience.clone().and_then(|xp| sent_xp.changed(xp)) {
                emit(NetEvent::Experience(xp));
            }
            if let Some(v) = d.stamina.and_then(|v| sent_stamina.changed(v)) {
                emit(NetEvent::Stamina(v));
            }
            if let Some(v) = d.satiation.and_then(|v| sent_satiation.changed(v)) {
                emit(NetEvent::Satiation(v));
            }
            if let Some(buffs) = sent_buffs.changed(d.buffs.clone()) {
                emit(NetEvent::RelayBuffs(buffs));
            }
        }
        // Sessions live in the region the players are in.
        if let Some(trades) = sent_trades.changed(merge_by(&data, |d| &d.trades, |t| t.id.as_str())) {
            emit(NetEvent::TradeOffers(trades));
        }
        // Filled orders sit in the market's region.
        let mut market: Vec<MarketCollect> = data.values().filter_map(|d| d.market.clone()).collect();
        market.sort_by_key(|m| m.region);
        if let Some(market) = sent_market.changed(market) {
            emit(NetEvent::MarketCollect(market));
        }
        // Dungeons stay in their region; a player near a region's edge
        // can be close to the next region's.
        if let Some(dungeons) = sent_dungeons.changed(merge_by(&data, |d| &d.dungeons, |d| d.id.as_str())) {
            emit(NetEvent::Dungeons(dungeons));
        }
        // Claim members live in the claim's region.
        if let Some(mates) = sent_mates.changed(merge_by(&data, |d| &d.claim_mates, |m| m.as_str())) {
            emit(NetEvent::ClaimMates(mates));
        }
        // Enemies stay in their region (the dungeon's).
        if let Some(fights) = sent_fights.changed(merge_by(&data, |d| &d.fights, |f| f.enemy.as_str())) {
            emit(NetEvent::Fights(fights));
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
            dens: merge_by(&data, |d| &d.slayer.dens, |d| d.id.as_str()),
            herds: merge_by(&data, |d| &d.slayer.herds, |h| h.id.as_str()),
            mobs: merge_by(&data, |d| &d.slayer.mobs, |m| m.id.as_str()),
            homes: homes.into_iter().collect(),
            region: player_region,
        };
        if let Some(slayer) = sent_slayer.changed(slayer) {
            emit(NetEvent::Slayer(slayer));
        }
        // Drop-off nodes stay in their region.
        if let Some(dropoffs) = sent_dropoffs.changed(merge_by(&data, |d| &d.dropoffs, |d| d.id.as_str())) {
            emit(NetEvent::Dropoffs(dropoffs));
        }
        let descs: HashMap<i64, FoodBuffDesc> = data.values().flat_map(|d| d.food_descs.clone()).collect();
        if let Some(descs) = Some(descs).filter(|d| !d.is_empty()).and_then(|d| sent_descs.changed(d)) {
            emit(NetEvent::FoodBuffDescs(descs));
        }
        if !loaded {
            emit(NetEvent::RelayLoaded);
            loaded = true;
        }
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
fn merge_by<T: Clone, K: Ord + ?Sized>(data: &HashMap<i64, relay::RegionData>, list: impl Fn(&relay::RegionData) -> &Vec<T>, key: impl Fn(&T) -> &K) -> Vec<T> {
    let mut merged: Vec<T> = data.values().flat_map(|d| list(d).iter().cloned()).collect();
    merged.sort_by(|a, b| key(a).cmp(key(b)));
    merged.dedup_by(|a, b| key(a) == key(b));
    merged
}

/// Worst of the followed regions, ignoring those that refuse for good:
/// any disconnected → Disconnected, all live → Live, else Connecting
/// (also "still loading" refusals).
fn overall_state(feeds: &HashMap<i64, AbortOnDrop>, states: &HashMap<i64, RelayState>) -> RelayState {
    if feeds.is_empty() {
        return RelayState::Off;
    }
    let relevant: Vec<Option<&RelayState>> = feeds
        .keys()
        .map(|r| states.get(r))
        .filter(|s| !matches!(s, Some(RelayState::Unavailable(reason)) if !relay::is_transient(reason)))
        .collect();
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
fn all_delivered(feeds: &HashMap<i64, AbortOnDrop>, states: &HashMap<i64, RelayState>, data: &HashMap<i64, relay::RegionData>) -> bool {
    !data.is_empty()
        && feeds.keys().all(|r| {
            data.contains_key(r) || matches!(states.get(r), Some(RelayState::Unavailable(reason)) if !relay::is_transient(reason))
        })
}

struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn latch_only_passes_changes() {
        let mut latch: Latch<Vec<i64>> = Latch::default();
        assert_eq!(latch.changed(vec![]), Some(vec![]));
        assert_eq!(latch.changed(vec![]), None);
        assert_eq!(latch.changed(vec![1]), Some(vec![1]));
        // Starting as "already sent": the same value isn't sent.
        let mut player: Latch<Option<i64>> = Latch(Some(None));
        assert_eq!(player.changed(None), None);
        assert_eq!(player.changed(Some(1)), Some(Some(1)));
    }

    #[test]
    fn merge_by_sorts_and_dedups_across_regions() {
        let region = |mates: &[&str]| relay::RegionData { claim_mates: mates.iter().map(|m| m.to_string()).collect(), ..Default::default() };
        let data = HashMap::from([(14, region(&["b", "a"])), (13, region(&["a", "c"]))]);
        assert_eq!(merge_by(&data, |d| &d.claim_mates, |m| m.as_str()), ["a", "b", "c"]);
    }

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
