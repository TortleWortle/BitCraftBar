//! Persisted settings (`<config dir>/bitcraft-tracker/settings.json`).

use serde::{Deserialize, Serialize};

use crate::core::drops::DropKind;
use crate::core::placeables::Category;
use crate::core::types::Rarity;
use crate::sound::Sound;

/// The original user's character; change it with the character search.
pub const DEFAULT_USER_ID: &str = "648518346633885895";
/// Finished search times kept per search name.
pub const PROSPECT_TIMES_KEPT: usize = 100;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    /// Tracked characters, in the main window's grid order.
    #[serde(default)]
    pub characters: Vec<CharacterSettings>,
    #[serde(default)]
    pub sounds: SoundSettings,
    #[serde(default)]
    pub escaped_fish: FishAlerts,
    /// Drop alerts (geodes, tree stashes, animal lures, …).
    #[serde(default)]
    pub drops: DropAlerts,
    /// Nearby dungeons (list + respawn alerts) within this many small hex
    /// tiles; 0 = off.
    #[serde(default = "default_dungeon_range")]
    pub dungeon_range: u32,
    /// Seconds before a nearby dungeon respawns to alert; 0 = when it
    /// opens.
    #[serde(default = "default_dungeon_lead")]
    pub dungeon_alert_lead: u32,
    /// Dungeon tiers not listed and not alerted (new tiers show).
    #[serde(default)]
    pub dungeon_hidden_tiers: Vec<i64>,
    /// Dungeon runs (user request): list the dungeons being run in
    /// `dungeon_run_tiers` and alert when a group reaches
    /// `dungeon_run_players` (default off).
    #[serde(default)]
    pub dungeon_runs: bool,
    #[serde(default = "default_run_tiers")]
    pub dungeon_run_tiers: Vec<i64>,
    #[serde(default = "default_run_players")]
    pub dungeon_run_players: u32,
    /// Floating window sections (Plants, Crafts, Trees, …) not shown, by
    /// `Category::key` (user request). A list of what's off, so new
    /// sections show; unknown keys are ignored.
    #[serde(default)]
    pub hidden_sections: Vec<String>,
    /// Sections whose finished / ready notifications are off.
    #[serde(default)]
    pub silent_sections: Vec<String>,
    /// Open the prospecting window while a character is prospecting
    /// (user request; default off, like the other prospecting helpers).
    #[serde(default)]
    pub prospect_window: bool,
    /// The prospecting map turns with the character (heading up) instead
    /// of north up (user request; default off).
    #[serde(default)]
    pub prospect_map_turns: bool,
    /// Time searches from the start to the prize (user request, shown in
    /// the prospecting window; default off).
    #[serde(default)]
    pub prospect_timer: bool,
    /// Finished searches' times and steps by search name, for the
    /// average / best / worst and steps per hour; the last
    /// `PROSPECT_TIMES_KEPT` each.
    #[serde(default)]
    pub prospect_times: std::collections::BTreeMap<String, Vec<crate::core::prospecting::SearchTime>>,
    /// Draw the search area over the game's minimap while prospecting
    /// (user request; default off, needs a calibration first).
    #[serde(default)]
    pub minimap_overlay: bool,
    /// The game minimap's center, as an offset from the main display's
    /// top-right corner (logical px, x right, y down), and its radius;
    /// None = estimated from the screen height (user's screenshot).
    #[serde(default)]
    pub minimap_center: Option<(f32, f32)>,
    #[serde(default)]
    pub minimap_radius: Option<f32>,
    /// Pixels per small tile at the minimap's current zoom (calibrated;
    /// redo after zooming).
    #[serde(default)]
    pub minimap_scale: Option<f64>,
    /// The small minimap window (Move / size / Calibrate; user request:
    /// "a small calibration window toggle"), default off, and where it was
    /// moved to.
    #[serde(default)]
    pub minimap_controls: bool,
    #[serde(default)]
    pub minimap_controls_origin: Option<(f32, f32)>,
    /// Paved roads and river platforms on the minimap overlay (user
    /// request; default off; terrain from the shared terrain cache).
    #[serde(default)]
    pub minimap_roads: bool,
    /// DPS meter window while in a dungeon (user request; default off).
    #[serde(default)]
    pub dps_meter: bool,
    /// The DPS meter lists only players sharing a claim with the
    /// character (user request; toggled on the meter).
    #[serde(default)]
    pub dps_claim_only: bool,
    /// The DPS meter lists threat instead of damage (user request;
    /// toggled on the meter).
    #[serde(default)]
    pub dps_show_threat: bool,
    /// The boss cast bar, a thin window of the meter's windups (user
    /// request; default on, user request) and where it was moved.
    #[serde(default = "default_cast_bar")]
    pub cast_bar: bool,
    #[serde(default)]
    pub cast_bar_origin: Option<(f32, f32)>,
    /// The threat bar along the cast bar's bottom (user request; default
    /// on).
    #[serde(default = "default_cast_bar")]
    pub cast_bar_threat: bool,
    /// T7 boss room alert: this many other players in the boss room (user
    /// request, default 8).
    #[serde(default = "default_boss_room_players")]
    pub boss_room_players: u32,
    /// Threat alert: the player's threat at this percent of the top
    /// threat (user request, default 90; its sound is `sounds.threat`).
    #[serde(default = "default_threat_alert_percent")]
    pub threat_alert_percent: u32,
    /// Show the prospecting, minimap, slayer, DPS meter and cast bar
    /// windows only while the game (or this app) is in front (user
    /// request; default on). The floating windows always show.
    #[serde(default = "default_true")]
    pub overlays_with_game: bool,
    /// The slayer window (user request; default off): the picked monster
    /// kinds' nearest mob / den, and the same on the minimap overlay.
    #[serde(default)]
    pub slayer_window: bool,
    /// Picked monster kinds and whether their mobs and / or dens show
    /// (main window *Slayer* page). A kind with both off isn't kept.
    #[serde(default)]
    pub slayer_targets: Vec<crate::core::slayer::Target>,
    /// Where the slayer window was moved (top-left, logical screen
    /// coordinates).
    #[serde(default)]
    pub slayer_origin: Option<(f32, f32)>,
    /// How far the minimap's rim arcs point (user request: "Max-range
    /// should be configurable"), in the game's units like the distances
    /// shown (small tiles / 3); `u32::MAX` = the whole region. One of
    /// `slayer::RANGES`, default 500.
    #[serde(default = "default_slayer_range")]
    pub slayer_range: u32,
    /// The minimap labels' text size (user request: "add a font size
    /// option"), px; one of `slayer::TEXT_SIZES`, default 9.
    #[serde(default = "default_slayer_text_size")]
    pub slayer_text_size: u32,
    /// The traderun window opens by itself while a character carries a
    /// shipment (user request: "activate automatically when there is a
    /// shipment in the player's inventory, make this optional"; default
    /// on).
    #[serde(default = "default_true")]
    pub traderun_window: bool,
    /// The minimap overlay points to the drop-off while a shipment is
    /// carried (default on; needs the overlay calibrated).
    #[serde(default = "default_true")]
    pub traderun_minimap: bool,
    /// "Contract ending" (10 min left) / "Contract expired" notifications
    /// (default on).
    #[serde(default = "default_true")]
    pub traderun_alerts: bool,
    /// Plan a route to the drop-off (terrain, roads, river platforms,
    /// the mount; user request). Default on.
    #[serde(default = "default_true")]
    pub traderun_route: bool,
    /// What the route optimizes.
    #[serde(default)]
    pub traderun_route_mode: crate::core::route::Mode,
}

