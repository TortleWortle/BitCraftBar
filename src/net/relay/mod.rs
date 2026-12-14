//! Everything about the character (XP, stamina, satiation, crafts, passive
//! crafts, plants, food, stats, health, position, online status, username,
//! …) from BitCraft's SpacetimeDB via the community read-only relay
//! `relay.bitcraftsync.app` (one port per region: 3000 + region). No
//! account/token needed. Protocol: SpacetimeDB v1 JSON
//! (`v1.json.spacetimedb`). See docs/relay.md.
//!
//! Layout: this file has the connection and the subscriptions; [`store`]
//! the rows a connection holds; [`tables`] what each table's columns are
//! (the only place column numbers appear); one file per feature with its
//! queries (the fixed set's and the lookups it needs) and the code that
//! reads its rows: [`player`], [`crafts`], [`placeables`], [`gather`],
//! [`prospecting`], [`dungeons`], [`combat`], [`market`], [`slayer`],
//! [`traderun`].

pub(super) mod combat;
pub(super) mod crafts;
pub(super) mod dungeons;
mod gather;
pub(super) mod market;
pub(super) mod placeables;
pub(super) mod player;
mod prospecting;
pub(super) mod slayer;
mod store;
mod tables;
pub(super) mod traderun;

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::time::{interval, timeout};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use self::store::Store;
use self::tables::{BuildingDesc, BuildingState};
use super::RelayState;
use crate::core::combat::Fight;
use crate::core::dungeon_run::DungeonRoom;
use crate::core::dungeons::Dungeon;
use crate::core::placeables::OwnedPlaceables;
use crate::core::prospecting::Prospect;
use crate::core::slayer::{Interest, SlayerData};
use crate::core::traderun::Dropoff;
use crate::core::types::{CraftInfo, FoodBuffDesc, Gather, MarketCollect, PassiveCraft, Position, RawBuff, TradeOffer};

const HOST: &str = "relay.bitcraftsync.app";
/// Each region is its own relay instance on port `PORT_BASE + region`.
const PORT_BASE: i64 = 3000;

/// Refused for another reason than "still loading" (e.g. region not mirrored).
const REFUSED_RETRY: Duration = Duration::from_secs(5 * 60);

/// `query_id` of the fixed per-character `SubscribeMulti`; lookups count
/// up from the next one.
const STABLE_QUERY: u32 = 1;

/// One region's connection for one character: its rows, its
/// subscriptions, and what the features remember between updates.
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
    /// Placeables: when each plant was seen switching to a growing stage
    /// (live only).
    growing_since: HashMap<String, f64>,
    growing_ids: HashSet<String>,
    /// Placeables (not crops): entity id → (stage's placeable id, when it
    /// was seen switching to it; None at a connection's first data).
    stage_seen: HashMap<String, (i64, Option<f64>)>,
    /// Gathering: last target seen alive (kept with health 0 once it's
    /// gone).
    last_gather: Option<Gather>,
    /// Prospecting: recent overworld positions (movement time, x, z in
    /// small tiles), oldest first: where the player stood at a ping.
    positions: VecDeque<(f64, f64, f64)>,
    /// Crafts: other players' crafts the character worked on: craft
    /// entity id → their last action on it ([`Feed::update_helped`]).
    helped: HashMap<String, f64>,
    /// Slayer: the picked monster kinds and where the player is (empty
    /// unless this character's slayer window is on; set by the hub).
    interest: Interest,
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
            interest: Interest::default(),
        }
    }

    /// The fixed set: everything filtered by the character, each feature's.
    /// Sent once per connection (`SubscribeMulti`), never changed.
    fn stable_queries(&self) -> Vec<String> {
        let u = &self.user;
        [
            crafts::queries(u),
            placeables::queries(u),
            player::queries(u),
            prospecting::queries(u),
            gather::queries(u),
            market::queries(u),
            dungeons::queries(u),
            combat::queries(u),
            traderun::queries(u),
        ]
        .concat()
    }

    /// Lookups the current rows need (rows a join can't reach), each
    /// feature's. Only what's referenced right now, so the set never grows.
    fn wanted_lookups(&self) -> BTreeSet<String> {
        let mut q = BTreeSet::new();
        // Building names (crafting stations, dungeons).
        for id in self.store.all::<BuildingState>().filter_map(|b| b.desc) {
            q.insert(format!("SELECT * FROM building_desc WHERE id = {id}"));
        }
        self.crafts_lookups(&mut q);
        self.placeables_lookups(&mut q);
        self.gather_lookups(&mut q);
        self.market_lookups(&mut q);
        self.dungeons_lookups(&mut q);
        self.combat_lookups(&mut q);
        self.slayer_lookups(&mut q);
        self.traderun_lookups(&mut q);
        q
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

    /// A building's name: `building_state` → `building_desc`.
    fn building_name(&self, building: &str) -> Option<String> {
        self.store.by_num::<BuildingDesc>(self.store.by_id::<BuildingState>(building)?.desc?)?.name
    }

    /// Everything this region has for the character, after an update.
    /// `first`: the connection's first data (nothing was seen changing).
    fn region_data(&mut self, region: i64, first: bool) -> RegionData {
        RegionData {
            crafts: self.crafts(),
            passive: self.passive_crafts(),
            owned: self.owned(first),
            buffs: self.buffs(),
            food_descs: self.food_descs(),
            signed_in: self.signed_in(),
            stats: self.stats(),
            health: self.health(),
            position: self.position(),
            dungeon: self.dungeon_room(),
            claim_mates: self.claim_mates(),
            experience: self.experience(),
            stamina: self.stamina(),
            satiation: self.satiation(),
            username: self.username(),
            gather: self.gather(),
            prospect: self.prospect(),
            trades: self.trade_offers(),
            market: self.market(region),
            dungeons: self.dungeons(region),
            fights: self.fights(),
            slayer: self.slayer(region),
            shipments: self.shipments(),
            mount: self.mount(),
            dropoffs: self.dropoffs(region),
        }
    }
}

