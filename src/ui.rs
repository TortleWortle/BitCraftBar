//! GPUI views: `AppState` (owns the model, tray and popup) and the popup
//! `Panel` (port of the Swift `StatusPanelView` + `CharacterPicker`).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationExt, AnyElement, App, Bounds, Context, Entity, FocusHandle, FontWeight,
    Hsla, KeyDownEvent, Pixels, Render, Rgba, SharedString, Subscription, Task, Window,
    WindowAppearance, WindowHandle, div, point, prelude::*, pulsating_between, px, relative, rgb,
    size,
};
use tokio::sync::mpsc::UnboundedSender;

use crate::core::badges::{self, Badge, BadgeState};
use crate::core::skill::Skill;
use crate::core::status::{HealthStatus, food_rgb, stamina_rgb};
use crate::core::trackers::{Craft, TierSummary};
use crate::core::dungeons;
use crate::core::placeables::Category;
use crate::core::dungeons::Dungeon;
use crate::core::types::{Gather, PlayerSummary};
use crate::model::{AlertKind, Model};
use crate::net::{Command, Outgoing, RelayState};
use crate::notifier;
use crate::sound::Sound;
use crate::settings::{CharacterSettings, Settings};
use crate::tray::Tray;

pub const PANEL_WIDTH: f32 = 320.0;

/// Which popup edge stays put when it's resized to fit its content.
#[derive(Clone, Copy, Debug)]
pub enum Edge {
    /// Tray at the top of the screen: grow downwards from here.
    Top(Pixels),
    /// Tray at the bottom (Windows taskbar): grow upwards from here.
    Bottom(Pixels),
}

/// Where the popup goes, in GPUI's logical screen coordinates.
#[derive(Clone, Copy, Debug)]
pub struct Placement {
    pub x: Pixels,
    pub edge: Edge,
    /// Room on screen; longer content scrolls.
    pub max_height: Pixels,
}

impl Placement {
    pub fn frame(&self, height: Pixels) -> Bounds<Pixels> {
        let height = height.min(self.max_height);
        let y = match self.edge {
            Edge::Top(top) => top,
            Edge::Bottom(bottom) => bottom - height,
        };
        Bounds {
            origin: point(self.x, y),
            size: size(px(PANEL_WIDTH), height),
        }
    }
}
/// A dungeon's respawn alert shows once in this window, however many
/// characters are near it.
const DUNGEON_ALERT_DEDUP: f64 = 60.0;
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(300);
pub(crate) const MAX_RESULTS_SHOWN: usize = 10;

pub struct AppState {
    /// One per tracked character, in `settings.characters` order.
    pub characters: Vec<Model>,
    pub settings: Settings,
    net: UnboundedSender<Command>,
    tray: Option<Tray>,
    pub popup: Option<WindowHandle<Panel>>,
    pub popup_place: Option<Placement>,
    /// Height the popup window was last sized to (avoids resize loops).
    popup_height: Option<Pixels>,
    /// Clicking the tray while the popup is open first deactivates (closes)
    /// it; don't reopen it from that same click.
    pub popup_closed_at: Option<Instant>,
    /// Character picked in the popup's switcher (user id); None = the tray
    /// character. Reset when the popup closes.
    pub popup_character: Option<String>,
    /// The main window (`crate::main_window`).
    pub main: Option<WindowHandle<crate::main_window::MainWindow>>,
    /// Open floating windows by user id (`crate::floating`).
    pub floating: HashMap<String, WindowHandle<crate::floating::FloatingWindow>>,
    /// Open prospecting windows by user id (`crate::prospect_window`).
    pub prospect_windows: HashMap<String, crate::prospect_window::Handle>,
    /// Search (trail id) whose prospecting window the user closed, by
    /// user id: not reopened until the next search.
    pub prospect_dismissed: HashMap<String, String>,
    /// Open DPS meter windows by user id (`crate::dps_window`).
    pub dps_windows: HashMap<String, crate::dps_window::Handle>,
    pub cast_window: Option<crate::cast_window::Handle>,
    /// Characters whose DPS meter the user closed: not reopened until they
    /// leave the dungeon.
    pub dps_dismissed: std::collections::HashSet<String>,
    /// The minimap overlay (`crate::minimap_window`): one, for the first
    /// character that's prospecting (user id, window).
    pub minimap_window: Option<(String, crate::minimap_window::Handle)>,
    /// Unlocked for dragging onto the game's minimap.
    pub minimap_unlocked: bool,
    /// Calibration in progress, and how many markers were shown (each
    /// try puts it somewhere else).
    pub minimap_calibration: Option<crate::core::minimap::Calibration>,
    pub minimap_attempt: u32,
    /// The small minimap window (`crate::minimap_controls`).
    pub minimap_controls_window: Option<crate::minimap_controls::Handle>,
    /// The slayer window (`crate::slayer_window`), and the slayer lookups
    /// last asked of the network (character, kinds).
    pub slayer_window: Option<crate::slayer_window::Handle>,
    slayer_sent: Option<(Option<String>, crate::core::slayer::Picked)>,
    /// Traderun windows (`crate::traderun_window`), one per character
    /// carrying a shipment, and the contracts whose window the user closed
    /// (user id → contract key): not reopened for that contract.
    pub traderun_windows: HashMap<String, crate::traderun_window::Handle>,
    pub traderun_dismissed: HashMap<String, (i64, i64)>,
    /// Traderun routes and the terrain cache.
    pub planner: crate::route_planner::Planner,
    /// "Add character" search open in the main window.
    pub picking: bool,
    pub query: String,
    pub results: Vec<PlayerSummary>,
    pub searching: bool,
    pub search_error: Option<String>,
    search_task: Option<Task<()>>,
    /// Newer GitHub release, shown in the popup.
    pub update: Option<crate::net::api::Release>,
    /// The main window's "Check for updates" (user request).
    pub update_check: UpdateCheck,
    /// Dungeon respawn alerts already shown (dungeon id → when), so
    /// several characters near the same dungeon show it once.
    dungeon_alerts: HashMap<String, f64>,
    /// Dungeon runs' big group alerts (one tracker for every character:
    /// they all see every region's dungeons).
    dungeon_runs: dungeons::DungeonRuns,
    last_debug_line: Option<String>,
}

/// State of a manual update check (main window).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum UpdateCheck {
    Idle,
    Checking,
    UpToDate,
    Failed,
}

