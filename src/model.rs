//! One tracked character: wires its network events into the trackers and
//! status rules (port of the Swift `AppModel`). No GPUI here: `AppState`
//! keeps one per character, drives them and drains their outputs (commands
//! for the network, notifications, sounds).

use std::collections::HashMap;

use crate::core::drops::{DropAlert, DropKind, DropTracker};
use crate::core::dungeon_run::{self, DungeonRun};
use crate::core::dungeons::{self, Dungeon, NearbyDungeons};
use crate::core::placeables::{self, Category, PlaceableTracker};
use crate::core::prospecting::{self, Heading, Prospect};
use crate::core::status::{HealthStatus, StatusMonitor};
use crate::core::trackers::{
    ActivityCheck, Craft, CraftTracker, ExperienceTracker, PassiveCraftTracker, PlantTracker, SatiationTracker,
    StaminaTracker,
};
use crate::core::types::{
    EscapedFish, FoodBuffDesc, FoodState, Gather, Position, Rarity, RawBuff, duration_string, now,
};
use crate::settings::Settings;
use crate::sound::Sound;
use crate::net::{Command, NetEvent, RelayPlayer, RelayState};

pub const LOADING_TIMEOUT: f64 = 20.0;
pub const ALERT_COOLDOWN: f64 = 5.0 * 60.0;
const PLAYER_SOURCE: &str = "Player";
const CONNECTION_SOURCE: &str = "Connection";
const FOOD_SOURCE: &str = "Food";

/// Craft progress counts as the player's when they gained XP in the
/// recipe's skill this close to it (either may arrive first).
const OWN_PROGRESS_WINDOW: f64 = 5.0;

/// Stamina fraction above which "idle" plays the idle sound.
pub const IDLE_SOUND_STAMINA: f64 = 0.9;
/// A used-up gather target only alerts above this stamina: lower, the
/// player stops to regenerate anyway and the idle / rest alerts cover it.
pub const GATHER_ALERT_STAMINA: f64 = 0.2;
/// After a "resource depleted" alert, the went-idle alert that usually
/// follows is skipped (same news twice).
const GATHER_ALERT_QUIETS_IDLE: f64 = 60.0;

/// One thing to tell the user about a character: a desktop notification,
/// a sound, or both. Whether each goes out is decided in one place,
/// [`AlertKind::allowed`] (then the character's Mute for the sound).
#[derive(Clone, Debug, PartialEq)]
pub struct Alert {
    /// (title "<name>: <event>", body); None: a sound only.
    pub notification: Option<(String, String)>,
    pub sound: Option<Sound>,
    pub kind: AlertKind,
}

/// Which setting switches an alert.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AlertKind {
    /// Always shown; its sound has its own checkbox (`SoundSettings`).
    #[default]
    Always,
    /// A fish escaped from an ocean school (user request): shown, with
    /// its sound, only when alerts for the rarity it awards are on
    /// (`Settings::escaped_fish`); None = reward not known.
    EscapedFish(Option<Rarity>),
    /// A drop (geode, tree stash, …) appeared, or an animal lure expired
    /// (user request): shown, with its sound, when that kind's alert is
    /// on (`Settings::drops`).
    Drop(DropKind),
    /// A nearby dungeon respawned (dungeon id): its sound plays with it,
    /// and several characters near the same dungeon show it once.
    DungeonRespawned(String),
    /// Something in a floating window section finished or is ready
    /// (craft, passive craft, plants, trees, traps, …): shown, with its
    /// sound, when that section's notifications are on
    /// (`Settings::notifies`; the speaker on its card).
    Section(Category),
    /// A traderun contract is ending / expired: shown when
    /// `Settings::traderun_alerts` is on.
    Traderun,
}

impl AlertKind {
    /// (show the notification, play the sound) for these settings, before
    /// the character's Mute. A sound goes with its notification: an alert
    /// switched off is silent too.
    pub fn allowed(&self, settings: &Settings, sound: Option<Sound>) -> (bool, bool) {
        let on = match self {
            AlertKind::Always | AlertKind::DungeonRespawned(_) => true,
            AlertKind::EscapedFish(reward) => settings.escaped_fish.enabled(*reward),
            AlertKind::Drop(kind) => settings.drops.enabled(*kind),
            AlertKind::Section(section) => settings.notifies(*section),
            AlertKind::Traderun => settings.traderun_alerts,
        };
        let sound_on = match (self, sound) {
            (_, None) => false,
            (AlertKind::Drop(kind), Some(_)) => settings.drops.sounds(*kind),
            (_, Some(s)) => settings.sounds.enabled(s),
        };
        (on, on && sound_on)
    }
}