/// Everything one region's database has for the character, after an update.
#[derive(Default)]
pub struct RegionData {
    pub crafts: Vec<CraftInfo>,
    pub passive: Vec<PassiveCraft>,
    /// Crops, trees, traps, drops, escaped fish, … (`placeable_state`).
    pub owned: OwnedPlaceables,
    /// Player's started buffs (meaningful in the player's region only).
    pub buffs: Vec<RawBuff>,
    pub food_descs: HashMap<i64, FoodBuffDesc>,
    /// Character rows; Some only in the region the player is in.
    pub signed_in: Option<bool>,
    pub stats: Option<Vec<f64>>,
    pub health: Option<f64>,
    pub position: Option<Position>,
    /// The dungeon room the player is in (None outside, or not the
    /// player's region).
    pub dungeon: Option<DungeonRoom>,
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
    pub dungeons: Vec<Dungeon>,
    /// Enemies with contribution rows (DPS meter).
    pub fights: Vec<Fight>,
    /// Picked monster kinds' dens and live mobs (slayer window).
    pub slayer: SlayerData,
    /// Shipments the character carries (cargo ids; their inventories
    /// show up in every region, the player's region's is used).
    pub shipments: Vec<i64>,
    /// How the character moves (mount or on foot); None while the mount's
    /// catalog rows are being looked up.
    pub mount: Option<crate::core::route::Mover>,
    /// This region's traderun drop-off nodes.
    pub dropoffs: Vec<Dropoff>,
}

/// Every followed region's last rows, as merge rules see them (the hub
/// builds it after every change).
pub struct Regions<'a> {
    data: &'a HashMap<i64, RegionData>,
    player: Option<i64>,
}

impl<'a> Regions<'a> {
    /// `player`: the player region, if any region has the player's rows.
    pub(super) fn new(data: &'a HashMap<i64, RegionData>, player: Option<i64>) -> Self {
        Regions { data, player }
    }

    pub fn iter(&self) -> impl Iterator<Item = &'a RegionData> + use<'a> {
        self.data.values()
    }

    /// The player region and its rows.
    pub fn player(&self) -> Option<(i64, &'a RegionData)> {
        let region = self.player?;
        Some((region, self.data.get(&region)?))
    }

    /// One list from every region's `list`, sorted and deduplicated by
    /// `key` (a reconnecting region can still hold a copy of a row that
    /// moved).
    pub fn merge_by<T: Clone, K: Ord + ?Sized>(&self, list: impl Fn(&RegionData) -> &Vec<T>, key: impl Fn(&T) -> &K) -> Vec<T> {
        let mut merged: Vec<T> = self.iter().flat_map(|d| list(d).iter().cloned()).collect();
        merged.sort_by(|a, b| key(a).cmp(key(b)));
        merged.dedup_by(|a, b| key(a) == key(b));
        merged
    }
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
/// `interest`: what the slayer window wants looked up (changes live).
pub async fn run(user: String, region: i64, mut interest: tokio::sync::watch::Receiver<Interest>, emit: impl Fn(RegionUpdate)) {
    let mut feed = Feed::new(user);
    let mut backoff = Duration::from_secs(1);
    loop {
        emit(RegionUpdate::State(RelayState::Connecting));
        let wait = match session(&mut feed, region, &mut interest, &emit, &mut backoff).await {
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
    interest: &mut tokio::sync::watch::Receiver<Interest>,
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
    feed.interest = interest.borrow_and_update().clone();
    // The hub (the sender) outlives its feeds; if it's gone anyway, stop
    // waiting on it rather than spin.
    let mut interest_open = true;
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
                emit(RegionUpdate::Data(feed.region_data(region, first_data)));
                first_data = false;
            },
            changed = interest.changed(), if interest_open => {
                if changed.is_err() {
                    interest_open = false;
                    continue;
                }
                feed.interest = interest.borrow_and_update().clone();
                for m in feed.sync_lookups() {
                    if sink.send(m).await.is_err() {
                        return Ok(());
                    }
                }
                // Lookups dropped (or nothing new to wait for): the data
                // changes now.
                if !feed.stable_pending && feed.pending.is_empty() {
                    emit(RegionUpdate::Data(feed.region_data(region, first_data)));
                    first_data = false;
                }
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
pub(super) fn changes(kind: &str, body: &Value) -> Vec<Value> {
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
pub(super) mod testing {
    use serde_json::{Value, json};
    use tokio_tungstenite::tungstenite::Message;

    /// A `TransactionUpdate` table update for `table`.
    pub fn update(table: &str, deletes: &[&str], inserts: &[&str]) -> Value {
        json!({"table_name": table, "updates": [{"deletes": deletes, "inserts": inserts}]})
    }

    /// Lookup messages as "+query" (subscribe) / "-id" (unsubscribe).
    pub fn sent(messages: Vec<Message>) -> Vec<String> {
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
}