/// The character the tray shows (user choice): the worst status, ties go
/// to the first in the list. A loading character counts as a warning.
pub fn tray_index(statuses: &[HealthStatus]) -> Option<usize> {
    // `max_by_key` returns the last maximum; reverse so the first wins.
    statuses.iter().enumerate().rev().max_by_key(|(_, s)| **s).map(|(i, _)| i)
}

impl AppState {
    pub fn new(settings: Settings, net: UnboundedSender<Command>, tray: Option<Tray>) -> Self {
        let characters = settings.characters.iter().map(|c| Model::new(c.user_id.clone(), c.username.clone())).collect();
        let mut state = Self {
            characters,
            settings,
            net,
            tray,
            popup: None,
            popup_place: None,
            popup_height: None,
            popup_closed_at: None,
            popup_character: None,
            main: None,
            floating: HashMap::new(),
            prospect_windows: HashMap::new(),
            prospect_dismissed: HashMap::new(),
            dps_windows: HashMap::new(),
            cast_window: None,
            dps_dismissed: Default::default(),
            minimap_window: None,
            minimap_unlocked: false,
            minimap_calibration: None,
            minimap_attempt: 0,
            minimap_controls_window: None,
            slayer_window: None,
            slayer_sent: None,
            traderun_windows: HashMap::new(),
            traderun_dismissed: HashMap::new(),
            planner: crate::route_planner::Planner::new(),
            picking: false,
            query: String::new(),
            results: Vec::new(),
            searching: false,
            search_error: None,
            search_task: None,
            update: None,
            update_check: UpdateCheck::Idle,
            dungeon_alerts: HashMap::new(),
            dungeon_runs: Default::default(),
            last_debug_line: None,
        };
        state.flush();
        state
    }

    pub fn character(&self, user_id: &str) -> Option<&Model> {
        self.characters.iter().find(|m| m.user_id == user_id)
    }

    /// The open overlays that hide while the game isn't in front
    /// (`overlay::Shown::WithGame`): all but the floating windows.
    pub fn game_overlays(&self) -> Vec<gpui::AnyWindowHandle> {
        use gpui::AnyWindowHandle;
        let mut windows: Vec<AnyWindowHandle> = Vec::new();
        windows.extend(self.prospect_windows.values().map(|&h| AnyWindowHandle::from(h)));
        windows.extend(self.dps_windows.values().map(|&h| AnyWindowHandle::from(h)));
        windows.extend(self.cast_window.map(AnyWindowHandle::from));
        windows.extend(self.minimap_window.as_ref().map(|&(_, h)| AnyWindowHandle::from(h)));
        windows.extend(self.slayer_window.map(AnyWindowHandle::from));
        windows.extend(self.minimap_controls_window.map(AnyWindowHandle::from));
        windows.extend(self.traderun_windows.values().map(|&h| AnyWindowHandle::from(h)));
        windows
    }

    /// The character the slayer window follows (one window, one set of
    /// lookups): the first that's online (unknown counts as online), else
    /// the first.
    pub fn slayer_character(&self) -> Option<&Model> {
        self.characters.iter().find(|m| !m.is_offline).or_else(|| self.characters.first())
    }

    /// Tell the network which character's slayer lookups to run, and for
    /// which kinds, when that changes (none: window off / nothing picked).
    fn sync_slayer(&mut self) {
        let wanted = match self.slayer_character().filter(|_| self.settings.slayer_active()) {
            Some(m) => (Some(m.user_id.clone()), crate::core::slayer::Picked::new(&self.settings.slayer_picks())),
            None => (None, Default::default()),
        };
        if self.slayer_sent.as_ref() != Some(&wanted) {
            let _ = self.net.send(Command::Slayer { user: wanted.0.clone(), picked: wanted.1.clone() });
            self.slayer_sent = Some(wanted);
        }
    }

    /// Status for picking the tray character (loading = warning).
    pub(crate) fn display_status(m: &Model) -> HealthStatus {
        if m.is_loading { HealthStatus::Warning } else { m.monitor.overall() }
    }

    /// The character shown in the tray (worst status).
    pub fn tray_character(&self) -> Option<&Model> {
        let statuses: Vec<_> = self.characters.iter().map(Self::display_status).collect();
        tray_index(&statuses).map(|i| &self.characters[i])
    }

    /// The character shown in the popup: picked in its switcher, else the
    /// tray character.
    pub fn popup_model(&self) -> Option<&Model> {
        self.popup_character.as_deref().and_then(|id| self.character(id)).or_else(|| self.tray_character())
    }

    pub fn handle_net(&mut self, message: Outgoing, cx: &mut Context<Self>) {
        match message {
            Outgoing::Event { user, event } => {
                if let Some(m) = self.characters.iter_mut().find(|m| m.user_id == user) {
                    m.handle(&user, event);
                }
            }
            Outgoing::SearchResults { query, result } => {
                if query.trim() == self.query.trim() {
                    self.searching = false;
                    match result {
                        Ok(players) => {
                            self.results = players;
                            self.search_error = None;
                        }
                        Err(e) => self.search_error = Some(e),
                    }
                }
            }
            Outgoing::UpdateAvailable(release) => self.update = Some(release),
            Outgoing::UpdateChecked(result) => {
                self.update_check = match result {
                    Ok(Some(release)) => {
                        self.update = Some(release);
                        UpdateCheck::Idle
                    }
                    Ok(None) => UpdateCheck::UpToDate,
                    Err(e) => {
                        if std::env::var_os("BITCRAFT_DEBUG").is_some() {
                            eprintln!("update check: {e}");
                        }
                        UpdateCheck::Failed
                    }
                }
            }
            Outgoing::Terrain(fetched) => {
                self.planner.terrain_arrived(fetched);
                crate::route_planner::sync(self, cx);
            }
        }
        self.flush();
        cx.notify();
    }

    /// Send a network command.
    pub fn send(&self, command: Command) {
        let _ = self.net.send(command);
    }

    pub fn tick(&mut self, cx: &mut Context<Self>) {
        for m in &mut self.characters {
            m.tick();
        }
        crate::route_planner::sync(self, cx);
        self.flush();
        cx.notify();
    }