pub struct Model {
    /// Entity id (what the relay queries use).
    pub user_id: String,
    /// Display name; from the settings, then the relay.
    pub username: Option<String>,
    pub monitor: StatusMonitor,
    pub experience: ExperienceTracker,
    pub stamina: StaminaTracker,
    pub satiation: SatiationTracker,
    pub crafts: CraftTracker,
    pub plants: PlantTracker,
    pub passive: PassiveCraftTracker,
    /// Placeables other than crops: trees, animals, traps, sifters, …
    pub placeables: PlaceableTracker,
    /// Food buffs from the relay; None until the relay delivered them (no
    /// "Food" report then).
    pub food: Option<FoodState>,
    /// Started buffs, turned into `food` with the food buff types.
    buffs: Option<Vec<RawBuff>>,
    food_descs: HashMap<i64, FoodBuffDesc>,
    /// The resource last hit (tree, ore, fish school, …).
    pub gather: Option<Gather>,
    /// The current prospecting search (relay `prospecting_state`).
    pub prospect: Option<Prospect>,
    /// Direction the player last moved (prospecting window's arrow).
    pub heading: Heading,
    /// Last prospecting ping whose position was known (fills in for one
    /// that isn't, same step: `prospecting::keep_located`).
    located_ping: Option<Prospect>,
    /// Prospecting sound cues ("right spot", "found").
    prospect_cues: prospecting::Cues,
    /// Other players in the T7 boss room that alert (setting; set by
    /// `AppState`).
    pub boss_room_players: u32,
    /// Threat alert at this percent of the top threat (setting; set by
    /// `AppState`).
    pub threat_alert_percent: u32,
    threat_cue: crate::core::combat::ThreatCue,
    /// Times searches from step 0 to the prize (setting `prospect_timer`).
    pub prospect_timer: prospecting::Stopwatch,
    /// Gather target whose death was handled (alerted or skipped).
    gather_dead_handled: Option<String>,
    gather_alert_at: Option<f64>,
    /// Trade sessions already seen (alerted, or open at the first list).
    seen_trades: Option<std::collections::HashSet<String>>,
    /// Fish that escaped from an ocean fish school, out right now.
    pub escaped_fish: Vec<EscapedFish>,
    /// Escaped fish already seen (alerted, or out at the first list).
    seen_fish: Option<std::collections::HashSet<String>>,
    /// Geodes, tree stashes, animal lures, … (alerts).
    drops: DropTracker,
    /// Dungeon entrances (every mirrored region), which are wanted (range,
    /// tiers; set by `AppState` from the settings) and respawn alerts.
    pub dungeons: NearbyDungeons,
    /// Last position in the overworld (small hex tiles): inside a dungeon
    /// or building the position is the interior's, so the entrance's
    /// surroundings stay "nearby".
    overworld: Option<(f64, f64)>,
    /// Filled market orders to collect, per region (money bag icon).
    pub market: Vec<crate::core::types::MarketCollect>,
    /// The dungeon room the character is in (relay
    /// `combat_dimension_state`; the DPS meter window opens): who's where,
    /// mobs left, the boss mechanic's countdown, and their alerts.
    pub dungeon: DungeonRun,
    /// Players sharing a claim with the character (DPS meter filter).
    pub claim_mates: std::collections::HashSet<String>,
    /// DPS meter: the fight shown and every player's damage in it.
    pub dps: crate::core::combat::DpsMeter,
    /// Slayer window: the picked monster kinds' dens and live mobs (only
    /// for the character the window follows).
    pub slayer: crate::core::slayer::SlayerData,
    /// Traderun: shipments carried (cargo ids), every drop-off node, and
    /// the contract ending / expired alerts.
    shipments: Vec<i64>,
    pub dropoffs: Vec<crate::core::traderun::Dropoff>,
    contract_cue: crate::core::traderun::ContractCue,
    stop_cue: crate::core::traderun::StopCue,
    /// How the character moves (route planning); None while looking up.
    pub mount: Option<crate::core::route::Mover>,
    /// The region the player is in.
    pub region: Option<i64>,
    near_cue: crate::core::traderun::NearCue,
    /// Another app (or this one) is in front, not the game (set by
    /// `main::watch_game_focus`).
    pub game_away: bool,
    /// Relay only (`health_state`, max = stats value 0).
    pub health: Option<f64>,
    pub max_health: Option<f64>,
    was_idle_full: bool,
    /// Relay position and when it last changed ("Active" while moving).
    position: Option<Position>,
    pub moved_at: Option<f64>,
    /// Activity went idle straight from "Active" (moving): no idle alerts.
    idle_after_moving: bool,
    activity: ActivityCheck,

    pub relay_state: RelayState,
    pub now: f64,
    pub is_loading: bool,
    pub is_offline: bool,

    loading_started_at: f64,
    /// Every relay region delivered its rows.
    relay_loaded: bool,
    /// The player's relay rows (`player_state`, `character_stats_state`, …).
    relay_player: Option<RelayPlayer>,
    last_alert_at: HashMap<String, f64>,

    commands: Vec<Command>,
    /// Notifications and sounds for `AppState::flush` (none while
    /// loading, see [`Self::emit`]).
    alerts: Vec<Alert>,
}