fn default_slayer_range() -> u32 {
    crate::core::slayer::DEFAULT_RANGE
}

fn default_slayer_text_size() -> u32 {
    crate::core::slayer::DEFAULT_TEXT_SIZE
}

fn default_threat_alert_percent() -> u32 {
    crate::core::combat::DEFAULT_THREAT_ALERT_PERCENT
}

fn default_cast_bar() -> bool {
    true
}

fn default_true() -> bool {
    true
}

fn default_boss_room_players() -> u32 {
    crate::core::dungeon_run::DEFAULT_BOSS_ROOM_PLAYERS
}

fn default_run_tiers() -> Vec<i64> {
    crate::core::dungeons::DEFAULT_RUN_TIERS.to_vec()
}

fn default_run_players() -> u32 {
    crate::core::dungeons::DEFAULT_RUN_PLAYERS
}

fn default_dungeon_range() -> u32 {
    crate::core::dungeons::DEFAULT_RANGE
}

fn default_dungeon_lead() -> u32 {
    crate::core::dungeons::DEFAULT_LEAD
}

/// One tracked character.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CharacterSettings {
    /// Entity id: what all relay queries use.
    pub user_id: String,
    /// Display only; refreshed from the relay's `player_username_state`.
    pub username: Option<String>,
    /// No sounds for this character (notifications still show).
    #[serde(default)]
    pub muted: bool,
    /// Its floating window is open (reopened at launch).
    #[serde(default)]
    pub floating_window: bool,
    /// Its floating window's position (top-left, logical screen
    /// coordinates), kept when the user moves it.
    #[serde(default)]
    pub floating_origin: Option<(f32, f32)>,
    /// Its floating window shows the compact layout.
    #[serde(default)]
    pub floating_compact: bool,
    /// Its prospecting window's position (top-left, logical screen
    /// coordinates), kept when the user moves it.
    #[serde(default)]
    pub prospect_origin: Option<(f32, f32)>,
    /// Its DPS meter window's position (top-left, logical screen
    /// coordinates).
    #[serde(default)]
    pub dps_origin: Option<(f32, f32)>,
    /// Its traderun window's position (top-left, logical screen
    /// coordinates).
    #[serde(default)]
    pub traderun_origin: Option<(f32, f32)>,
}