    /// Forward model outputs: network commands, notifications, sounds
    /// (unless the character is muted), tray; save usernames the relay
    /// reported and finished prospecting times.
    fn flush(&mut self) {
        let mut settings_changed = false;
        let now = crate::core::types::now();
        self.dungeon_alerts.retain(|_, at| now - *at < DUNGEON_ALERT_DEDUP);
        for m in &mut self.characters {
            m.dungeons.filter = dungeons::DungeonFilter::new(self.settings.dungeon_range, &self.settings.dungeon_hidden_tiers);
            m.dungeons.lead = self.settings.dungeon_alert_lead as f64;
            m.boss_room_players = self.settings.boss_room_players;
            m.threat_alert_percent = self.settings.threat_alert_percent;
            for command in m.take_commands() {
                let _ = self.net.send(command);
            }
            // Finished prospecting searches' times (only while timing is on).
            for (name, time) in m.prospect_timer.take_finished() {
                if self.settings.prospect_timer {
                    let times = self.settings.prospect_times.entry(name).or_default();
                    times.push(time);
                    let extra = times.len().saturating_sub(crate::settings::PROSPECT_TIMES_KEPT);
                    times.drain(..extra);
                    settings_changed = true;
                }
            }
            let muted = self.settings.character(&m.user_id).is_some_and(|c| c.muted);
            for alert in m.take_alerts() {
                // Once for every character near it.
                if let AlertKind::DungeonRespawned(id) = &alert.kind
                    && self.dungeon_alerts.insert(id.clone(), now).is_some()
                {
                    continue;
                }
                let (show, sound) = alert.kind.allowed(&self.settings, alert.sound);
                if let Some(s) = alert.sound.filter(|_| sound && !muted) {
                    crate::sound::play(s, self.settings.sounds.volume);
                }
                if let Some((title, body)) = alert.notification.filter(|_| show) {
                    notifier::notify(title, body);
                }
            }
            if let Some(c) = self.settings.character_mut(&m.user_id)
                && m.username.is_some()
                && c.username != m.username
            {
                c.username = m.username.clone();
                settings_changed = true;
            }
        }
        if settings_changed {
            self.settings.save();
        }
        self.sync_slayer();
        self.alert_dungeon_runs();
        let several = self.characters.len() > 1;
        if let Some(tray) = &mut self.tray {
            match self.characters.iter().map(Self::display_status).collect::<Vec<_>>().as_slice() {
                [] => tray.update(HealthStatus::Warning.rgb(), Some(0.0), "No character"),
                statuses => {
                    let m = &self.characters[tray_index(statuses).unwrap_or(0)];
                    let (rgb, stamina) = if m.is_loading {
                        (HealthStatus::Warning.rgb(), Some(0.0))
                    } else {
                        (m.monitor.overall().rgb(), m.stamina.fraction())
                    };
                    // Name only with several characters (menu bar space).
                    let label = if several { format!("{}: {}", m.name(), m.label_text()) } else { m.label_text() };
                    tray.update(rgb, stamina, &label);
                }
            }
        }
        // BITCRAFT_DEBUG=1: log label changes (no tray/screenshot needed).
        if std::env::var_os("BITCRAFT_DEBUG").is_some() {
            let line = self.characters.iter().map(debug_line).collect::<Vec<_>>().join("\n");
            if self.last_debug_line.as_deref() != Some(line.as_str()) {
                eprintln!("{line}");
                self.last_debug_line = Some(line);
            }
        }
    }

    /// Where dungeon runs are read from: the first character that's done
    /// loading (every character follows every mirrored region, so their
    /// lists are the same; its position gives the distance).
    fn runs_source(&self) -> Option<&Model> {
        self.characters.iter().find(|m| !m.is_loading)
    }

    /// Dungeons being run in the tracked tiers, biggest group first, with
    /// the distance from the first loaded character (main window list).
    pub fn dungeon_runs(&self) -> Vec<(Dungeon, f64)> {
        let Some(m) = self.runs_source() else { return Vec::new() };
        dungeons::runs(&m.dungeons.tracker.dungeons, &self.settings.dungeon_run_tiers)
            .into_iter()
            .map(|d| {
                let distance = dungeons::distance(&d, m.overworld());
                (d, distance)
            })
            .collect()
    }

    /// Dungeon runs (user request: join a big group): a notification, and
    /// its sound, when a tracked tier's group reaches the size. Not a
    /// character's news, so no name in the title; the sound plays unless
    /// every character is muted. Turned off: forgotten, so turning it on
    /// alerts the big groups already inside.
    fn alert_dungeon_runs(&mut self) {
        if !self.settings.dungeon_runs {
            self.dungeon_runs = Default::default();
            return;
        }
        // Same source as `runs_source` (a field borrow: the tracker is
        // updated next to it).
        let Some(m) = self.characters.iter().find(|m| !m.is_loading) else { return };
        let from = m.overworld();
        let s = &self.settings;
        let big = self.dungeon_runs.update(&m.dungeons.tracker.dungeons, &s.dungeon_run_tiers, s.dungeon_run_players);
        let muted = s.characters.iter().all(|c| c.muted);
        for d in big {
            if s.sounds.dungeon_run && !muted {
                crate::sound::play(Sound::DungeonRun, s.sounds.volume);
            }
            notifier::notify("Dungeon run".into(), run_text(&d, dungeons::distance(&d, from)));
        }
    }

    /// Forget the popup (its window is being removed).
    pub fn popup_closed(&mut self) {
        self.popup = None;
        self.popup_height = None;
        self.popup_closed_at = Some(Instant::now());
        self.popup_character = None;
    }

