//! Networking on a background Tokio runtime. The UI sends [`Command`]s and
//! receives [`Outgoing`] messages; per-character events carry the user id
//! (several characters are tracked at once; events for one that was
//! removed are dropped). Everything comes
//! from the relay (`relay.bitcraftsync.app`): websocket feeds per region
//! (`relay/`) and its HTTP API (`api.rs`: player search, region list).

pub mod api;
mod hub;
pub mod relay;
pub mod terrain;

use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

use self::hub::Hub;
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

#[derive(Clone, Debug, PartialEq)]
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

/// One character's region feeds: one per followed region, each run
/// until its region is dropped. What they send goes through the [`Hub`],
/// whose events go to `emit`; where the player is goes back to the feeds
/// (slayer lookups).
async fn relay_hub(
    user: String,
    mut commands: mpsc::UnboundedReceiver<HubCommand>,
    mut slayer_types: watch::Receiver<Picked>,
    emit: impl Fn(NetEvent),
) {
    let (tx, mut updates) = mpsc::unbounded_channel::<(i64, relay::RegionUpdate)>();
    // Slayer lookups for every feed: the picked kinds (from the manager)
    // and where the player is (from the hub). Declared before the feeds so
    // it outlives them.
    let (interest, interest_rx) = watch::channel(Interest { picked: slayer_types.borrow_and_update().clone(), near: None });
    let mut slayer_types_open = true;
    let mut feeds: HashMap<i64, AbortOnDrop> = HashMap::new();
    let mut hub = Hub::new();
    loop {
        let output = tokio::select! {
            command = commands.recv() => match command {
                None => return,
                Some(HubCommand::Regions { all }) => {
                    feeds.retain(|r, _| all.contains(r));
                    for &region in &all {
                        if feeds.contains_key(&region) {
                            continue;
                        }
                        let tx = tx.clone();
                        let task = tokio::spawn(relay::run(user.clone(), region, interest_rx.clone(), move |update| {
                            let _ = tx.send((region, update));
                        }));
                        feeds.insert(region, AbortOnDrop(task));
                    }
                    hub.set_regions(all)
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
            Some((region, update)) = updates.recv() => match update {
                relay::RegionUpdate::State(state) => hub.on_state(region, state),
                relay::RegionUpdate::Data(data) => hub.on_data(region, data),
            },
        };
        if let Some(near) = output.near {
            interest.send_if_modified(|i| {
                let changed = i.near != Some(near);
                i.near = Some(near);
                changed
            });
        }
        for event in output.events {
            emit(event);
        }
    }
}

struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}