/// The single-character format (before multiple characters): read once
/// and turned into one `CharacterSettings`.
#[derive(Default, Deserialize)]
struct Legacy {
    user_id: Option<String>,
    username: Option<String>,
    #[serde(default, alias = "info_window")]
    floating_window: bool,
    #[serde(default, alias = "info_origin")]
    floating_origin: Option<(f32, f32)>,
}

/// Which events play a sound, and how loud (settings in the main window).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundSettings {
    pub craft_finished: bool,
    pub out_of_food: bool,
    pub idle_full: bool,
    pub resource_depleted: bool,
    pub trade_request: bool,
    /// Prospecting: on the next step's estimated spot (multi-step
    /// searches) / a step uncovered (user request).
    pub prospect_spot: bool,
    pub prospect_found: bool,
    /// The T7 dungeon boss (Araknir Nest) turns defenseless (user
    /// request).
    pub boss_weakness: bool,
    /// T7: 5%+ of the dungeon's players are in the boss room (user
    /// request).
    pub boss_room: bool,
    /// A big group is doing a tracked dungeon (dungeon runs).
    pub dungeon_run: bool,
    /// Threat reached `threat_alert_percent` of the top (user request).
    pub threat: bool,
    /// Traderun: stopped walking while carrying a shipment, away from the
    /// drop-off (user request; default off).
    pub traderun_stopped: bool,
    /// Traderun: very close to the drop-off (user request; default off).
    pub traderun_near: bool,
    /// 0–1.
    pub volume: f32,
}

impl Default for SoundSettings {
    fn default() -> Self {
        Self {
            craft_finished: false,
            out_of_food: false,
            idle_full: false,
            resource_depleted: false,
            trade_request: false,
            prospect_spot: false,
            prospect_found: false,
            boss_weakness: false,
            boss_room: false,
            dungeon_run: false,
            threat: false,
            traderun_stopped: false,
            traderun_near: false,
            volume: 0.5,
        }
    }
}

