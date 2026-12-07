//! One tracked character: wires its network events into the trackers and
//! status rules (port of the Swift `AppModel`). No GPUI here: `AppState`
//! keeps one per character, drives them and drains their outputs (commands
//! for the network, notifications, sounds).

use std::collections::HashMap;

use crate::core::drops::{DropAlert, DropKind, DropTracker};
use crate::core::dungeons::{self, DungeonFilter, DungeonTracker};
use crate::core::placeables::{self, Category, PlaceableTracker};
use crate::core::prospecting::{self, Heading, Prospect};
use crate::core::status::{HealthStatus, StatusMonitor};
use crate::core::trackers::{
    ActivityCheck, Craft, CraftTracker, ExperienceTracker, PassiveCraftTracker, PlantTracker, SatiationTracker,
    StaminaTracker,
};
use crate::core::types::{
    Dungeon, EscapedFish, FoodBuffDesc, FoodState, Gather, Position, Rarity, RawBuff, duration_string, now,
};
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

pub struct Notification {
    pub title: String,
    pub body: String,
    pub kind: NotificationKind,
}

/// Which setting decides whether a notification shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum NotificationKind {
    /// Always shown (sounds, if any, are separate `Sound` events).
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
    /// (craft, passive craft, plants, trees, traps, …): shown when that
    /// section's notifications are on (`Settings::notifies`).
    Section(Category),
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
    weakness_cue: crate::core::combat::WeaknessCue,
    boss_room_alert: dungeons::BossRoomAlert,
    /// Other players in the T7 boss room that alert (setting; set by
    /// `AppState`).
    pub boss_room_players: u32,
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
    /// Dungeon entrances (every mirrored region).
    pub dungeons: DungeonTracker,
    /// Which dungeons are listed and alert (range, hidden tiers). Set by
    /// `AppState` from the settings.
    pub dungeon_filter: DungeonFilter,
    /// Alert this many seconds before a dungeon respawns (0 = when it
    /// opens). Set by `AppState` from the settings.
    pub dungeon_lead: f64,
    /// Last position in the overworld (small hex tiles): inside a dungeon
    /// or building the position is the interior's, so the entrance's
    /// surroundings stay "nearby".
    overworld: Option<(f64, f64)>,
    /// Filled market orders to collect, per region (money bag icon).
    pub market: Vec<crate::core::types::MarketCollect>,
    /// In a dungeon room (relay `combat_dimension_state`): the DPS meter
    /// window opens.
    pub in_dungeon: bool,
    /// Who's in the dungeon's final room (DPS meter window).
    pub presence: Option<crate::core::types::DungeonPresence>,
    /// Mobs alive in the current dungeon room (DPS meter window).
    pub room_mobs: Option<crate::core::types::RoomMobs>,
    /// The T7 boss's weakness (cast, buff, cooldown) while it's in the
    /// player's room: the DPS meter's / cast bar's countdown.
    pub weakness: Option<crate::core::types::BossWeakness>,
    /// Players sharing a claim with the character (DPS meter filter).
    pub claim_mates: std::collections::HashSet<String>,
    /// DPS meter: the fight shown and every player's damage in it.
    pub dps: crate::core::combat::DpsMeter,
    /// Relay only (`health_state`, max = stats value 0).
    pub health: Option<f64>,
    pub max_health: Option<f64>,
    sounds: Vec<Sound>,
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
    notifications: Vec<Notification>,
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
            weakness_cue: Default::default(),
            boss_room_alert: Default::default(),
            boss_room_players: dungeons::DEFAULT_BOSS_ROOM_PLAYERS,
            prospect_timer: prospecting::Stopwatch::default(),
            gather_dead_handled: None,
            gather_alert_at: None,
            seen_trades: None,
            escaped_fish: Vec::new(),
            seen_fish: None,
            drops: DropTracker::default(),
            dungeons: DungeonTracker::default(),
            dungeon_filter: DungeonFilter::new(dungeons::DEFAULT_RANGE, &[]),
            dungeon_lead: dungeons::DEFAULT_LEAD as f64,
            overworld: None,
            market: Vec::new(),
            dps: Default::default(),
            claim_mates: Default::default(),
            in_dungeon: false,
            presence: None,
            room_mobs: None,
            weakness: None,
            health: None,
            max_health: None,
            sounds: Vec::new(),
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
            notifications: Vec::new(),
        };
        model.commands.push(Command::Track(model.user_id.clone()));
        model.evaluate();
        model
    }

    pub fn take_commands(&mut self) -> Vec<Command> {
        std::mem::take(&mut self.commands)
    }

    /// Sound events since the last call (played by `AppState::flush` if
    /// enabled in the settings).
    pub fn take_sounds(&mut self) -> Vec<Sound> {
        std::mem::take(&mut self.sounds)
    }

    pub fn take_notifications(&mut self) -> Vec<Notification> {
        std::mem::take(&mut self.notifications)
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

    /// Notification titled "<name>: <title>" (several characters).
    fn notify(&mut self, title: &str, body: String) {
        self.notify_kind(title, body, NotificationKind::Always);
    }

    fn notify_kind(&mut self, title: &str, body: String, kind: NotificationKind) {
        let title = format!("{}: {title}", self.name());
        self.notifications.push(Notification { title, body, kind });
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
                self.in_dungeon = player.as_ref().is_some_and(|p| p.in_dungeon && p.signed_in);
                self.presence = player.as_ref().and_then(|p| p.presence).filter(|_| self.in_dungeon);
                // T7: people heading into the boss room (user request).
                if let Some((others, total)) = self.boss_room_alert.update(self.presence.as_ref(), self.boss_room_players as usize) {
                    if !self.is_loading {
                        let pct = others as f64 / total as f64 * 100.0;
                        let who = if others == 1 { "1 player is".to_string() } else { format!("{others} players are") };
                        self.notify("Boss room", format!("{who} in the boss room ({pct:.0}% of {total})"));
                        self.sounds.push(Sound::BossRoom);
                    }
                }
                self.room_mobs = player.as_ref().and_then(|p| p.room_mobs).filter(|_| self.in_dungeon);
                let weakness = player.as_ref().and_then(|p| p.weakness).filter(|_| self.in_dungeon);
                if self.weakness_cue.update(weakness.as_ref(), now) {
                    self.sounds.push(Sound::BossWeakness);
                }
                self.weakness = weakness;
                self.gather = player.as_ref().and_then(|p| p.gather.clone());
                self.prospect = player.as_ref().and_then(|p| p.prospect.clone());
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
                    Some(prospecting::Cue::Spot) => self.sounds.push(Sound::ProspectSpot),
                    Some(prospecting::Cue::Found) => self.sounds.push(Sound::ProspectFound),
                    None => {}
                }
            }
            NetEvent::RelayPlants(plants) => self.plants.update(&plants, now),
            NetEvent::RelayPassiveCrafts(crafts) => self.passive.update(crafts, now),
            NetEvent::RelayPlaceables(list) => self.placeables.update(list, now),
            NetEvent::Relay(state) => self.relay_state = state,
            NetEvent::RelayLoaded => self.relay_loaded = true,
            NetEvent::TradeOffers(offers) => self.handle_trades(offers),
            NetEvent::MarketCollect(market) => self.market = market,
            NetEvent::EscapedFish(fish) => self.handle_escaped_fish(fish),
            NetEvent::Drops(list) => {
                let alerts = self.drops.update(&list, now);
                self.notify_drops(alerts);
            }
            NetEvent::Dungeons(list) => self.handle_dungeons(list),
            NetEvent::ClaimMates(mates) => self.claim_mates = mates.into_iter().collect(),
            NetEvent::Fights(fights) => {
                // Same enemy type in one dungeon room = one group.
                let room = self.position.filter(|_| self.in_dungeon).map(|p| p.dimension);
                self.dps.update(&self.user_id, &fights, room, now);
            }
            NetEvent::RelayBuffs(buffs) => {
                self.buffs = Some(buffs);
                self.update_food();
            }
            NetEvent::FoodBuffDescs(descs) => {
                self.food_descs = descs;
                self.update_food();
            }
        }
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
            self.sounds.push(Sound::IdleFull);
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
            if turned_red && report.source == FOOD_SOURCE {
                self.sounds.push(Sound::OutOfFood);
            }
            self.notify(&report.source, report.message);
        }
    }

    /// A player starts a trade with the character (user request):
    /// notification + sound, once per session. Sessions open in the first
    /// list (app start, character added) aren't news.
    fn handle_trades(&mut self, offers: Vec<crate::core::types::TradeOffer>) {
        let first = self.seen_trades.is_none();
        let seen = self.seen_trades.get_or_insert_with(Default::default);
        let new: Vec<_> = offers.into_iter().filter(|o| seen.insert(o.id.clone())).collect();
        if first || self.is_loading {
            return;
        }
        for offer in new {
            let who = offer.from.unwrap_or_else(|| "A player".into());
            self.notify("Trade request", format!("{who} wants to trade"));
            self.sounds.push(Sound::TradeRequest);
        }
    }

    /// A fish escaped from the ocean fish school (user request): one
    /// notification per fish (each catch in the chase spawns the next
    /// one), filtered by the rarity it awards in `AppState::flush`, which
    /// also plays its sound. Fish already out in the first list (app
    /// start, character added) aren't news.
    fn handle_escaped_fish(&mut self, fish: Vec<EscapedFish>) {
        let first = self.seen_fish.is_none();
        let seen = self.seen_fish.get_or_insert_with(Default::default);
        let new: Vec<_> = fish.iter().filter(|f| seen.insert(f.id.clone())).cloned().collect();
        self.escaped_fish = fish;
        if first || self.is_loading {
            return;
        }
        for f in new {
            let reward = f.reward.map(|r| format!(" · {}", r.name())).unwrap_or_default();
            let left = f.ends_at.map(|end| format!(" · {} to catch it", duration_string(end - self.now))).unwrap_or_default();
            self.notify_kind("Escaped fish", format!("{}{reward}{left}", f.name), NotificationKind::EscapedFish(f.reward));
        }
    }

    /// Drop alerts (user request): filtered per kind in
    /// `AppState::flush`, which also plays the sound. None while loading.
    fn notify_drops(&mut self, alerts: Vec<DropAlert>) {
        if self.is_loading {
            return;
        }
        for a in alerts {
            self.notify_kind(a.kind.title(), a.body, NotificationKind::Drop(a.kind));
        }
    }

    /// Dungeons the filter wants (range or global, tiers), nearest first,
    /// with their distance in tiles (infinite when the position is
    /// unknown: only global lists them then).
    pub fn nearby_dungeons(&self) -> Vec<(Dungeon, f64)> {
        self.dungeons.nearby(self.overworld, &self.dungeon_filter)
    }

    /// A nearby dungeon respawned (user request): notification (+ sound,
    /// `AppState::flush`). Only while online: an offline character's
    /// position is where it logged out, and nobody is playing it. Range =
    /// distance when it respawns. With a lead time, dungeons alerted early
    /// (`check_dungeons_due`) don't alert again here.
    fn handle_dungeons(&mut self, list: Vec<Dungeon>) {
        let respawned = self.dungeons.update(list);
        if !self.dungeon_alerts_on() {
            return;
        }
        for d in respawned {
            let distance = dungeons::distance(&d, self.overworld);
            if self.dungeon_filter.wants(&d, distance) {
                let body = format!("{} is open again{}", d.name, away(distance));
                self.notify_kind("Dungeon respawned", body, NotificationKind::DungeonRespawned(d.id));
            }
        }
        self.check_dungeons_due();
    }

    /// Lead time (user request: alert 5–15s before it opens): nearby
    /// collapsed dungeons whose respawn is that close, once per collapse.
    fn check_dungeons_due(&mut self) {
        if !self.dungeon_alerts_on() {
            return;
        }
        let (from, filter) = (self.overworld, &self.dungeon_filter);
        for d in self.dungeons.due(self.now, self.dungeon_lead, |d| filter.wants(d, dungeons::distance(d, from))) {
            let left = d.respawn_at.map_or(String::new(), |at| duration_string(at - self.now));
            let body = format!("{} opens in {left}{}", d.name, away(dungeons::distance(&d, from)));
            self.notify_kind("Dungeon respawning", body, NotificationKind::DungeonRespawned(d.id));
        }
    }

    /// Dungeon alerts: off while loading or offline, or when the range is
    /// off (the filter decides the rest).
    fn dungeon_alerts_on(&self) -> bool {
        !self.is_loading && !self.is_offline && !self.dungeon_filter.is_off()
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
        self.notify("Resource depleted", body);
        self.sounds.push(Sound::ResourceDepleted);
        self.gather_alert_at = Some(self.now);
    }

    fn collect_notifications(&mut self) {
        self.check_gather_dead();
        let completed = self.crafts.take_completed();
        if !completed.is_empty() && !self.is_loading {
            self.sounds.push(Sound::CraftFinished);
        }
        for craft in completed {
            let body = format!("{} at {} is done", craft.name, craft.building.as_deref().unwrap_or("station"));
            self.notify_kind("Craft finished", body, NotificationKind::Section(Category::Crafts));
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
            self.notify_kind("Passive craft finished", body, NotificationKind::Section(Category::Passive));
        }
        // Tiers finishing close together: one notification.
        let mut grown_tiers = self.plants.take_finished();
        if !grown_tiers.is_empty() {
            grown_tiers.sort_by_key(|t| t.tier);
            let names = grown_tiers.iter().map(|t| format!("T{}", t.tier)).collect::<Vec<_>>().join(", ");
            let ready: usize = grown_tiers.iter().map(|t| t.grown).sum();
            let body = format!("All {names} plants have finished growing ({ready} ready to harvest)");
            self.notify_kind("Plants grown", body, NotificationKind::Section(Category::Plants));
        }
        // Trees mature, traps / sifters full, animals hungry, …: one per
        // category (ready, needs).
        for (category, title, body) in placeables::notifications(&self.placeables.take_finished()) {
            self.notify_kind(title, body, NotificationKind::Section(category));
        }
        if self.is_loading {
            self.notifications.clear();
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