impl Model {
    pub fn new(user_id: String, username: Option<String>) -> Self {
        let now = now();
        let mut model = Self {
            user_id,
            username,
            monitor: StatusMonitor::default(),
            experience: ExperienceTracker::default(),
            stamina: StaminaTracker::default(),
            satiation: SatiationTracker::default(),
            crafts: CraftTracker::default(),
            plants: PlantTracker::default(),
            passive: PassiveCraftTracker::default(),
            placeables: PlaceableTracker::default(),
            food: None,
            buffs: None,
            food_descs: HashMap::new(),
            gather: None,
            prospect: None,
            heading: Heading::default(),
            located_ping: None,
            prospect_cues: prospecting::Cues::default(),
            boss_room_players: dungeon_run::DEFAULT_BOSS_ROOM_PLAYERS,
            threat_alert_percent: crate::core::combat::DEFAULT_THREAT_ALERT_PERCENT,
            threat_cue: Default::default(),
            prospect_timer: prospecting::Stopwatch::default(),
            gather_dead_handled: None,
            gather_alert_at: None,
            seen_trades: None,
            escaped_fish: Vec::new(),
            seen_fish: None,
            drops: DropTracker::default(),
            dungeons: NearbyDungeons::default(),
            overworld: None,
            market: Vec::new(),
            dps: Default::default(),
            slayer: Default::default(),
            shipments: Vec::new(),
            dropoffs: Vec::new(),
            contract_cue: Default::default(),
            stop_cue: Default::default(),
            mount: None,
            region: None,
            near_cue: Default::default(),
            game_away: false,
            claim_mates: Default::default(),
            dungeon: DungeonRun::default(),
            health: None,
            max_health: None,
            was_idle_full: false,
            position: None,
            moved_at: None,
            idle_after_moving: false,
            activity: ActivityCheck::default(),
            relay_state: RelayState::Off,
            now,
            is_loading: true,
            is_offline: false,
            loading_started_at: now,
            relay_loaded: false,
            relay_player: None,
            last_alert_at: HashMap::new(),
            commands: Vec::new(),
            alerts: Vec::new(),
        };
        model.commands.push(Command::Track(model.user_id.clone()));
        model.evaluate();
        model
    }

    pub fn take_commands(&mut self) -> Vec<Command> {
        std::mem::take(&mut self.commands)
    }

    /// Alerts since the last call (shown / played by `AppState::flush` as
    /// the settings allow).
    pub fn take_alerts(&mut self) -> Vec<Alert> {
        std::mem::take(&mut self.alerts)
    }

    pub fn active_craft(&self) -> Option<Craft> {
        self.crafts.active(self.now)
    }

    /// Someone else can work on the player's craft (user report: a thread
    /// craft showed as the current activity while chopping a tree). Its
    /// progress is the player's only if they gained XP in the recipe's
    /// skill within 5s of it; checked after crafts and after XP updates.
    fn attribute_crafts(&mut self) {
        for (id, skill, at) in self.crafts.unattributed() {
            let own = match skill {
                Some(s) => self.experience.last_gain_in(s).is_some_and(|g| (g - at).abs() <= OWN_PROGRESS_WINDOW),
                // Recipe without XP: can't tell, count it.
                None => true,
            };
            if own {
                self.crafts.mark_worked(&id);
            }
        }
    }

    /// The resource being gathered: hit in the last 30s, online, and more
    /// recent than the last craft progress (whichever the player did last
    /// is what the floating window shows).
    pub fn active_gather(&self) -> Option<&Gather> {
        let gather = self.gather.as_ref().filter(|g| !self.is_offline && g.is_active(self.now) && g.bar(self.now).is_some())?;
        let craft_at = self.crafts.last_worked.as_ref().and_then(|c| c.worked_at);
        craft_at.is_none_or(|t| gather.last_hit_at >= t).then_some(gather)
    }

    /// The current search while it has steps left and was pinged in the
    /// last 15 min, online (the prospecting window).
    pub fn prospecting(&self) -> Option<&Prospect> {
        self.prospect.as_ref().filter(|p| !self.is_offline && p.is_active(self.now))
    }

    /// The prospecting search, while it's the latest thing the player did
    /// (pinged after the last gather hit and the last craft progress),
    /// still has steps left and was pinged in the last 15 min. Online only.
    pub fn active_prospect(&self) -> Option<&Prospect> {
        let p = self.prospecting()?;
        let gather_at = self.gather.as_ref().map(|g| g.last_hit_at);
        let craft_at = self.crafts.last_worked.as_ref().and_then(|c| c.worked_at);
        [gather_at, craft_at].into_iter().flatten().all(|t| p.pinged_at >= t).then_some(p)
    }

    /// Traderun contracts: the shipments carried, soonest ending first
    /// (whatever the online status: the contract runs offline too).
    pub fn contracts(&self) -> Vec<crate::core::traderun::Contract> {
        crate::core::traderun::Contract::carried(&self.shipments, self.buffs.as_deref().unwrap_or(&[]))
    }