    pub fn set_query(&mut self, query: String, cx: &mut Context<Self>) {
        self.query = query;
        self.search_error = None;
        let q = self.query.trim().to_string();
        if q.chars().count() < 2 {
            self.results.clear();
            self.searching = false;
            self.search_task = None;
            cx.notify();
            return;
        }
        self.searching = true;
        let timer = cx.background_executor().timer(SEARCH_DEBOUNCE);
        self.search_task = Some(cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, _| {
                if this.query.trim() == q {
                    let _ = this.net.send(Command::Search(q));
                }
            });
        }));
        cx.notify();
    }

    /// Search result picked: add the character (if not tracked yet).
    pub fn add_character(&mut self, player: PlayerSummary, cx: &mut Context<Self>) {
        self.picking = false;
        self.query.clear();
        self.results.clear();
        if self.character(&player.entity_id).is_none() {
            self.settings.characters.push(CharacterSettings {
                user_id: player.entity_id.clone(),
                username: Some(player.username.clone()),
                ..Default::default()
            });
            self.settings.save();
            self.characters.push(Model::new(player.entity_id, Some(player.username)));
            self.flush();
        }
        cx.notify();
    }

    /// Stop tracking a character (its floating window is closed by the
    /// caller, `main_window`).
    /// Ask GitHub for a newer release now; the answer comes back as
    /// `Outgoing::UpdateChecked`.
    pub fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if self.update_check != UpdateCheck::Checking {
            self.update_check = UpdateCheck::Checking;
            let _ = self.net.send(Command::CheckUpdates);
            cx.notify();
        }
    }

    pub fn remove_character(&mut self, user_id: &str, cx: &mut Context<Self>) {
        self.characters.retain(|m| m.user_id != user_id);
        self.settings.characters.retain(|c| c.user_id != user_id);
        self.settings.save();
        self.floating.remove(user_id);
        if self.popup_character.as_deref() == Some(user_id) {
            self.popup_character = None;
        }
        let _ = self.net.send(Command::Untrack(user_id.to_string()));
        self.flush();
        cx.notify();
    }

    /// Nearby dungeons range (main window), small hex tiles; 0 = off.
    pub fn set_dungeon_range(&mut self, range: u32, cx: &mut Context<Self>) {
        self.settings.dungeon_range = range;
        self.settings.save();
        self.flush();
        cx.notify();
    }

    /// Show / hide one dungeon tier (main window), in lists and alerts.
    pub fn toggle_dungeon_tier(&mut self, tier: i64, cx: &mut Context<Self>) {
        let hidden = &mut self.settings.dungeon_hidden_tiers;
        match hidden.iter().position(|t| *t == tier) {
            Some(i) => {
                hidden.remove(i);
            }
            None => {
                hidden.push(tier);
                hidden.sort();
            }
        }
        self.settings.save();
        self.flush();
        cx.notify();
    }

    /// Tiers for the filter: every tier among the tracked characters'
    /// dungeons, plus hidden ones (so they can be shown again).
    pub fn dungeon_tiers(&self) -> Vec<i64> {
        let mut tiers: std::collections::BTreeSet<i64> = self.characters.iter().flat_map(|m| m.dungeons.tiers()).collect();
        tiers.extend(self.settings.dungeon_hidden_tiers.iter().copied());
        tiers.into_iter().collect()
    }

    /// Seconds before a dungeon respawns to alert (main window); 0 = when
    /// it opens.
    pub fn set_dungeon_alert_lead(&mut self, lead: u32, cx: &mut Context<Self>) {
        self.settings.dungeon_alert_lead = lead;
        self.settings.save();
        self.flush();
        cx.notify();
    }

    pub fn toggle_muted(&mut self, user_id: &str, cx: &mut Context<Self>) {
        if let Some(c) = self.settings.character_mut(user_id) {
            c.muted = !c.muted;
            self.settings.save();
        }
        cx.notify();
    }
}

/// "42 players in Araknir Den (T7) · Region 17 · 3,200 tiles away".
pub fn run_text(d: &Dungeon, distance: f64) -> String {
    let n = d.players.unwrap_or(0);
    let who = if n == 1 { "1 player".to_string() } else { format!("{n} players") };
    let tier = d.tier.map_or(String::new(), |t| format!(" (T{t})"));
    let mut text = format!("{who} in {}{tier}", d.name);
    if let Some(r) = d.region {
        text.push_str(&format!(" · Region {r}"));
    }
    if let Some(far) = dungeons::distance_string(distance) {
        text.push_str(&format!(" · {far} away"));
    }
    text
}