impl SoundSettings {
    /// This sound's checkbox. Sounds without one play with their
    /// notification, which has its own switch (escaped fish per rarity,
    /// drops per kind, dungeon respawns by the range).
    pub fn enabled(&self, sound: Sound) -> bool {
        match sound {
            Sound::CraftFinished => self.craft_finished,
            Sound::OutOfFood => self.out_of_food,
            Sound::IdleFull => self.idle_full,
            Sound::ResourceDepleted => self.resource_depleted,
            Sound::TradeRequest => self.trade_request,
            Sound::ProspectSpot => self.prospect_spot,
            Sound::ProspectFound => self.prospect_found,
            Sound::BossWeakness => self.boss_weakness,
            Sound::BossRoom => self.boss_room,
            Sound::DungeonRun => self.dungeon_run,
            Sound::Threat => self.threat,
            Sound::TraderunStopped => self.traderun_stopped,
            Sound::TraderunNear => self.traderun_near,
            Sound::EscapedFish | Sound::DungeonRespawned | Sound::Drop | Sound::LureExpired => true,
        }
    }
}

/// Escaped fish alerts (notification + sound; user request), per rarity
/// of the fish catching it awards. All on by default.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct FishAlerts {
    pub uncommon: bool,
    pub rare: bool,
    pub epic: bool,
    pub legendary: bool,
    pub mythic: bool,
}

impl Default for FishAlerts {
    fn default() -> Self {
        Self { uncommon: true, rare: true, epic: true, legendary: true, mythic: true }
    }
}

impl FishAlerts {
    fn field(&mut self, rarity: Rarity) -> Option<&mut bool> {
        Some(match rarity {
            Rarity::Uncommon => &mut self.uncommon,
            Rarity::Rare => &mut self.rare,
            Rarity::Epic => &mut self.epic,
            Rarity::Legendary => &mut self.legendary,
            Rarity::Mythic => &mut self.mythic,
            Rarity::Common => return None,
        })
    }

    /// Alert for a fish awarding `reward`? Unknown (not looked up) or
    /// common (no escaped fish awards it): when any alert is on.
    pub fn enabled(&self, reward: Option<Rarity>) -> bool {
        match reward.and_then(|r| self.clone().field(r).copied()) {
            Some(on) => on,
            None => self.uncommon || self.rare || self.epic || self.legendary || self.mythic,
        }
    }

    pub fn set(&mut self, rarity: Rarity, on: bool) {
        if let Some(f) = self.field(rarity) {
            *f = on;
        }
    }
}

/// Drop alerts (notification + sound; user request), per kind. Off by
/// default: tree stashes and seeds come every few minutes while chopping.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DropAlerts {
    pub gem_geode: bool,
    pub magnetic_rock: bool,
    pub tree_seed: bool,
    pub tree_stash: bool,
    pub animal_lure: bool,
    /// Kinds whose alert is silent (`DropKind::key`; user request: a
    /// speaker per card). A list of what's off, so new kinds have sound.
    pub muted: Vec<String>,
}

impl DropAlerts {
    fn field(&mut self, kind: DropKind) -> &mut bool {
        match kind {
            DropKind::GemGeode => &mut self.gem_geode,
            DropKind::MagneticRock => &mut self.magnetic_rock,
            DropKind::TreeSeed => &mut self.tree_seed,
            DropKind::TreeStash => &mut self.tree_stash,
            DropKind::AnimalLure => &mut self.animal_lure,
        }
    }

    pub fn enabled(&self, kind: DropKind) -> bool {
        *self.clone().field(kind)
    }

    pub fn set(&mut self, kind: DropKind, on: bool) {
        *self.field(kind) = on;
    }

    /// Its alert plays a sound (when the alert is on).
    pub fn sounds(&self, kind: DropKind) -> bool {
        !self.muted.iter().any(|k| k == kind.key())
    }