    /// The contract the traderun window and the minimap follow, while
    /// online.
    pub fn traderun(&self) -> Option<crate::core::traderun::Contract> {
        self.contracts().into_iter().next().filter(|_| !self.is_offline)
    }

    /// "Contract ending" / "Contract expired" (user request with the
    /// tracker; setting `traderun_alerts`).
    fn check_contracts(&mut self) {
        use crate::core::traderun::Cue;
        let contracts = self.contracts();
        for (c, cue) in self.contract_cue.update(&contracts, self.now) {
            let (title, body) = match cue {
                Cue::Ending => (
                    "Contract ending",
                    format!(
                        "{} shipment: {} left to deliver it at {}",
                        c.route.from,
                        duration_string(c.left(self.now).unwrap_or(0.0)),
                        c.route.to
                    ),
                ),
                Cue::Expired => ("Contract expired", format!("{} shipment: the contract ran out", c.route.from)),
            };
            self.alert(title, body, AlertKind::Traderun, None);
        }
        // Optional sounds: very close to the drop-off; stopped walking
        // with the shipment (not at the drop-off).
        let carrying = self.traderun();
        let distance = carrying.zip(self.overworld).and_then(|(c, here)| {
            c.nearest(&self.dropoffs, here).map(|d| (d.at.0 - here.0).hypot(d.at.1 - here.1))
        });
        if self.near_cue.update(distance) {
            self.sound(Sound::TraderunNear);
        }
        let at_dropoff = distance.is_some_and(|d| d <= crate::core::traderun::AT_DROPOFF);
        let after = if self.game_away {
            crate::core::traderun::STOPPED_AFTER_AWAY
        } else {
            crate::core::traderun::STOPPED_AFTER
        };
        if self.stop_cue.update(carrying.is_some(), self.moved_at, at_dropoff, after, self.now) {
            self.sound(Sound::TraderunStopped);
        }
    }

    /// Last overworld position in small tiles.
    pub fn overworld_tiles(&self) -> Option<(f64, f64)> {
        self.overworld
    }

    /// Which crafts' claims the badges' hover text names (see
    /// `badges::Claims`).
    pub fn claims(&self) -> crate::core::badges::Claims {
        let active = self.crafts.crafts.values().map(|c| &c.site);
        let passive = self.passive.crafts.iter().map(|c| &c.site);
        crate::core::badges::Claims::new(active.chain(passive), self.overworld)
    }

    /// Display name, or the entity id until it's known.
    pub fn name(&self) -> String {
        self.username.clone().unwrap_or_else(|| format!("Character {}", self.user_id))
    }

    /// Every alert goes through here: never while loading (the first
    /// data isn't news).
    fn emit(&mut self, alert: Alert) {
        if !self.is_loading {
            self.alerts.push(alert);
        }
    }

    /// Notification titled "<name>: <title>" (several characters), with
    /// its sound if any.
    fn alert(&mut self, title: &str, body: String, kind: AlertKind, sound: Option<Sound>) {
        let title = format!("{}: {title}", self.name());
        self.emit(Alert { notification: Some((title, body)), sound, kind });
    }

    /// A sound without a notification (idle, prospecting cues, …).
    fn sound(&mut self, sound: Sound) {
        self.emit(Alert { notification: None, sound: Some(sound), kind: AlertKind::Always });
    }