/// `BITCRAFT_DEBUG=1` status line for one character.
fn debug_line(m: &Model) -> String {
    let line = format!(
        "{} [{:?}] {} | offline {} sat_max {} | stamina {:?}/{:?} | relay {:?} | plants {} | passive {} | crafts {} | food {}",
        m.name(),
        m.monitor.overall(),
        m.label_text(),
        m.is_offline,
        m.satiation.max,
        m.stamina.stamina,
        m.stamina.max,
        m.relay_state,
        m.plants.tiers.iter().map(|t| t.total).sum::<usize>(),
        m.passive.crafts.len(),
        m.crafts.crafts.len(),
        m.food.as_ref().map_or("?".to_string(), |f| format!(
            "{} regen_left={:?}",
            f.summary(m.now),
            f.regen_ends_at(m.now).map(|e| (e - m.now) as i64)
        )),
    );
    let texts = |list: Vec<Badge>| {
        list.iter()
            .map(|b| format!("{}:{:?} ({})", b.text(), b.state, b.tooltip(m.now).replace('\n', " · ")))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let gather = m.active_gather().map_or("-".to_string(), |g| {
        format!("{} skill {:?} {:?} {:?}/{:?}", g.name, g.skill, g.bar(m.now).map(|b| b.1), g.health, g.max_health)
    });
    let placeables = Category::ALL
        .into_iter()
        .filter_map(|c| {
            let list = m.placeables.in_category(c);
            (!list.is_empty()).then(|| format!(" {} [{}]", c.key(), texts(badges::placeables(&list, m.now))))
        })
        .collect::<String>();
    format!(
        "{line} | gather {gather} | badges plants [{}] passive [{}] crafts [{}] dungeons [{}]{placeables}",
        texts(badges::plants(&m.plants.plants, m.now)),
        texts(badges::passive(&m.passive.crafts, m.now, &m.claims())),
        texts(badges::crafts(&m.crafts.sorted(), m.now, m.crafts.active_window, &m.claims())),
        texts(badges::dungeons(&m.nearby_dungeons(), m.now)),
    )
}

// MARK: - Panel

pub struct Panel {
    state: Entity<AppState>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Panel {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            // Close when clicking elsewhere (like a menu bar popover).
            // Linux only: on macOS/Windows the popup doesn't take focus
            // (and AppKit gives a non-activating panel key status briefly
            // on its own), so clicks elsewhere are detected by
            // `main::watch_outside_clicks` instead.
            cx.observe_window_activation(window, |this, window, cx| {
                if !crate::platform::NON_ACTIVATING_POPUP && !window.is_window_active() {
                    this.state.update(cx, |s, _| s.popup_closed());
                    window.remove_window();
                }
            }),
        ];
        Self {
            state,
            focus,
            _subscriptions: subscriptions,
        }
    }

    /// Escape closes the popup (while it has focus: Linux, or after a
    /// click on it).
    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            self.state.update(cx, |s, cx| {
                s.popup_closed();
                cx.notify();
            });
            window.remove_window();
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Theme {
    pub bg: Rgba,
    pub text: Rgba,
    pub secondary: Rgba,
    pub border: Rgba,
    pub track: Rgba,
    pub hover: Rgba,
    /// Main window sidebar background.
    pub sidebar: Rgba,
    /// Selected sidebar item; hover of buttons on a hover-colored surface.
    pub selected: Rgba,
}

impl Theme {
    pub fn for_appearance(appearance: WindowAppearance) -> Self {
        match appearance {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Self {
                bg: rgb(0x242426),
                text: rgb(0xf2f2f2),
                secondary: rgb(0xa8a8ad),
                border: rgb(0x3a3a3c),
                track: rgb(0x3a3a3c),
                hover: rgb(0x343438),
                sidebar: rgb(0x1c1c1e),
                selected: rgb(0x3a3a3e),
            },
            _ => Self {
                bg: rgb(0xf7f7f7),
                text: rgb(0x1c1c1e),
                secondary: rgb(0x636366),
                border: rgb(0xd8d8dc),
                track: rgb(0xe0e0e4),
                hover: rgb(0xeaeaee),
                sidebar: rgb(0xececef),
                selected: rgb(0xdcdce0),
            },
        }
    }
}

pub(crate) fn status_color(status: HealthStatus) -> Rgba {
    rgb(status.rgb())
}

pub use crate::core::types::duration_string;
pub(crate) use crate::core::types::group_thousands;

pub(crate) fn dot(color: impl Into<Hsla>, size: f32) -> impl IntoElement {
    div()
        .size(px(size))
        .flex_none()
        .rounded_full()
        .bg(color.into())
}

/// Gather bar (resource health / fishing spot time): green, so it reads
/// differently from the blue craft bar.
pub(crate) const GATHER_RGB: u32 = 0x34c759;

pub(crate) fn bar(fraction: f64, color: Rgba, theme: Theme) -> impl IntoElement {
    div()
        .flex_1()
        .min_w(px(40.0))
        .h(px(6.0))
        .rounded_full()
        .bg(theme.track)
        .child(
            div()
                .h_full()
                .rounded_full()
                .bg(color)
                .w(relative(fraction.clamp(0.0, 1.0) as f32)),
        )
}

/// Colored "type + tier" pills (see `core::badges`), wrapping.
pub(crate) fn badges(id: &'static str, list: &[Badge], now: f64, theme: Theme) -> impl IntoElement {
    // More than one tier: a row per tier with a "T2" heading, and the
    // badges without the tier.
    let rows = badges::by_tier(list);
    div()
        .flex()
        .flex_col()
        .gap_1()
        .children(
            rows.into_iter()
                .enumerate()
                .map(move |(r, (heading, items))| {
                    let grouped = heading.is_some();
                    div()
                        .flex()
                        .items_start()
                        .gap_1p5()
                        .children(heading.map(|tier| {
                            div()
                                .w(px(22.0))
                                .flex_none()
                                .pt_0p5()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.secondary)
                                .child(tier.map_or("–".to_string(), |t| format!("T{t}")))
                        }))
                        .child(badge_wrap(id, r, &items, grouped, now, theme))
                }),
        )
}

/// One wrapping row of badges. `grouped`: under a tier heading, so the
/// badges leave out the tier. `row` keeps element ids unique.
pub(crate) fn badge_wrap(
    id: &'static str,
    row: usize,
    items: &[Badge],
    grouped: bool,
    now: f64,
    theme: Theme,
) -> impl IntoElement {
    div().flex_1().flex().flex_wrap().gap_1().children(
        items
            .iter()
            .enumerate()
            .map(|(i, b)| pill(b, (id, row * 1000 + i), grouped, now, theme)),
    )
}

/// Badges of things finishing within this many seconds pulse (user request).
pub(crate) const PULSE_WITHIN: f64 = 10.0;

/// Red = action needed, orange = running, gray = idle, green = done.
pub(crate) fn badge_color(state: BadgeState) -> Rgba {
    match state {
        BadgeState::Action => status_color(HealthStatus::Alert),
        BadgeState::Processing => status_color(HealthStatus::Warning),
        BadgeState::Idle => rgb(0x8e8e93),
        BadgeState::Finished => status_color(HealthStatus::Healthy),
    }
}

fn pill(b: &Badge, id: (&'static str, usize), grouped: bool, now: f64, theme: Theme) -> AnyElement {
    let pulse = b.ends_soon(now, PULSE_WITHIN);
    let tip: SharedString = b.tooltip(now).into();
    let color = badge_color(b.state);
    let mut tint = color;
    tint.a = 0.18;
    let pill = div()
        .flex()
        .items_center()
        .gap_1()
        .px_1p5()
        .rounded_md()
        .bg(tint)
        .border_1()
        .border_color(color)
        .text_xs()
        .text_color(theme.text)
        .child(dot(color, 6.0))
        .child(if grouped { b.short_text() } else { b.text() })
        .id(id.clone())
        .when(!tip.is_empty(), |d| {
            d.tooltip(move |_, cx| {
                cx.new(|_| Tooltip {
                    text: tip.clone(),
                    theme,
                })
                .into()
            })
        });
    if pulse {
        pill.with_animation(
            (SharedString::from(format!("pulse-{}", id.0)), id.1),
            Animation::new(Duration::from_millis(1400))
                .repeat()
                .with_easing(pulsating_between(0.35, 1.0)),
            |el, t| el.opacity(t),
        )
        .into_any_element()
    } else {
        pill.into_any_element()
    }
}

/// Hover text (badges, floating window food row).
pub(crate) struct Tooltip {
    /// One line per `\n`.
    pub text: SharedString,
    pub theme: Theme,
}

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(self.theme.bg)
            .border_1()
            .border_color(self.theme.border)
            .shadow_md()
            .text_xs()
            .text_color(self.theme.text)
            .flex()
            .flex_col()
            .children(
                self.text
                    .split('\n')
                    .map(|line| div().child(line.to_string())),
            )
    }
}

pub(crate) fn section_title(title: &str) -> impl IntoElement {
    div()
        .font_weight(FontWeight::SEMIBOLD)
        .child(title.to_string())
}