    pub fn set_sound(&mut self, kind: DropKind, on: bool) {
        self.muted.retain(|k| k != kind.key());
        if !on {
            self.muted.push(kind.key().to_string());
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            characters: vec![CharacterSettings { user_id: DEFAULT_USER_ID.into(), ..Default::default() }],
            sounds: SoundSettings::default(),
            escaped_fish: FishAlerts::default(),
            drops: DropAlerts::default(),
            dungeon_range: default_dungeon_range(),
            dungeon_alert_lead: default_dungeon_lead(),
            dungeon_hidden_tiers: Vec::new(),
            dungeon_runs: false,
            dungeon_run_tiers: default_run_tiers(),
            dungeon_run_players: default_run_players(),
            hidden_sections: Vec::new(),
            silent_sections: Vec::new(),
            prospect_window: false,
            prospect_map_turns: false,
            prospect_timer: false,
            prospect_times: Default::default(),
            minimap_overlay: false,
            minimap_center: None,
            minimap_radius: None,
            minimap_scale: None,
            minimap_controls: false,
            minimap_controls_origin: None,
            minimap_roads: false,
            dps_meter: false,
            dps_claim_only: false,
            dps_show_threat: false,
            cast_bar: default_cast_bar(),
            cast_bar_origin: None,
            cast_bar_threat: default_cast_bar(),
            boss_room_players: default_boss_room_players(),
            threat_alert_percent: default_threat_alert_percent(),
            overlays_with_game: true,
            slayer_window: false,
            slayer_targets: Vec::new(),
            slayer_origin: None,
            slayer_range: default_slayer_range(),
            slayer_text_size: default_slayer_text_size(),
            traderun_window: true,
            traderun_minimap: true,
            traderun_alerts: true,
            traderun_route: true,
            traderun_route_mode: Default::default(),
        }
    }
}