    /// Events for another character are ignored.
    pub fn handle(&mut self, user: &str, event: NetEvent) {
        if user != self.user_id {
            return;
        }
        let now = now();
        self.now = now;
        match event {
            NetEvent::Experience(stacks) => {
                self.experience.handle(&stacks, now);
                self.attribute_crafts();
            }
            NetEvent::Stamina(v) => self.stamina.handle(v, now),
            NetEvent::Satiation(v) => self.satiation.satiation = Some(v),
            NetEvent::RelayCrafts(list) => {
                // The relay pushes progress live: record it as progress
                // (sets "last progressed") before merging the list.
                for craft in &list {
                    self.crafts.handle_progress(&craft.id, craft.progress, now);
                }
                self.crafts.update(&list);
                self.attribute_crafts();
            }
            NetEvent::RelayPlayer(player) => {
                if let Some(values) = player.as_ref().and_then(|p| p.stats.as_ref()) {
                    self.apply_stats(values);
                }
                self.health = player.as_ref().and_then(|p| p.health);
                let room = player.as_ref().filter(|p| p.signed_in).and_then(|p| p.dungeon);
                let news = self.dungeon.update(room, self.boss_room_players as usize, now);
                // T7: people heading into the boss room (user request).
                if let Some((others, total)) = news.boss_room {
                    let pct = others as f64 / total as f64 * 100.0;
                    let who = if others == 1 { "1 player is".to_string() } else { format!("{others} players are") };
                    let body = format!("{who} in the boss room ({pct:.0}% of {total})");
                    self.alert("Boss room", body, AlertKind::Always, Some(Sound::BossRoom));
                }
                if news.weakness {
                    self.sound(Sound::BossWeakness);
                }
                self.gather = player.as_ref().and_then(|p| p.gather.clone());
                self.prospect = player.as_ref().and_then(|p| p.prospect.clone());
                self.shipments = player.as_ref().map(|p| p.shipments.clone()).unwrap_or_default();
                self.mount = player.as_ref().and_then(|p| p.mount.clone());
                self.region = player.as_ref().map(|p| p.region);
                if let Some(p) = self.prospect.as_mut() {
                    prospecting::keep_located(p, &mut self.located_ping);
                }
                if let Some(position) = player.as_ref().and_then(|p| p.position) {
                    self.update_position(position, now);
                }
                // Saved to the settings by `AppState`.
                if let Some(name) = player.as_ref().and_then(|p| p.username.clone()) {
                    self.username = Some(name);
                }
                self.relay_player = player;
                // Prospecting sound cues (after the position update).
                // The raw row: `prospecting()` hides a finished search, and
                // finishing it is a "found" too.
                let searching = self.prospect.clone().filter(|_| !self.is_offline);
                self.prospect_timer.update(self.prospect.as_ref(), now);
                match self.prospect_cues.update(searching.as_ref(), self.overworld) {
                    Some(prospecting::Cue::Spot) => self.sound(Sound::ProspectSpot),
                    Some(prospecting::Cue::Found) => self.sound(Sound::ProspectFound),
                    None => {}
                }
            }
            NetEvent::Placeables(owned) => {
                self.plants.update(&owned.plants, now);
                self.placeables.update(owned.placeables, now);
                self.handle_escaped_fish(owned.escaped_fish);
                let alerts = self.drops.update(&owned.drops, now);
                self.notify_drops(alerts);
            }
            NetEvent::RelayPassiveCrafts(crafts) => self.passive.update(crafts, now),
            NetEvent::Relay(state) => self.relay_state = state,
            NetEvent::RelayLoaded => self.relay_loaded = true,
            NetEvent::TradeOffers(offers) => self.handle_trades(offers),
            NetEvent::MarketCollect(market) => self.market = market,
            NetEvent::Dungeons(list) => self.handle_dungeons(list),
            NetEvent::ClaimMates(mates) => self.claim_mates = mates.into_iter().collect(),
            NetEvent::Fights(fights) => {
                // Same enemy type in one dungeon room = one group.
                let room = self.position.filter(|_| self.dungeon.in_dungeon()).map(|p| p.dimension);
                self.dps.update(&self.user_id, &fights, room, now);
                // Threat sound (user request; dungeon rooms only, like
                // the cast bar's threat bar).
                let standing = room.and_then(|_| self.dps.segment()?.threat(&self.user_id));
                if self.threat_cue.update(standing.as_ref(), self.threat_alert_percent as f64 / 100.0) {
                    self.sound(Sound::Threat);
                }
            }
            NetEvent::Slayer(data) => self.slayer = data,
            NetEvent::Dropoffs(list) => self.dropoffs = list,
            NetEvent::RelayBuffs(buffs) => {
                self.buffs = Some(buffs);
                self.update_food();
            }
            NetEvent::FoodBuffDescs(descs) => {
                self.food_descs = descs;
                self.update_food();
            }
        }
        self.check_contracts();
        self.collect_notifications();
        self.update_loading();
        self.evaluate();
    }

    /// Every second: time-based rules, loading timeout, passive end times.
    pub fn tick(&mut self) {
        self.now = now();
        self.stamina.tick(self.now);
        self.passive.tick(self.now);
        self.plants.tick(self.now);
        self.placeables.tick(self.now);
        let lures = self.drops.tick(self.now);
        self.notify_drops(lures);
        self.check_dungeons_due();
        self.check_contracts();
        self.collect_notifications();
        self.update_loading();
        self.evaluate();
    }

    /// Food from the last buffs; unknown (None) until buffs and the food
    /// buff types are both known (no types → everything looks like "No food").
    fn update_food(&mut self) {
        let descs = &self.food_descs;
        self.food = self.buffs.as_ref().filter(|_| !descs.is_empty()).map(|b| FoodState::from_raw(b, descs));
    }

    /// Food: healthy while a food regen buff runs, alert "No food" when it
    /// ran out (also a notification, via the alert transition).
    fn report_food(&mut self) {
        let Some(food) = &self.food else { return };
        match food.regen_ends_at(self.now) {
            Some(end) => {
                let left = crate::ui::duration_string(end - self.now);
                self.monitor.report(FOOD_SOURCE, HealthStatus::Healthy, format!("{left} left"));
            }
            None => self.monitor.report(FOOD_SOURCE, HealthStatus::Alert, "No food"),
        }
    }

    fn apply_stats(&mut self, values: &[f64]) {
        if values.is_empty() {
            return;
        }
        self.stamina.set_reported_max(values.get(1).copied(), self.now);
        self.satiation.set_reported_max(values.get(19).copied());
        self.max_health = values.first().copied().filter(|v| *v > 0.0);
    }