pub(crate) fn divider(theme: Theme) -> impl IntoElement {
    div().h(px(1.0)).w_full().bg(theme.border)
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let state = self.state.read(cx);
        let selected = state.popup_model();

        let mut body: Vec<AnyElement> = Vec::new();
        let (header_color, live, title) = match selected {
            Some(m) => (
                status_color(AppState::display_status(m)),
                match m.relay_state {
                    RelayState::Live => "Connected",
                    RelayState::Off | RelayState::Connecting => "Connecting…",
                    RelayState::Disconnected => "Disconnected",
                    RelayState::Unavailable(_) => "Relay unavailable",
                },
                m.name(),
            ),
            None => (status_color(HealthStatus::Warning), "", "BitCraft Tracker".to_string()),
        };
        body.push(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(dot(header_color, 12.0))
                .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(14.0)).child(title))
                .child(div().flex_1())
                .child(div().text_xs().text_color(theme.secondary).child(live))
                .into_any_element(),
        );
        // Several characters: pick which one the popup shows (user choice:
        // one at a time; starts on the tray's, the worst status).
        if state.characters.len() > 1 {
            let current = selected.map(|m| m.user_id.clone());
            body.push(self.switcher(state, current.as_deref(), theme).into_any_element());
        }

        match selected {
            None => body.push(
                div()
                    .h(px(60.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(theme.secondary)
                    .child("No characters. Add one in Settings.")
                    .into_any_element(),
            ),
            Some(m) if m.is_loading => body.push(
                div()
                    .h(px(60.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(theme.secondary)
                    .child(format!("Loading {}…", m.name()))
                    .into_any_element(),
            ),
            Some(m) => {
                body.push(self.reports(m, theme).into_any_element());
                body.push(divider(theme).into_any_element());
                body.push(self.stats(m, theme).into_any_element());
                if !m.plants.tiers.is_empty() {
                    body.push(divider(theme).into_any_element());
                    body.push(self.plants(m, theme).into_any_element());
                }
                if !m.passive.has_loaded {
                    body.push(divider(theme).into_any_element());
                    body.push(
                        div()
                            .flex()
                            .items_center()
                            .child(section_title("Passive crafts"))
                            .child(div().flex_1())
                            .child(div().text_xs().text_color(theme.secondary).child("Loading…"))
                            .into_any_element(),
                    );
                } else if !m.passive.crafts.is_empty() {
                    body.push(divider(theme).into_any_element());
                    body.push(self.passive(m, theme).into_any_element());
                }
                if let Some(gather) = m.active_gather() {
                    body.push(divider(theme).into_any_element());
                    body.push(self.gathering(gather, m.now, theme).into_any_element());
                }
                let crafts = m.crafts.sorted();
                if !crafts.is_empty() {
                    body.push(divider(theme).into_any_element());
                    body.push(self.crafts(&crafts, m, theme).into_any_element());
                }
                let nearby = m.nearby_dungeons();
                if !nearby.is_empty() {
                    body.push(divider(theme).into_any_element());
                    body.push(self.dungeons(&nearby, m.now, theme).into_any_element());
                }
            }
        }

        if let Some(release) = &state.update {
            body.push(divider(theme).into_any_element());
            body.push(update_row(release, theme).into_any_element());
        }
        body.push(divider(theme).into_any_element());
        body.push(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1())
                // Characters, floating windows and sounds live in the main
                // window; this brings it up.
                .child({
                    let st = self.state.clone();
                    button("settings", "Settings", theme).on_click(move |_, window, cx: &mut App| {
                        crate::main_window::show(&st, cx);
                        st.update(cx, |s, _| s.popup_closed());
                        window.remove_window();
                    })
                })
                .child(button("quit", "Quit", theme).on_click(|_, _, cx: &mut App| cx.quit()))
                .into_any_element(),
        );

        let place = state.popup_place;
        let max_height = place.map_or(px(600.0), |p| p.max_height);
        let fit_state = self.state.clone();
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .size_full()
            .flex()
            .flex_col()
            // Anchored at the bottom: keep the panel at the window's bottom.
            .when(
                matches!(place.map(|p| p.edge), Some(Edge::Bottom(_))),
                |d| d.justify_end(),
            )
            // Size the window to the panel once laid out (content changes,
            // e.g. opening the character search, refit it).
            .on_children_prepainted(move |bounds, window, cx| {
                let Some(panel) = bounds.first() else { return };
                fit_window(&fit_state, panel.size.height, window, cx);
            })
            .child(
                div()
                    .id("panel")
                    .w_full()
                    // Natural height (no shrinking to the current window),
                    // so growing content is measured and the window follows.
                    .flex_none()
                    .max_h(max_height)
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .bg(theme.bg)
                    .border_1()
                    .border_color(theme.border)
                    .rounded_lg()
                    .text_size(px(13.0))
                    .text_color(theme.text)
                    .children(body),
            )
    }
}

/// Resize/move the popup window so it's exactly as tall as the panel.
fn fit_window(state: &Entity<AppState>, height: Pixels, window: &mut Window, cx: &mut App) {
    let (place, current) = {
        let s = state.read(cx);
        (
            s.popup_place,
            s.popup_height.unwrap_or(window.bounds().size.height),
        )
    };
    let Some(place) = place else { return };
    let height = height.min(place.max_height).ceil();

    if (height - current).abs() < px(1.0) {
        return;
    }
    state.update(cx, |s, _| s.popup_height = Some(height));
    crate::platform::set_window_frame(window, place.frame(height), cx);
}

pub(crate) fn button(id: &'static str, label: &str, theme: Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_2()
        .py_0p5()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .cursor_pointer()
        .hover(move |s| s.bg(theme.hover))
        .child(label.to_string())
}

/// "Update available" row; Download opens the release page.
pub(crate) fn update_row(release: &crate::net::api::Release, theme: Theme) -> impl IntoElement {
        let url = release.html_url.clone();
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(dot(status_color(HealthStatus::Healthy), 8.0))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child("Update available"),
            )
            .child(
                div()
                    .text_color(theme.secondary)
                    .child(release.tag_name.clone()),
            )
            .child(div().flex_1())
            .child(
                button("update", "Download", theme)
                    .on_click(move |_, _, cx: &mut App| cx.open_url(&url)),
            )
}