impl Settings {
    fn path() -> Option<std::path::PathBuf> {
        Some(dirs::config_dir()?.join("bitcraft-tracker").join("settings.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::path() else { return Self::default() };
        let Ok(bytes) = std::fs::read(&path) else { return Self::default() };
        // Not fully readable: keep a copy before the next save replaces it.
        if serde_json::from_slice::<Self>(&bytes).is_err() {
            let backup = path.with_extension("json.bak");
            eprintln!("settings: {} isn't fully readable, keeping a copy in {}", path.display(), backup.display());
            let _ = std::fs::write(backup, &bytes);
        }
        Self::parse(&bytes).unwrap_or_default()
    }

    /// Current format, or the single-character one (migrated). A field
    /// that doesn't read (wrong type, e.g. after a format change) falls
    /// back to its default instead of every setting doing so. None when
    /// it isn't a JSON object.
    fn parse(bytes: &[u8]) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
        let mut settings: Self = match serde_json::from_value(value.clone()) {
            Ok(s) => s,
            Err(_) => {
                let mut readable = serde_json::Map::new();
                for (key, field) in value.as_object()? {
                    let mut candidate = readable.clone();
                    candidate.insert(key.clone(), field.clone());
                    if serde_json::from_value::<Self>(candidate.clone().into()).is_ok() {
                        readable = candidate;
                    }
                }
                serde_json::from_value(readable.into()).ok()?
            }
        };
        if settings.characters.is_empty() {
            let legacy: Legacy = serde_json::from_slice(bytes).unwrap_or_default();
            if let Some(user_id) = legacy.user_id {
                settings.characters.push(CharacterSettings {
                    user_id,
                    username: legacy.username,
                    muted: false,
                    floating_window: legacy.floating_window,
                    floating_origin: legacy.floating_origin,
                    floating_compact: false,
                    ..Default::default()
                });
            }
        }
        Some(settings)
    }

    /// The floating window shows this section.
    pub fn shows(&self, section: Category) -> bool {
        !self.hidden_sections.iter().any(|k| k == section.key())
    }

    /// This section's finished / ready notifications are on.
    pub fn notifies(&self, section: Category) -> bool {
        !self.silent_sections.iter().any(|k| k == section.key())
    }

    /// Sections the floating windows show, in display order.
    pub fn shown_sections(&self) -> Vec<Category> {
        Category::ALL.into_iter().filter(|c| self.shows(*c)).collect()
    }

    pub fn set_shown(&mut self, section: Category, on: bool) {
        toggle_key(&mut self.hidden_sections, section, !on);
    }

    pub fn set_notifies(&mut self, section: Category, on: bool) {
        toggle_key(&mut self.silent_sections, section, !on);
    }

    /// A monster kind's slayer pick (None: not picked).
    pub fn slayer_target(&self, enemy_type: i64) -> Option<crate::core::slayer::Target> {
        self.slayer_targets.iter().find(|t| t.enemy_type == enemy_type).copied()
    }

    /// Show a kind's mobs / dens (`None` keeps that part); dropped when
    /// both are off.
    pub fn set_slayer_target(&mut self, enemy_type: i64, mobs: Option<bool>, dens: Option<bool>) {
        let current = self.slayer_target(enemy_type).unwrap_or(crate::core::slayer::Target { enemy_type, mobs: false, dens: false });
        let target = crate::core::slayer::Target {
            enemy_type,
            mobs: mobs.unwrap_or(current.mobs),
            dens: dens.unwrap_or(current.dens),
        };
        match self.slayer_targets.iter().position(|t| t.enemy_type == enemy_type) {
            _ if !target.mobs && !target.dens => self.slayer_targets.retain(|t| t.enemy_type != enemy_type),
            Some(i) => self.slayer_targets[i] = target,
            None => self.slayer_targets.push(target),
        }
    }

    /// The picks that apply: dens only for kinds that have one (a saved
    /// pick may predate that rule).
    pub fn slayer_picks(&self) -> Vec<crate::core::slayer::Target> {
        let has_den = |t: i64| crate::core::slayer::mob(t).is_some_and(|m| m.den.is_some());
        self.slayer_targets
            .iter()
            .map(|t| crate::core::slayer::Target { dens: t.dens && has_den(t.enemy_type), ..*t })
            .filter(|t| t.mobs || t.dens)
            .collect()
    }

    /// The slayer window is on with something picked (lookups, minimap).
    pub fn slayer_active(&self) -> bool {
        self.slayer_window && !crate::core::slayer::Picked::new(&self.slayer_targets).is_empty()
    }

    pub fn character(&self, user_id: &str) -> Option<&CharacterSettings> {
        self.characters.iter().find(|c| c.user_id == user_id)
    }

    pub fn character_mut(&mut self, user_id: &str) -> Option<&mut CharacterSettings> {
        self.characters.iter_mut().find(|c| c.user_id == user_id)
    }

    pub fn save(&self) {
        let Some(path) = Self::path() else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_vec_pretty(self) {
            let _ = std::fs::write(path, json);
        }
    }
}

/// Add (`listed`) or remove a section's key.
fn toggle_key(list: &mut Vec<String>, section: Category, listed: bool) {
    list.retain(|k| k != section.key());
    if listed {
        list.push(section.key().to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_single_character() {
        let old = br#"{"user_id":"42","username":"Bob","info_window":true,"info_origin":[10.0,20.0],"sounds":{"volume":0.3}}"#;
        let s = Settings::parse(old).unwrap();
        assert_eq!(s.characters.len(), 1);
        let c = &s.characters[0];
        assert_eq!((c.user_id.as_str(), c.username.as_deref()), ("42", Some("Bob")));
        assert!(c.floating_window && !c.muted);
        assert_eq!(c.floating_origin, Some((10.0, 20.0)));
        assert_eq!(s.sounds.volume, 0.3);
        // Older files have no escaped fish settings: all on.
        assert!(Rarity::FISH_REWARDS.iter().all(|r| s.escaped_fish.enabled(Some(*r))));
        // Nor a dungeon range: the default.
        assert_eq!(s.dungeon_range, crate::core::dungeons::DEFAULT_RANGE);
        assert_eq!(s.dungeon_alert_lead, crate::core::dungeons::DEFAULT_LEAD);
        // Nor sections: all shown and notifying.
        assert!(Category::ALL.iter().all(|c| s.shows(*c) && s.notifies(*c)));
    }

    #[test]
    fn slayer_targets() {
        let mut s = Settings::parse(b"{}").unwrap();
        assert!(!s.slayer_window && s.slayer_targets.is_empty() && !s.slayer_active());
        // Card click: mobs; ▲: dens; both off: dropped.
        s.set_slayer_target(17, Some(true), None);
        s.set_slayer_target(17, None, Some(true));
        assert_eq!(s.slayer_target(17), Some(crate::core::slayer::Target { enemy_type: 17, mobs: true, dens: true }));
        s.set_slayer_target(17, Some(false), None);
        assert!(s.slayer_target(17).is_some_and(|t| t.dens && !t.mobs));
        s.set_slayer_target(17, None, Some(false));
        assert!(s.slayer_targets.is_empty());
        // Saved and read back.
        s.set_slayer_target(19, Some(true), None);
        s.slayer_window = true;
        let back = Settings::parse(&serde_json::to_vec(&s).unwrap()).unwrap();
        assert!(back.slayer_active() && back.slayer_target(19).is_some_and(|t| t.mobs && !t.dens));
        assert_eq!(back.slayer_range, crate::core::slayer::DEFAULT_RANGE);
        assert_eq!(back.slayer_text_size, crate::core::slayer::DEFAULT_TEXT_SIZE);
        // Dens of a kind without any (King Jakyl) don't count.
        s.set_slayer_target(19, Some(false), Some(true));
        assert!(s.slayer_picks().is_empty() && !s.slayer_active());
    }

    #[test]
    fn prospecting_helpers_off_by_default() {
        for s in [Settings::default(), Settings::parse(b"{}").unwrap()] {
            assert!(!s.prospect_window && !s.minimap_overlay && !s.prospect_map_turns && !s.prospect_timer);
            assert!(!s.sounds.prospect_spot && !s.sounds.prospect_found);
        }
    }

    #[test]
    fn drop_alerts_off_by_default_and_saved() {
        for s in [Settings::default(), Settings::parse(b"{}").unwrap()] {
            assert!(!s.drops.enabled(DropKind::GemGeode) && !s.drops.enabled(DropKind::AnimalLure));
        }
        let mut s = Settings::default();
        s.drops.set(DropKind::TreeStash, true);
        s.drops.set_sound(DropKind::TreeStash, false);
        let back = Settings::parse(&serde_json::to_vec(&s).unwrap()).unwrap();
        assert!(back.drops.enabled(DropKind::TreeStash) && !back.drops.enabled(DropKind::TreeSeed));
        assert!(!back.drops.sounds(DropKind::TreeStash) && back.drops.sounds(DropKind::TreeSeed));
        // Saved before the speaker existed: sound on.
        let old = Settings::parse(br#"{"drops":{"gem_geode":true}}"#).unwrap();
        assert!(old.drops.enabled(DropKind::GemGeode) && old.drops.sounds(DropKind::GemGeode));
    }

    #[test]
    fn sections_on_and_off() {
        let mut s = Settings::parse(br#"{"hidden_sections":["trees","gone"]}"#).unwrap();
        assert!(!s.shows(Category::Trees) && s.shows(Category::Sifters));
        s.set_shown(Category::Trees, true);
        s.set_notifies(Category::Sifters, false);
        s.set_notifies(Category::Sifters, false);
        assert!(s.shows(Category::Trees) && !s.notifies(Category::Sifters));
        assert_eq!(s.silent_sections, ["sifters"]);
    }

    #[test]
    fn fish_alerts_per_rarity() {
        let mut a = FishAlerts::default();
        a.set(Rarity::Uncommon, false);
        assert!(!a.enabled(Some(Rarity::Uncommon)) && a.enabled(Some(Rarity::Mythic)));
        // Unknown reward: alerts while any rarity is on.
        assert!(a.enabled(None));
        for r in Rarity::FISH_REWARDS {
            a.set(r, false);
        }
        assert!(!a.enabled(None));
    }

    #[test]
    fn unreadable_field_keeps_the_rest() {
        let s = Settings::parse(br#"{"characters":[{"user_id":"42","username":"Bob"}],"dungeon_range":"far","sounds":{"volume":0.3}}"#).unwrap();
        assert_eq!(s.characters[0].user_id, "42");
        assert_eq!(s.sounds.volume, 0.3);
        assert_eq!(s.dungeon_range, crate::core::dungeons::DEFAULT_RANGE);
        assert!(Settings::parse(b"[1, 2]").is_none());
        assert!(Settings::parse(b"not json").is_none());
    }

    #[test]
    fn keeps_an_emptied_list() {
        // Everyone removed: stays empty (no default character coming back).
        let s = Settings::parse(br#"{"characters":[],"sounds":{}}"#).unwrap();
        assert!(s.characters.is_empty());
    }
}