    fn update_loading(&mut self) {
        if !self.is_loading {
            return;
        }
        if self.relay_loaded || self.now - self.loading_started_at >= LOADING_TIMEOUT {
            self.is_loading = false;
            self.evaluate();
            // Startup states aren't news.
            self.monitor.take_changes();
        }
    }

    fn evaluate(&mut self) {
        // The game's own `signed_in` (relay); unknown counts as online.
        self.is_offline = self.relay_player.as_ref().is_some_and(|p| !p.signed_in);
        if self.is_offline {
            // Cleared: coming back online is a first report → no notification.
            self.monitor.clear(ActivityCheck::SOURCE);
            self.monitor.clear(SatiationTracker::SOURCE);
            self.monitor.clear(FOOD_SOURCE);
            self.monitor.report(PLAYER_SOURCE, HealthStatus::Alert, "Player offline");
        } else {
            self.monitor.report(PLAYER_SOURCE, HealthStatus::Healthy, "Online");
            self.activity.evaluate(&self.experience, &self.stamina, self.crafts.last_worked.as_ref(), self.moved_at, &mut self.monitor, self.now);
            self.satiation.report_current(&mut self.monitor);
            self.report_food();
        }
        // The relay is the only source: an outage means stale data.
        let (status, message) = match self.relay_state {
            RelayState::Live => (HealthStatus::Healthy, "Connected"),
            RelayState::Off | RelayState::Connecting => (HealthStatus::Warning, "Connecting…"),
            RelayState::Disconnected => (HealthStatus::Alert, "Disconnected"),
            RelayState::Unavailable(_) => (HealthStatus::Alert, "Relay unavailable"),
        };
        self.monitor.report(CONNECTION_SOURCE, status, message);
        self.collect_alert_notifications();
        self.check_idle_full();
    }

    /// Relay position; a change = moved ("Active").
    fn update_position(&mut self, position: Position, now: f64) {
        if self.position.is_some_and(|p| p != position) {
            self.moved_at = Some(now);
        }
        if let Some(tiles) = position.overworld_tiles() {
            self.overworld = Some(tiles);
            self.heading.update(tiles);
        }
        self.position = Some(position);
    }

    /// Idle (orange idle message) with stamina above 90%: once per time it
    /// becomes true (resets when working again or stamina drops).
    fn check_idle_full(&mut self) {
        let idle = self.monitor.get(ActivityCheck::SOURCE).is_some_and(|r| ActivityCheck::is_idle(&r.message));
        let full = self.stamina.fraction().is_some_and(|f| f > IDLE_SOUND_STAMINA);
        let now_idle_full = idle && full && !self.is_offline && !self.is_loading;
        if now_idle_full && !self.was_idle_full && !self.idle_after_moving {
            self.sound(Sound::IdleFull);
        }
        self.was_idle_full = now_idle_full;
    }

    /// A source turning red from a known non-red state, or the activity
    /// going idle (orange) from a known non-idle state; 5 min cooldown.
    fn collect_alert_notifications(&mut self) {
        let changes = self.monitor.take_changes();
        if self.is_loading {
            return;
        }
        for (previous, report) in changes {
            let Some(previous) = previous else { continue };
            // Idle right after moving: the player stopped the action by
            // walking away (user request: not alert-worthy). Stays quiet
            // until the activity is something other than idle again.
            if report.source == ActivityCheck::SOURCE {
                if ActivityCheck::is_idle(&report.message) {
                    if previous.message == ActivityCheck::ACTIVE {
                        self.idle_after_moving = true;
                    }
                } else {
                    self.idle_after_moving = false;
                }
            }
            let turned_red = report.status == HealthStatus::Alert && previous.status != HealthStatus::Alert;
            let went_idle = report.source == ActivityCheck::SOURCE
                && ActivityCheck::is_idle(&report.message)
                && !ActivityCheck::is_idle(&previous.message)
                && !self.idle_after_moving
                && self.gather_alert_at.is_none_or(|t| self.now - t > GATHER_ALERT_QUIETS_IDLE);
            if !turned_red && !went_idle {
                continue;
            }
            if self.last_alert_at.get(&report.source).is_some_and(|t| self.now - t < ALERT_COOLDOWN) {
                continue;
            }
            self.last_alert_at.insert(report.source.clone(), self.now);
            let sound = (turned_red && report.source == FOOD_SOURCE).then_some(Sound::OutOfFood);
            self.alert(&report.source, report.message, AlertKind::Always, sound);
        }
    }

    /// A player starts a trade with the character (user request):
    /// notification + sound, once per session. Sessions open in the first
    /// list (app start, character added) aren't news.
    fn handle_trades(&mut self, offers: Vec<crate::core::types::TradeOffer>) {
        let first = self.seen_trades.is_none();
        let seen = self.seen_trades.get_or_insert_with(Default::default);
        let new: Vec<_> = offers.into_iter().filter(|o| seen.insert(o.id.clone())).collect();
        if first {
            return;
        }
        for offer in new {
            let who = offer.from.unwrap_or_else(|| "A player".into());
            self.alert("Trade request", format!("{who} wants to trade"), AlertKind::Always, Some(Sound::TradeRequest));
        }
    }