impl Panel {
    /// One pill per character (status dot + name); click to show it.
    fn switcher(&self, state: &AppState, current: Option<&str>, theme: Theme) -> impl IntoElement {
        div().flex().flex_wrap().gap_1().children(state.characters.iter().enumerate().map(|(i, m)| {
            let selected = current == Some(m.user_id.as_str());
            let st = self.state.clone();
            let id = m.user_id.clone();
            div()
                .id(("switch", i))
                .flex()
                .items_center()
                .gap_1p5()
                .px_2()
                .py_0p5()
                .rounded_md()
                .border_1()
                .border_color(if selected { theme.text } else { theme.border })
                .when(selected, |d| d.bg(theme.hover).font_weight(FontWeight::MEDIUM))
                .cursor_pointer()
                .hover(move |s| s.bg(theme.hover))
                .child(dot(status_color(AppState::display_status(m)), 7.0))
                .child(m.name())
                .on_click(move |_, _, cx: &mut App| {
                    st.update(cx, |s, cx| {
                        s.popup_character = Some(id.clone());
                        cx.notify();
                    })
                })
        }))
    }

    fn reports(&self, m: &Model, theme: Theme) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .children(m.monitor.sorted_reports().into_iter().map(move |r| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(dot(status_color(r.status), 8.0))
                    .child(div().font_weight(FontWeight::MEDIUM).child(r.source))
                    .child(div().text_color(theme.secondary).child(r.message))
            }))
    }

    fn stats(&self, m: &Model, theme: Theme) -> impl IntoElement {
        let stamina_text = match m.stamina.stamina {
            Some(s) => format!(
                "{} / {}",
                s as i64,
                m.stamina.max.map_or("?".into(), |x| (x as i64).to_string())
            ),
            None => "–".into(),
        };
        let satiation_text = match m.satiation.satiation {
            Some(s) => format!("{} / {}", s as i64, m.satiation.max as i64),
            None => "–".into(),
        };
        let low = m.satiation.is_low();
        let satiation_color = status_color(if low {
            HealthStatus::Alert
        } else {
            HealthStatus::Healthy
        });
        let last_gain = match m.experience.last_gain_at {
            Some(t) => {
                let ago = duration_string(m.now - t);
                if m.experience.last_gain_amount > 0 {
                    format!("+{} {ago} ago", m.experience.last_gain_amount)
                } else {
                    format!("{ago} ago")
                }
            }
            None => "–".into(),
        };
        let row = move |label: &str, value: AnyElement| {
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .w(px(72.0))
                        .flex_none()
                        .text_color(theme.secondary)
                        .child(label.to_string()),
                )
                .child(div().flex_1().flex().items_center().gap_2().child(value))
        };
        let with_bar = |fraction: f64, color: Rgba, text: String, text_color: Rgba| {
            div()
                .flex_1()
                .flex()
                .items_center()
                .gap_2()
                .child(bar(fraction, color, theme))
                .child(div().flex_none().text_color(text_color).child(text))
                .into_any_element()
        };
        // Food: bar of the regen buff's time left; buff summary below it.
        // Only known via the relay ("–" until then); orange under 5 min,
        // full red bar + "None" when out.
        let food_bar = match &m.food {
            None => div()
                .text_color(theme.secondary)
                .child("–")
                .into_any_element(),
            Some(food) => match food.regen_ends_at(m.now) {
                Some(end) => with_bar(
                    food.regen_fraction(m.now).unwrap_or(0.0),
                    rgb(food_rgb(end - m.now)),
                    duration_string(end - m.now),
                    theme.text,
                ),
                None => with_bar(
                    1.0,
                    status_color(HealthStatus::Alert),
                    "None".into(),
                    status_color(HealthStatus::Alert),
                ),
            },
        };
        let food_summary = m
            .food
            .as_ref()
            .map(|f| f.summary(m.now))
            .filter(|s| !s.is_empty());
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(row(
                "Stamina",
                with_bar(
                    m.stamina.fraction().unwrap_or(0.0),
                    rgb(stamina_rgb(m.stamina.fraction().unwrap_or(1.0))),
                    stamina_text,
                    theme.text,
                ),
            ))
            .child(row("Food", food_bar))
            .children(food_summary.map(|summary| {
                row(
                    "",
                    div()
                        .text_xs()
                        .text_color(theme.secondary)
                        .child(summary)
                        .into_any_element(),
                )
            }))
            .child(row(
                "Satiation",
                with_bar(
                    m.satiation.fraction().unwrap_or(0.0),
                    satiation_color,
                    satiation_text,
                    if low {
                        status_color(HealthStatus::Alert)
                    } else {
                        theme.text
                    },
                ),
            ))
            .child(row(
                "Total XP",
                div()
                    .child(m.experience.total.map_or("–".into(), group_thousands))
                    .into_any_element(),
            ))
            .child(row(
                "Last skill",
                div()
                    .child(m.experience.last_skill_name().unwrap_or_else(|| "–".into()))
                    .into_any_element(),
            ))
            .child(row("Last gain", div().child(last_gain).into_any_element()))
    }

    fn plants(&self, m: &Model, theme: Theme) -> impl IntoElement {
        let now = m.now;
        let time_left = move |tier: &TierSummary| match tier.all_grown_at() {
            None => "–".to_string(),
            Some(end) if end <= now => "any moment".into(),
            Some(end) => format!(
                "{}{} left",
                if tier.is_estimate { "~" } else { "" },
                duration_string(end - now)
            ),
        };
        let need_row = |label: &str, color: u32, count: fn(&TierSummary) -> usize| {
            let tiers: Vec<String> = m
                .plants
                .tiers
                .iter()
                .filter(|t| count(t) > 0)
                .map(|t| format!("T{} ×{}", t.tier, count(t)))
                .collect();
            (!tiers.is_empty()).then(|| {
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(dot(rgb(color), 7.0))
                    .child(label.to_string())
                    .child(div().flex_1())
                    .child(div().text_color(theme.secondary).child(tiers.join(", ")))
            })
        };
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(section_title("Plants"))
            .child(badges(
                "plant-badge",
                &badges::plants(&m.plants.plants, m.now),
                m.now,
                theme,
            ))
            .children(m.plants.growing_tiers().into_iter().map(move |tier| {
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(format!("T{}", tier.tier)),
                    )
                    .child(
                        div()
                            .text_color(theme.secondary)
                            .child(format!("{} growing", tier.growing)),
                    )
                    .child(div().flex_1())
                    .child(time_left(&tier))
            }))
            .children(need_row("Needs fertilizer", 0xff9500, |t| {
                t.needs_fertilizer
            }))
            .children(need_row("Needs water", 0x0a84ff, |t| t.needs_water))
            .children(need_row("Ready to harvest", 0x34c759, |t| t.grown))
    }

    fn passive(&self, m: &Model, theme: Theme) -> impl IntoElement {
        let now = m.now;
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(section_title("Passive crafts"))
            .child(badges(
                "passive-badge",
                &badges::passive(&m.passive.crafts, now, &m.claims()),
                now,
                theme,
            ))
            .children(m.passive.groups(now).into_iter().map(move |g| {
                let status = if g.running == 0 {
                    "Ready".to_string()
                } else {
                    match g.all_done_at.filter(|_| !g.has_unknown_end) {
                        None => "Running".into(),
                        Some(end) if end <= now => "any moment".into(),
                        Some(end) => format!("{} left", duration_string(end - now)),
                    }
                };
                let mut detail = vec![g.building.clone()];
                if g.running > 0 {
                    detail.push(format!("{} running", g.running));
                }
                if g.ready > 0 {
                    detail.push(format!("{} ready to collect", g.ready));
                }
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .child(div().font_weight(FontWeight::MEDIUM).child(g.name.clone()))
                            .child(div().flex_1())
                            .child(
                                div()
                                    .text_color(if g.running == 0 {
                                        status_color(HealthStatus::Healthy)
                                    } else {
                                        theme.secondary
                                    })
                                    .child(status),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.secondary)
                            .child(detail.join(" · ")),
                    )
            }))
    }

    /// The resource being gathered, like a craft row: name, value (health
    /// %, or a fishing spot's time left), bar, and the details below.
    fn gathering(&self, g: &Gather, now: f64, theme: Theme) -> impl IntoElement {
        let (fraction, text) = g.bar(now).unwrap_or((0.0, String::new()));
        let mut details: Vec<String> = Vec::new();
        if let Some(skill) = g.skill.map(Skill::name_for) {
            details.push(skill);
        }
        if let Some(t) = g.tier {
            details.push(format!("T{t}"));
        }
        if let Some((left, earned)) = g.attempts {
            details.push(format!("{left} / {earned} attempts"));
        } else if let (Some(h), Some(max)) = (g.health, g.max_health) {
            details.push(format!(
                "{} / {}",
                group_thousands(h as i64),
                group_thousands(max as i64)
            ));
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(section_title("Gathering"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(div().font_weight(FontWeight::MEDIUM).child(g.name.clone()))
                            .child(div().flex_1())
                            .child(text),
                    )
                    .child(div().flex().child(bar(fraction, rgb(GATHER_RGB), theme)))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.secondary)
                            .child(details.join(" · ")),
                    ),
            )
    }

    /// Dungeons within range (user request), nearest first: name, open /
    /// time until it reopens, a bar while collapsed, and distance, players
    /// inside or "Cleared" below.
    fn dungeons(&self, list: &[(Dungeon, f64)], now: f64, theme: Theme) -> impl IntoElement {
        div().flex().flex_col().gap_2().child(section_title("Nearby dungeons")).children(list.iter().map(|(d, distance)| {
            let status = if d.is_open() {
                "Open".to_string()
            } else {
                match d.opens_at() {
                    Some(end) if end > now => format!("opens in {}", duration_string(end - now)),
                    Some(_) => "any moment".into(),
                    None => "Closed".into(),
                }
            };
            let mut details: Vec<String> = d.tier.map(|t| format!("T{t}")).into_iter().chain(dungeons::distance_string(*distance)).collect();
            if let Some(at) = d.collapses_at.filter(|_| !d.collapsed) {
                details.push(if at > now { format!("cleared, collapses in {}", duration_string(at - now)) } else { "cleared".into() });
            }
            if let Some(n) = d.players.filter(|n| *n > 0) {
                details.push(format!("{n} inside"));
            }
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .font_weight(FontWeight::MEDIUM)
                                .child(d.name.clone()),
                        )
                        .child(div().flex_none().text_color(badge_color(if d.is_open() { BadgeState::Finished } else { BadgeState::Processing })).child(status)),
                )
                .children(d.respawn_progress(now).map(|f| div().flex().child(bar(f, badge_color(BadgeState::Processing), theme))))
                .child(div().text_xs().text_color(theme.secondary).child(details.join(" · ")))
        }))
    }

    fn crafts(&self, crafts: &[Craft], m: &Model, theme: Theme) -> impl IntoElement {
        let now = m.now;
        let window = m.crafts.active_window;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(section_title("Crafts"))
            .child(badges(
                "craft-badge",
                &badges::crafts(crafts, now, window, &m.claims()),
                now,
                theme,
            ))
            .child(craft_rows(crafts, now, window, theme))
    }
}

/// Each craft: name, Paused/Done, percent, bar, "building · progress /
/// total" (popup Crafts section, main window cards).
pub(crate) fn craft_rows(crafts: &[Craft], now: f64, window: f64, theme: Theme) -> impl IntoElement {
    div().flex().flex_col().gap_2().children(crafts.iter().cloned().map(move |c| {
        let status = if c.is_complete() {
            Some("Done")
        } else if c.last_progress_at.is_none_or(|t| now - t > window) {
            Some("Paused")
        } else {
            None
        };
        div()
            .flex()
            .flex_col()
            .gap_0p5()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_weight(FontWeight::MEDIUM)
                            .child(c.name.clone()),
                    )
                    .children(status.map(|s| div().flex_none().text_color(theme.secondary).child(s)))
                    .child(div().flex_none().child(c.percent_string())),
            )
            .child(div().flex().child(bar(c.fraction(), rgb(0x0a84ff), theme)))
            .child(div().text_xs().text_color(theme.secondary).child(format!(
                "{} · {} / {}",
                c.building.clone().unwrap_or_default(),
                group_thousands(c.progress),
                group_thousands(c.total)
            )))
    }))
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_shows_worst_character_first_on_ties() {
        use HealthStatus::*;
        assert_eq!(tray_index(&[]), None);
        assert_eq!(tray_index(&[Healthy, Alert, Warning]), Some(1));
        assert_eq!(tray_index(&[Warning, Healthy, Warning]), Some(0));
        assert_eq!(tray_index(&[Healthy, Healthy]), Some(0));
    }

    #[test]
    fn coarse_durations() {
        assert_eq!(duration_string(42.0), "42s");
        assert_eq!(duration_string(60.0), "1m");
        assert_eq!(duration_string(252.0), "5m");
        assert_eq!(duration_string(3599.0), "1h 00m");
        assert_eq!(duration_string(3900.0), "1h 05m");
    }
}