    /// A fish escaped from the ocean fish school (user request): one
    /// notification per fish (each catch in the chase spawns the next
    /// one), with its sound, switched by the rarity it awards. Fish
    /// already out in the first list (app start, character added) aren't
    /// news.
    fn handle_escaped_fish(&mut self, fish: Vec<EscapedFish>) {
        let first = self.seen_fish.is_none();
        let seen = self.seen_fish.get_or_insert_with(Default::default);
        let new: Vec<_> = fish.iter().filter(|f| seen.insert(f.id.clone())).cloned().collect();
        self.escaped_fish = fish;
        if first {
            return;
        }
        for f in new {
            let reward = f.reward.map(|r| format!(" · {}", r.name())).unwrap_or_default();
            let left = f.ends_at.map(|end| format!(" · {} to catch it", duration_string(end - self.now))).unwrap_or_default();
            let body = format!("{}{reward}{left}", f.name);
            self.alert("Escaped fish", body, AlertKind::EscapedFish(f.reward), Some(Sound::EscapedFish));
        }
    }

    /// Drop alerts (user request), with their sound, switched per kind.
    fn notify_drops(&mut self, alerts: Vec<DropAlert>) {
        for a in alerts {
            let sound = if a.kind.alerts_on_expiry() { Sound::LureExpired } else { Sound::Drop };
            self.alert(a.kind.title(), a.body, AlertKind::Drop(a.kind), Some(sound));
        }
    }

    /// Dungeons the filter wants (range or global, tiers), nearest first,
    /// with their distance in tiles (infinite when the position is
    /// unknown: only global lists them then).
    pub fn nearby_dungeons(&self) -> Vec<(Dungeon, f64)> {
        self.dungeons.list(self.overworld)
    }

    /// Last overworld position (small hex tiles), for dungeon distances.
    pub fn overworld(&self) -> Option<(f64, f64)> {
        self.overworld
    }

    /// The player is in the overworld right now (not inside a building or
    /// dungeon; unknown counts as outside).
    pub fn is_outside(&self) -> bool {
        self.position.is_none_or(|p| p.dimension == crate::core::types::OVERWORLD)
    }

    /// A nearby dungeon respawned (user request): notification + sound
    /// (once for several characters, `AppState::flush`). Only while online: an offline character's
    /// position is where it logged out, and nobody is playing it. Range =
    /// distance when it respawns. With a lead time, dungeons alerted early
    /// (`check_dungeons_due`) don't alert again here.
    fn handle_dungeons(&mut self, list: Vec<Dungeon>) {
        let respawned = self.dungeons.update(list, self.overworld);
        if !self.dungeon_alerts_on() {
            return;
        }
        for (d, distance) in respawned {
            let body = format!("{} is open again{}", d.name, away(distance));
            self.alert("Dungeon respawned", body, AlertKind::DungeonRespawned(d.id), Some(Sound::DungeonRespawned));
        }
        self.check_dungeons_due();
    }

    /// Lead time (user request: alert 5–15s before it opens): nearby
    /// collapsed dungeons whose respawn is that close, once per collapse.
    fn check_dungeons_due(&mut self) {
        if !self.dungeon_alerts_on() {
            return;
        }
        for (d, distance) in self.dungeons.due(self.now, self.overworld) {
            let left = d.respawn_at.map_or(String::new(), |at| duration_string(at - self.now));
            let body = format!("{} opens in {left}{}", d.name, away(distance));
            self.alert("Dungeon respawning", body, AlertKind::DungeonRespawned(d.id), Some(Sound::DungeonRespawned));
        }
    }

    /// Dungeon alerts: off while loading or offline, or when the range is
    /// off (the filter decides the rest).
    fn dungeon_alerts_on(&self) -> bool {
        !self.is_loading && !self.is_offline && !self.dungeons.is_off()
    }

    /// The resource being gathered died (health 0 or fishing timer 0),
    /// once per resource. Only alerts while still being worked on (hit in
    /// the last 30s) and with stamina above 20% (user request: below that
    /// the player rests anyway and the idle / regen alerts say so).
    fn check_gather_dead(&mut self) {
        let Some(g) = &self.gather else { return };
        if self.gather_dead_handled.as_ref() == Some(&g.target) || !g.is_dead(self.now) {
            return;
        }
        self.gather_dead_handled = Some(g.target.clone());
        let stamina_ok = self.stamina.fraction().is_some_and(|f| f > GATHER_ALERT_STAMINA);
        if self.is_loading || self.is_offline || !g.is_active(self.now) || !stamina_ok {
            return;
        }
        let body = if g.shows_timer() { format!("{}: time's up", g.name) } else { format!("{} is used up", g.name) };
        self.alert("Resource depleted", body, AlertKind::Always, Some(Sound::ResourceDepleted));
        self.gather_alert_at = Some(self.now);
    }

    fn collect_notifications(&mut self) {
        self.check_gather_dead();
        // One sound for crafts finishing together.
        for (i, craft) in self.crafts.take_completed().into_iter().enumerate() {
            let body = format!("{} at {} is done", craft.name, craft.building.as_deref().unwrap_or("station"));
            let sound = (i == 0).then_some(Sound::CraftFinished);
            self.alert("Craft finished", body, AlertKind::Section(Category::Crafts), sound);
        }
        let finished = self.passive.take_finished();
        if !finished.is_empty() {
            let mut counts: std::collections::BTreeMap<String, usize> = Default::default();
            for c in &finished {
                *counts.entry(format!("{} at {}", c.name, c.building)).or_default() += 1;
            }
            let body = counts
                .into_iter()
                .map(|(k, n)| if n > 1 { format!("{n}× {k}") } else { k })
                .collect::<Vec<_>>()
                .join("\n");
            self.alert("Passive craft finished", body, AlertKind::Section(Category::Passive), None);
        }
        // Tiers finishing close together: one notification.
        let mut grown_tiers = self.plants.take_finished();
        if !grown_tiers.is_empty() {
            grown_tiers.sort_by_key(|t| t.tier);
            let names = grown_tiers.iter().map(|t| format!("T{}", t.tier)).collect::<Vec<_>>().join(", ");
            let ready: usize = grown_tiers.iter().map(|t| t.grown).sum();
            let body = format!("All {names} plants have finished growing ({ready} ready to harvest)");
            self.alert("Plants grown", body, AlertKind::Section(Category::Plants), None);
        }
        // Trees mature, traps / sifters full, animals hungry, …: one per
        // category (ready, needs).
        for (category, title, body) in placeables::notifications(&self.placeables.take_finished()) {
            self.alert(title, body, AlertKind::Section(category), None);
        }
    }

    /// Menu bar / tooltip text: "Fishing 22% · Resting",
    /// "T2 grown · Player offline", "Loading…".
    pub fn label_text(&self) -> String {
        if self.is_loading {
            return "Loading…".into();
        }
        let issues = self.monitor.active_issues().into_iter().map(|r| r.message);
        if self.is_offline {
            // No skill/craft (stale), but plants keep growing offline.
            return self.plants.summary().into_iter().chain(issues).collect::<Vec<_>>().join(" · ");
        }
        let mut head = self.experience.last_skill_name().unwrap_or_default();
        if let Some(craft) = self.active_craft() {
            if !head.is_empty() {
                head.push(' ');
            }
            head.push_str(&craft.percent_string());
        }
        if let Some(plants) = self.plants.summary() {
            if !head.is_empty() {
                head.push_str(" — ");
            }
            head.push_str(&plants);
        }
        std::iter::once(head).filter(|h| !h.is_empty()).chain(issues).collect::<Vec<_>>().join(" · ")
    }
}

/// " · 20 tiles away" for dungeon alerts; empty when the distance is unknown.
fn away(distance: f64) -> String {
    dungeons::distance_string(distance).map_or(String::new(), |d| format!(" · {d} away"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alerts_switched_with_their_sound() {
        let mut s = Settings::default();
        s.sounds.craft_finished = true;
        let crafts = AlertKind::Section(Category::Crafts);
        assert_eq!(crafts.allowed(&s, Some(Sound::CraftFinished)), (true, true));
        // The section's speaker silences the notification and its sound.
        s.set_notifies(Category::Crafts, false);
        assert_eq!(crafts.allowed(&s, Some(Sound::CraftFinished)), (false, false));
        // A sound's own checkbox.
        assert_eq!(AlertKind::Always.allowed(&s, Some(Sound::TradeRequest)), (true, false));
        assert_eq!(AlertKind::Always.allowed(&s, None), (true, false));
        // Drops: per kind, the card's speaker for the sound.
        let geode = AlertKind::Drop(DropKind::GemGeode);
        assert_eq!(geode.allowed(&s, Some(Sound::Drop)), (false, false));
        s.drops.set(DropKind::GemGeode, true);
        assert_eq!(geode.allowed(&s, Some(Sound::Drop)), (true, true));
        s.drops.set_sound(DropKind::GemGeode, false);
        assert_eq!(geode.allowed(&s, Some(Sound::Drop)), (true, false));
        // Escaped fish and dungeon respawns: with their notification.
        assert_eq!(AlertKind::EscapedFish(None).allowed(&s, Some(Sound::EscapedFish)), (true, true));
        assert_eq!(AlertKind::DungeonRespawned("1".into()).allowed(&s, Some(Sound::DungeonRespawned)), (true, true));
    }

    #[test]
    fn nothing_while_loading() {
        let mut m = Model::new("1".into(), None);
        assert!(m.is_loading);
        m.sound(Sound::BossWeakness);
        assert!(m.take_alerts().is_empty());
        m.is_loading = false;
        m.sound(Sound::BossWeakness);
        assert_eq!(m.take_alerts().len(), 1);
    }
}
