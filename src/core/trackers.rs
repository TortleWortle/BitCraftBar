//! Trackers collect data; rules that combine sources live in `ActivityCheck`.
//! Same behavior as the Swift app (see AGENTS.md "Status rules").

use std::collections::{BTreeMap, HashMap, HashSet};

use super::skill::Skill;
use super::status::{HealthStatus, StatusMonitor};
use super::types::{CraftInfo, PassiveCraft, Plant, Site};

// MARK: - Experience

/// One XP gain, for the compact floating window's in-game style "32 EXP"
/// drops.
#[derive(Clone, Debug, PartialEq)]
pub struct XpDrop {
    /// Unique per drop (animation id).
    pub id: u64,
    pub skill_id: i64,
    pub amount: i64,
    pub at: f64,
}

#[derive(Default)]
pub struct ExperienceTracker {
    /// Latest gains, oldest first (at most `MAX_DROPS`).
    pub drops: Vec<XpDrop>,
    next_drop_id: u64,
    pub last_gain_at: Option<f64>,
    /// Last gain per skill (attributes craft progress to the player).
    gain_by_skill: HashMap<i64, f64>,
    pub last_gain_amount: i64,
    /// Skill with the largest increase in the latest gain.
    pub last_skill_id: Option<i64>,
    pub total: Option<i64>,
    stacks: HashMap<i64, i64>,
}

impl ExperienceTracker {
    pub const MAX_DROPS: usize = 3;

    pub fn last_gain_in(&self, skill: i64) -> Option<f64> {
        self.gain_by_skill.get(&skill).copied()
    }

    pub fn last_skill_name(&self) -> Option<String> {
        self.last_skill_id.map(Skill::name_for)
    }

    /// `stacks`: (skill id, quantity). The first list is the relay's
    /// snapshot (baseline, not a gain); the skill is known from the first
    /// gain on.
    pub fn handle(&mut self, stacks: &[(i64, i64)], now: f64) {
        let new: HashMap<i64, i64> = stacks.iter().copied().fold(HashMap::new(), |mut m, (k, v)| {
            let e = m.entry(k).or_insert(v);
            *e = (*e).max(v);
            m
        });
        let gained: i64 = if self.stacks.is_empty() {
            0
        } else {
            let per_skill: Vec<(i64, i64)> = new
                .iter()
                .filter_map(|(skill, q)| {
                    let delta = q - self.stacks.get(skill).copied().unwrap_or(0);
                    (delta > 0).then_some((*skill, delta))
                })
                .collect();
            for (skill, _) in &per_skill {
                self.gain_by_skill.insert(*skill, now);
            }
            let gained = per_skill.iter().map(|(_, d)| d).sum();
            if gained > 0 {
                self.last_gain_amount = gained;
                let top = per_skill.iter().max_by_key(|(_, d)| *d).copied();
                self.last_skill_id = top.map(|(s, _)| s);
                // One drop per update: the skill with the largest gain.
                if let Some((skill_id, amount)) = top {
                    self.next_drop_id += 1;
                    self.drops.push(XpDrop { id: self.next_drop_id, skill_id, amount, at: now });
                    let excess = self.drops.len().saturating_sub(Self::MAX_DROPS);
                    self.drops.drain(..excess);
                }
            }
            gained
        };
        self.total = Some(new.values().sum());
        self.stacks = new;
        if gained > 0 {
            self.last_gain_at = Some(now);
        }
    }

    pub fn has_gained(&self, window: f64, now: f64) -> bool {
        self.last_gain_at.is_some_and(|t| now - t <= window)
    }
}

// MARK: - Stamina

pub struct StaminaTracker {
    pub stamina: Option<f64>,
    pub max: Option<f64>,
    pub last_regen_at: Option<f64>,
    pub last_drain_at: Option<f64>,
    /// Times stamina went up since it was last spent (the current regen
    /// streak). A single tick between actions isn't resting.
    regen_streak: Vec<f64>,
    /// From the stats API / live `character_stats_state`.
    pub reported_max: Option<f64>,
    samples: Vec<(f64, f64)>,
    max_window: f64,
}

impl Default for StaminaTracker {
    fn default() -> Self {
        Self {
            stamina: None,
            max: None,
            last_regen_at: None,
            last_drain_at: None,
            regen_streak: Vec::new(),
            reported_max: None,
            samples: Vec::new(),
            max_window: 10.0 * 60.0,
        }
    }
}

impl StaminaTracker {
    pub fn fraction(&self) -> Option<f64> {
        let (s, m) = (self.stamina?, self.max?);
        (m > 0.0).then(|| (s / m).clamp(0.0, 1.0))
    }

    /// Only trusted with the relay max (the fallback estimate equals the
    /// current value while regenerating).
    pub fn is_at_least(&self, fraction: f64) -> bool {
        match (self.stamina, self.reported_max) {
            (Some(s), Some(m)) => s >= m * fraction - 0.01,
            _ => false,
        }
    }

    pub fn handle(&mut self, value: f64, now: f64) {
        if let Some(old) = self.stamina {
            if value > old {
                self.last_regen_at = Some(now);
                self.regen_streak.push(now);
            } else if value < old {
                self.last_drain_at = Some(now);
                self.regen_streak.clear();
            }
        }
        self.stamina = Some(value);
        self.samples.push((now, value));
        self.update_max(now);
    }

    /// Went up within `window` and hasn't been spent since.
    pub fn is_regenerating(&self, window: f64, now: f64) -> bool {
        let Some(regen) = self.last_regen_at else { return false };
        now - regen <= window && self.last_drain_at.is_none_or(|drain| regen > drain)
    }

    /// Stamina increases after `time` without being spent since.
    pub fn regen_ticks_since(&self, time: f64) -> usize {
        self.regen_streak.iter().filter(|t| **t > time).count()
    }

    pub fn set_reported_max(&mut self, value: Option<f64>, now: f64) {
        self.reported_max = value.filter(|v| *v > 0.0);
        self.update_max(now);
    }

    pub fn tick(&mut self, now: f64) {
        self.update_max(now);
    }

    fn update_max(&mut self, now: f64) {
        let window = self.max_window;
        self.samples.retain(|(t, _)| now - t <= window);
        self.max = match self.reported_max {
            // The API can lag behind gear changes; never show over 100%.
            Some(m) => Some(m.max(self.stamina.unwrap_or(0.0))),
            // Updates stop at full, so include the current value.
            None => self.samples.iter().map(|(_, v)| *v).chain(self.stamina).reduce(f64::max),
        };
    }
}

// MARK: - Satiation

pub struct SatiationTracker {
    pub satiation: Option<f64>,
    pub max: f64,
    pub alert_threshold: f64,
}

impl Default for SatiationTracker {
    fn default() -> Self {
        Self { satiation: None, max: 100.0, alert_threshold: 15.0 }
    }
}

impl SatiationTracker {
    pub const SOURCE: &'static str = "Satiation";

    pub fn fraction(&self) -> Option<f64> {
        let s = self.satiation?;
        (self.max > 0.0).then(|| (s / self.max).clamp(0.0, 1.0))
    }

    pub fn is_low(&self) -> bool {
        self.satiation.is_some_and(|s| s <= self.alert_threshold)
    }

    pub fn set_reported_max(&mut self, value: Option<f64>) {
        if let Some(v) = value.filter(|v| *v > 0.0) {
            self.max = v;
        }
    }

    pub fn report_current(&self, monitor: &mut StatusMonitor) {
        let Some(s) = self.satiation else { return };
        if s <= self.alert_threshold {
            monitor.report(Self::SOURCE, HealthStatus::Alert, format!("Low satiation ({})", s as i64));
        } else {
            monitor.report(Self::SOURCE, HealthStatus::Healthy, format!("Satiation {}", s as i64));
        }
    }
}

// MARK: - Crafts

#[derive(Clone, Debug, Default)]
pub struct Craft {
    pub id: String,
    pub name: String,
    pub building: Option<String>,
    pub progress: i64,
    pub total: i64,
    /// Any progress (the owner or someone else working on it).
    pub last_progress_at: Option<f64>,
    pub kind: Option<String>,
    pub tier: Option<i64>,
    pub skill: Option<i64>,
    /// Building's claim and position (hover text).
    pub site: Site,
    /// Owned by the character (false: a craft they help with).
    pub own: bool,
    /// The player's latest action is on it ([`CraftInfo::targeted`]).
    pub targeted: bool,
    /// Last progress made by the player (see [`CraftTracker::mark_worked`]).
    pub worked_at: Option<f64>,
    /// The player's own progress (time, progress), last `ETA_WINDOW`
    /// seconds: the rate for the time estimate.
    samples: Vec<(f64, i64)>,
    /// Estimated finish time (see `Craft::eta_left`).
    eta_end: Option<f64>,
}

/// Rate window for the craft time estimate: long enough to include short
/// rests, so it's the real pace rather than the swing speed.
pub const ETA_WINDOW: f64 = 300.0;
/// Need this much time between the first and last sample.
const ETA_MIN_SPAN: f64 = 20.0;
/// Gaps between the player's own progress updates up to this long are
/// working (an action every ~1–3s); longer ones are rests.
const WORK_GAP: f64 = 10.0;
/// Working steps (gaps ≤ `WORK_GAP`) needed for the working pace.
const WORK_MIN_STEPS: usize = 3;

impl Craft {
    pub fn fraction(&self) -> f64 {
        if self.total > 0 { (self.progress as f64 / self.total as f64).min(1.0) } else { 0.0 }
    }

    pub fn is_complete(&self) -> bool {
        self.progress >= self.total
    }

    /// Rounded down so it never shows 100% early.
    pub fn percent_string(&self) -> String {
        format!("{}%", (self.fraction() * 100.0).floor() as i64)
    }

    /// Rough time left (user request; an earlier exact ETA was removed
    /// for flickering). When the current stamina finishes it (0 refills),
    /// no rest is ahead: time left at the working pace, rests left out
    /// (user report: the average with rests said 2–3 min for 30s of
    /// work). Else the recent pace with rests (`eta_end`), counting down.
    /// None while unknown, done, or not worked on for `ETA_WINDOW`.
    pub fn eta_left(&self, stamina: &StaminaTracker, now: f64) -> Option<f64> {
        let recent = self.worked_at.is_some_and(|t| now - t <= ETA_WINDOW);
        if !recent || self.is_complete() {
            return None;
        }
        if self.stamina_refills(stamina, now) == Some(0)
            && let Some(rate) = working_rate(&self.samples, now)
        {
            return Some((self.total - self.progress).max(0) as f64 / rate);
        }
        Some((self.eta_end? - now).max(0.0))
    }

    /// Times the player has to refill stamina to finish this craft
    /// (user request): 0 = the current stamina is enough. Cost = stamina
    /// spent per progress at the player's own recent work (see
    /// [`stamina_per_progress`]), so tool power, crits and cost buffs are
    /// in it; each refill counts as a full bar. None while unknown, done,
    /// or not worked on for `ETA_WINDOW`.
    pub fn stamina_refills(&self, stamina: &StaminaTracker, now: f64) -> Option<u32> {
        let recent = self.worked_at.is_some_and(|t| now - t <= ETA_WINDOW);
        if !recent || self.is_complete() {
            return None;
        }
        let per_progress = stamina_per_progress(&self.samples, &stamina.samples, now)?;
        let (current, max) = (stamina.stamina?, stamina.reported_max.or(stamina.max)?);
        let needed = (self.total - self.progress).max(0) as f64 * per_progress;
        if needed <= current {
            return Some(0);
        }
        (max > 0.0).then(|| ((needed - current) / max).ceil() as u32)
    }

    /// Own progress at `now`: new sample, and a new estimated end when it
    /// differs enough from the current one. Between re-anchors the shown
    /// time just counts down, so it doesn't jump with every action.
    fn record_own_progress(&mut self, now: f64) {
        self.samples.push((now, self.progress));
        self.samples.retain(|(t, _)| now - t <= ETA_WINDOW);
        let (Some(&(t0, p0)), Some(&(t1, p1))) = (self.samples.first(), self.samples.last()) else { return };
        if self.samples.len() < 3 || t1 - t0 < ETA_MIN_SPAN || p1 <= p0 {
            return;
        }
        let rate = (p1 - p0) as f64 / (t1 - t0);
        let estimate = now + (self.total - self.progress).max(0) as f64 / rate;
        let keep = self.eta_end.is_some_and(|end| (estimate - end).abs() <= (0.2 * (end - now).max(0.0)).max(30.0));
        if !keep {
            self.eta_end = Some(estimate);
        }
    }
}

/// Progress per second while working: steps between consecutive own
/// progress samples at most `WORK_GAP` apart, in the last `ETA_WINDOW`
/// (rests, and the first action after one, left out).
fn working_rate(samples: &[(f64, i64)], now: f64) -> Option<f64> {
    let (mut time, mut made, mut steps) = (0.0, 0, 0);
    for w in samples.windows(2).filter(|w| now - w[0].0 <= ETA_WINDOW) {
        let (dt, dp) = (w[1].0 - w[0].0, w[1].1 - w[0].1);
        if dt > 0.0 && dt <= WORK_GAP && dp > 0 {
            time += dt;
            made += dp;
            steps += 1;
        }
    }
    (steps >= WORK_MIN_STEPS && made > 0).then(|| made as f64 / time)
}

/// A stamina change counts toward a craft when it's this close to one of
/// the player's own progress updates on it (they arrive separately).
const STAMINA_MATCH: f64 = 3.0;

/// Stamina spent per unit of progress, from the last `ETA_WINDOW`: the
/// stamina changes (spending minus the small ticks up between actions)
/// within `STAMINA_MATCH` of an own progress sample, over the progress
/// those samples made (the first one's step estimated). Rests (no progress) and other work (no samples
/// nearby) don't count. Needs as much data as the time estimate.
fn stamina_per_progress(progress: &[(f64, i64)], stamina: &[(f64, f64)], now: f64) -> Option<f64> {
    let progress: Vec<_> = progress.iter().filter(|(t, _)| now - t <= ETA_WINDOW).collect();
    let (&&(t0, p0), &&(t1, p1)) = (progress.first()?, progress.last()?);
    if progress.len() < 3 || t1 - t0 < ETA_MIN_SPAN || p1 <= p0 {
        return None;
    }
    let near = |t: f64| progress.iter().any(|(s, _)| (s - t).abs() <= STAMINA_MATCH);
    let spent: f64 = stamina
        .windows(2)
        .filter(|w| now - w[1].0 <= ETA_WINDOW && near(w[1].0))
        .map(|w| w[0].1 - w[1].1)
        .sum();
    // The first sample's own action is spent but not in p1 - p0: n
    // samples made n steps, so scale the n - 1 measured ones.
    let n = progress.len() as f64;
    let made = (p1 - p0) as f64 * n / (n - 1.0);
    (spent > 0.0).then(|| spent / made)
}

pub struct CraftTracker {
    pub crafts: BTreeMap<String, Craft>,
    /// Last craft the player worked on (their own progress, not someone
    /// else's on it); kept after completion (in case its row disappears).
    /// Cleared if it disappears unfinished (cancelled).
    pub last_worked: Option<Craft>,
    pub active_window: f64,
    completion_reported: HashSet<String>,
    /// Crafts that just completed, for notifications.
    completed: Vec<Craft>,
}

impl Default for CraftTracker {
    fn default() -> Self {
        Self {
            crafts: BTreeMap::new(),
            last_worked: None,
            active_window: 30.0,
            completion_reported: HashSet::new(),
            completed: Vec::new(),
        }
    }
}

impl CraftTracker {
    /// Most recently worked on first.
    pub fn sorted(&self) -> Vec<Craft> {
        let mut crafts: Vec<Craft> = self.crafts.values().cloned().collect();
        crafts.sort_by(|a, b| {
            b.last_progress_at
                .unwrap_or(0.0)
                .total_cmp(&a.last_progress_at.unwrap_or(0.0))
                .then(b.id.cmp(&a.id))
        });
        crafts
    }

    /// The craft the player is working on: their own progress in the last
    /// 30s (someone else progressing it doesn't count).
    pub fn active(&self, now: f64) -> Option<Craft> {
        let craft = self.crafts.values().filter(|c| c.worked_at.is_some()).max_by(|a, b| a.worked_at.unwrap_or(0.0).total_cmp(&b.worked_at.unwrap_or(0.0)))?;
        let last = craft.worked_at?;
        (now - last <= self.active_window && !craft.is_complete()).then(|| craft.clone())
    }

    /// (id, skill, time) of each craft whose latest progress isn't
    /// attributed to the player (yet): the model checks it against XP.
    /// When the player's latest action is on one of the crafts, only that
    /// one can be theirs (user report: after helping someone and starting
    /// their own, the other player's progress on the helped craft came
    /// with the player's XP in the same skill, and the current craft
    /// flipped between the two).
    pub fn unattributed(&self) -> Vec<(String, Option<i64>, f64)> {
        let any_targeted = self.crafts.values().any(|c| c.targeted);
        self.crafts
            .values()
            .filter(|c| !any_targeted || c.targeted)
            .filter_map(|c| {
                let t = c.last_progress_at?;
                (c.worked_at != Some(t)).then(|| (c.id.clone(), c.skill, t))
            })
            .collect()
    }

    /// The player made this craft's latest progress.
    pub fn mark_worked(&mut self, id: &str) {
        let Some(craft) = self.crafts.get_mut(id) else { return };
        craft.worked_at = craft.last_progress_at;
        if let Some(t) = craft.worked_at {
            craft.record_own_progress(t);
        }
        self.last_worked = Some(craft.clone());
    }

    pub fn take_completed(&mut self) -> Vec<Craft> {
        std::mem::take(&mut self.completed)
    }

    fn report_completion(&mut self, craft: &Craft) {
        if craft.is_complete() && self.completion_reported.insert(craft.id.clone()) {
            self.completed.push(craft.clone());
        }
    }

    /// Full craft list (relay). Finished crafts stay listed until
    /// collected (the relay keeps their row; BitJita's REST used to drop
    /// them, so they used to be dropped here too). A craft already
    /// finished when first seen isn't news (no "Craft finished").
    pub fn update(&mut self, list: &[CraftInfo]) {
        let mut seen = HashSet::new();
        for info in list {
            seen.insert(info.id.clone());
            let is_new = !self.crafts.contains_key(&info.id);
            let entry = self.crafts.entry(info.id.clone()).or_insert_with(|| Craft {
                id: info.id.clone(),
                name: info.name.clone(),
                building: info.building.clone(),
                progress: info.progress,
                total: info.total,
                last_progress_at: None,
                kind: info.kind.clone(),
                tier: info.tier,
                skill: info.skill,
                site: info.site.clone(),
                own: info.own,
                targeted: info.targeted,
                worked_at: None,
                samples: Vec::new(),
                eta_end: None,
            });
            entry.name = info.name.clone();
            entry.skill = info.skill;
            entry.kind = info.kind.clone();
            entry.tier = info.tier;
            entry.building = info.building.clone();
            entry.site = info.site.clone();
            entry.own = info.own;
            entry.targeted = info.targeted;
            entry.total = info.total;
            // Live updates are fresher; never move backwards.
            entry.progress = entry.progress.max(info.progress);
            if info.completed {
                entry.progress = entry.progress.max(entry.total);
            }
            let craft = entry.clone();
            if !craft.is_complete() {
                continue;
            }
            if is_new {
                self.completion_reported.insert(craft.id.clone());
            } else {
                self.report_completion(&craft);
            }
            if self.last_worked.as_ref().is_some_and(|l| l.id == craft.id) {
                self.last_worked = Some(craft);
            }
        }
        // Gone: collected (or cancelled).
        self.crafts.retain(|id, _| seen.contains(id));
        self.completion_reported.retain(|id| seen.contains(id));
        if self.last_worked.as_ref().is_some_and(|l| !l.is_complete() && !seen.contains(&l.id)) {
            self.last_worked = None;
        }
    }

    pub fn handle_progress(&mut self, entity_id: &str, progress: i64, now: f64) {
        let Some(craft) = self.crafts.get_mut(entity_id) else { return };
        // Progress only goes up: ignore anything not newer (a list re-sent
        // with the same value isn't progress).
        if progress <= craft.progress {
            return;
        }
        craft.progress = progress;
        craft.last_progress_at = Some(now);
        let craft = craft.clone();
        // Not necessarily the player's progress (`mark_worked`), but the
        // last worked craft shows the current percent.
        if let Some(last) = self.last_worked.as_mut().filter(|l| l.id == craft.id) {
            last.progress = craft.progress;
        }
        self.report_completion(&craft);
    }
}

// MARK: - Plants

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    NeedsFertilizer,
    NeedsWater,
    Growing,
    Grown,
}

#[derive(Clone, Debug, Default)]
pub struct TierSummary {
    pub tier: i64,
    pub total: usize,
    pub needs_fertilizer: usize,
    pub needs_water: usize,
    pub growing: usize,
    pub grown: usize,
    pub growth_ends: Vec<f64>,
    pub is_estimate: bool,
}

impl TierSummary {
    pub fn is_all_grown(&self) -> bool {
        self.total > 0 && self.grown == self.total
    }

    pub fn all_grown_at(&self) -> Option<f64> {
        self.growth_ends.iter().copied().reduce(f64::max)
    }
}

#[derive(Default)]
pub struct PlantTracker {
    pub tiers: Vec<TierSummary>,
    /// Last list (for badges).
    pub plants: Vec<Plant>,
    has_loaded: bool,
    /// Tiers that finished, waiting while another plant is about to.
    pending: Vec<TierSummary>,
    finished: Vec<TierSummary>,
}

impl PlantTracker {
    pub fn stage(plant: &Plant) -> Option<Stage> {
        let name = plant.name.as_str();
        if name.starts_with("Grown ") {
            Some(Stage::Grown)
        } else if name.starts_with("Growing ") {
            Some(Stage::Growing)
        } else if name.starts_with("Fertilized Planted ") {
            Some(Stage::NeedsWater)
        } else if name.starts_with("Planted ") {
            Some(Stage::NeedsFertilizer)
        } else {
            None
        }
    }

    pub fn growing_tiers(&self) -> Vec<TierSummary> {
        self.tiers.iter().filter(|t| t.growing > 0).cloned().collect()
    }

    pub fn take_finished(&mut self) -> Vec<TierSummary> {
        std::mem::take(&mut self.finished)
    }

    /// "T2 grown; T1 needs water", or None.
    pub fn summary(&self) -> Option<String> {
        let list = |f: &dyn Fn(&TierSummary) -> bool| {
            self.tiers.iter().filter(|t| f(t)).map(|t| format!("T{}", t.tier)).collect::<Vec<_>>().join(", ")
        };
        let mut parts = Vec::new();
        let grown = list(&|t| t.is_all_grown());
        let fert = list(&|t| t.needs_fertilizer > 0);
        let water = list(&|t| t.needs_water > 0);
        if !grown.is_empty() {
            parts.push(format!("{grown} grown"));
        }
        if !fert.is_empty() {
            parts.push(format!("{fert} needs fertilizer"));
        }
        if !water.is_empty() {
            parts.push(format!("{water} needs water"));
        }
        (!parts.is_empty()).then(|| parts.join("; "))
    }

    /// Release finished tiers once no growing plant (any tier) finishes
    /// within `PASSIVE_BATCH_GAP` (user request, like passive crafts):
    /// tiers finishing close together are one notification. A plant whose
    /// end passed more than the gap ago (relay hasn't flipped it) doesn't
    /// hold them back.
    pub fn tick(&mut self, now: f64) {
        if self.pending.is_empty() {
            return;
        }
        let about_to_finish = self.tiers.iter().flat_map(|t| &t.growth_ends).any(|end| (end - now).abs() <= PASSIVE_BATCH_GAP);
        if !about_to_finish {
            self.finished.append(&mut self.pending);
        }
    }

    /// The first list sets the baseline (no notifications).
    pub fn update(&mut self, plants: &[Plant], now: f64) {
        self.plants = plants.to_vec();
        let mut by_tier: BTreeMap<i64, TierSummary> = BTreeMap::new();
        for plant in plants {
            let Some(stage) = Self::stage(plant) else { continue };
            let s = by_tier.entry(plant.tier).or_insert_with(|| TierSummary { tier: plant.tier, ..Default::default() });
            s.total += 1;
            match stage {
                Stage::NeedsFertilizer => s.needs_fertilizer += 1,
                Stage::NeedsWater => s.needs_water += 1,
                Stage::Grown => s.grown += 1,
                Stage::Growing => {
                    s.growing += 1;
                    if let Some(end) = plant.reported_end {
                        s.growth_ends.push(end);
                    } else if let (Some(d), Some(start)) = (plant.growth_duration, plant.started_growing_at) {
                        s.growth_ends.push(start + d);
                        s.is_estimate = true;
                    }
                }
            }
        }
        let previous: HashMap<i64, TierSummary> = self.tiers.drain(..).map(|t| (t.tier, t)).collect();
        self.tiers = by_tier.into_values().collect();
        if self.has_loaded {
            for tier in &self.tiers {
                if let Some(before) = previous.get(&tier.tier)
                    && before.growing > 0
                    && tier.growing == 0
                    && tier.grown > before.grown
                {
                    self.pending.retain(|p| p.tier != tier.tier);
                    self.pending.push(tier.clone());
                }
            }
        }
        self.has_loaded = true;
        self.tick(now);
    }
}

// MARK: - Passive crafts

#[derive(Clone, Debug)]
pub struct PassiveGroup {
    pub building: String,
    pub name: String,
    pub running: usize,
    pub ready: usize,
    pub all_done_at: Option<f64>,
    pub has_unknown_end: bool,
}

/// Passive crafts started in bulk finish a few seconds apart (user: 5–10s
/// between batches): a finished one waits while another of the same item
/// finishes within this many seconds, so the bulk is one notification.
pub const PASSIVE_BATCH_GAP: f64 = 20.0;

#[derive(Default)]
pub struct PassiveCraftTracker {
    pub crafts: Vec<PassiveCraft>,
    pub has_loaded: bool,
    finished_ids: HashSet<String>,
    /// Finished, waiting for the rest of their bulk.
    pending: Vec<PassiveCraft>,
    finished: Vec<PassiveCraft>,
}

impl PassiveCraftTracker {
    /// Crafts already finished in the first list aren't news.
    pub fn update(&mut self, crafts: Vec<PassiveCraft>, now: f64) {
        self.crafts = crafts;
        if !self.has_loaded {
            // Already finished before we started watching: don't notify.
            self.finished_ids.extend(self.crafts.iter().filter(|c| c.is_finished(now)).map(|c| c.id.clone()));
            self.has_loaded = true;
        }
        let ids: HashSet<&String> = self.crafts.iter().map(|c| &c.id).collect();
        self.finished_ids.retain(|id| ids.contains(id));
        self.tick(now);
    }

    pub fn tick(&mut self, now: f64) {
        let newly: Vec<PassiveCraft> = self
            .crafts
            .iter()
            .filter(|c| c.is_finished(now) && !self.finished_ids.contains(&c.id))
            .cloned()
            .collect();
        self.finished_ids.extend(newly.iter().map(|c| c.id.clone()));
        self.pending.extend(newly);
        // Release an item's finished crafts once no other craft of that
        // item (still running, end known) finishes within the gap. Queued
        // ones (no end yet) don't hold it back.
        let waiting: HashSet<&str> = self
            .crafts
            .iter()
            .filter(|c| !c.is_finished(now) && c.ends_at().is_some_and(|end| end - now <= PASSIVE_BATCH_GAP))
            .map(|c| c.name.as_str())
            .collect();
        let (hold, release): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending).into_iter().partition(|c| waiting.contains(c.name.as_str()));
        self.pending = hold;
        self.finished.extend(release);
    }

    pub fn take_finished(&mut self) -> Vec<PassiveCraft> {
        std::mem::take(&mut self.finished)
    }

    /// Grouped by building + item; running groups first.
    pub fn groups(&self, now: f64) -> Vec<PassiveGroup> {
        let mut groups: BTreeMap<(String, String), PassiveGroup> = BTreeMap::new();
        for craft in &self.crafts {
            let g = groups.entry((craft.building.clone(), craft.name.clone())).or_insert_with(|| PassiveGroup {
                building: craft.building.clone(),
                name: craft.name.clone(),
                running: 0,
                ready: 0,
                all_done_at: None,
                has_unknown_end: false,
            });
            if craft.is_finished(now) {
                g.ready += 1;
            } else {
                g.running += 1;
                match craft.ends_at() {
                    Some(end) => g.all_done_at = Some(g.all_done_at.map_or(end, |a| a.max(end))),
                    None => g.has_unknown_end = true,
                }
            }
        }
        let mut list: Vec<PassiveGroup> = groups.into_values().collect();
        list.sort_by_key(|g| (g.running == 0, g.building.clone(), g.name.clone()));
        list
    }

    /// "Weave {0}" + "Rough Cloth Strip" → "Rough Cloth Strip".
    pub fn display_name(recipe: Option<&str>, item: Option<&str>) -> String {
        if let Some(item) = item {
            return item.to_string();
        }
        match recipe {
            Some(r) => r.replace(" {0}", "").replace("{0}", ""),
            None => "Passive craft".to_string(),
        }
    }
}

// MARK: - Activity

/// Is the character doing something useful? See AGENTS.md "Status rules".
pub struct ActivityCheck {
    pub experience_window: f64,
    pub regen_window: f64,
    pub craft_xp_tolerance: f64,
    /// Moved this recently → "Active".
    pub move_window: f64,
    /// Stamina increases (without spending) after the last XP that mean
    /// the player stopped to rest.
    pub rest_ticks: usize,
}

impl Default for ActivityCheck {
    fn default() -> Self {
        Self { experience_window: 20.0, regen_window: 10.0, craft_xp_tolerance: 5.0, move_window: 10.0, rest_ticks: 2 }
    }
}

impl ActivityCheck {
    pub const SOURCE: &'static str = "Activity";
    /// Message while the character is moving around.
    pub const ACTIVE: &'static str = "Active";

    /// Idle messages (warning, orange; user: red is for food/satiation/
    /// connection problems). Going idle still notifies, see `Model`.
    pub fn is_idle(message: &str) -> bool {
        message.starts_with("Idle") || message.starts_with("Craft idle")
    }

    /// Stamina fraction at which the player can continue, per skill.
    fn ready_fraction(skill: Option<i64>) -> f64 {
        match skill.and_then(Skill::from_id) {
            Some(Skill::Fishing) => 0.2,
            _ => 1.0,
        }
    }

    pub fn evaluate(
        &self,
        xp: &ExperienceTracker,
        stamina: &StaminaTracker,
        last_craft: Option<&Craft>,
        moved_at: Option<f64>,
        monitor: &mut StatusMonitor,
        now: f64,
    ) {
        let ready = Self::ready_fraction(xp.last_skill_id);
        // Resting since the last XP = stamina kept going up without being
        // spent. A single tick between actions (passive / food regen while
        // crafting) isn't resting; counting it showed "Craft idle" while
        // crafting.
        let regen_since_xp = match (stamina.last_regen_at, xp.last_gain_at) {
            (None, _) => false,
            (Some(_), None) => true,
            (Some(_), Some(gain)) => stamina.regen_ticks_since(gain) >= self.rest_ticks,
        };
        let gained = xp.has_gained(self.experience_window, now) && !regen_since_xp;
        let craft = last_craft.filter(|c| {
            let Some(progress) = c.last_progress_at else { return false };
            xp.last_gain_at.is_none_or(|gain| progress >= gain - self.craft_xp_tolerance)
        });
        let idle_craft = craft.map(|c| format!("Craft idle ({})", c.percent_string()));
        let src = Self::SOURCE;

        // Moving around (relay position changed in the last 10s): the
        // player is at the keyboard, so nothing else matters (user request).
        // XP after the last move means the player started working: show
        // that right away instead of "Active" (user request).
        let gained_since_move = gained && moved_at.is_none_or(|m| xp.last_gain_at.is_some_and(|g| g >= m));
        if moved_at.is_some_and(|t| now - t <= self.move_window) && !gained_since_move {
            monitor.report(src, HealthStatus::Healthy, Self::ACTIVE);
        } else if craft.is_some_and(|c| c.is_complete()) {
            monitor.report(src, HealthStatus::Warning, "Craft finished");
        } else if gained {
            // Before "Resting": XP newer than the last regen means work
            // resumed, even before the stamina spend arrives (user request:
            // switch immediately). Regen after the XP clears `gained`.
            monitor.report(src, HealthStatus::Healthy, "Gaining experience");
        } else if stamina.is_at_least(ready) {
            let msg = idle_craft.unwrap_or_else(|| {
                if ready >= 1.0 {
                    "Idle: stamina full".into()
                } else {
                    format!("Idle: stamina above {}%", (ready * 100.0) as i64)
                }
            });
            monitor.report(src, HealthStatus::Warning, msg);
        } else if stamina.is_regenerating(self.regen_window, now) {
            monitor.report(src, HealthStatus::Warning, "Resting");
        } else if let Some(msg) = idle_craft {
            monitor.report(src, HealthStatus::Warning, msg);
        } else if xp.last_gain_at.is_none() {
            monitor.report(src, HealthStatus::Warning, "No XP or regen yet");
        } else {
            monitor.report(src, HealthStatus::Warning, "Idle: no XP, no regen");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xp_drops() {
        let mut xp = ExperienceTracker::default();
        // The first list is a snapshot: no drop.
        xp.handle(&[(2, 10), (3, 5)], 0.0);
        assert!(xp.drops.is_empty());
        xp.handle(&[(2, 42), (3, 6)], 1.0);
        assert_eq!(xp.drops, vec![XpDrop { id: 1, skill_id: 2, amount: 32, at: 1.0 }]);
        // Unchanged list: no drop. Older drops fall off past the cap.
        xp.handle(&[(2, 42), (3, 6)], 2.0);
        for i in 0..4 {
            xp.handle(&[(2, 43 + i), (3, 6)], 3.0 + i as f64);
        }
        assert_eq!(xp.drops.len(), ExperienceTracker::MAX_DROPS);
        assert_eq!(xp.drops.iter().map(|d| d.id).collect::<Vec<_>>(), vec![3, 4, 5]);
    }

    #[test]
    fn regen_means_resting_and_full_means_idle() {
        let mut xp = ExperienceTracker::default();
        let mut stamina = StaminaTracker::default();
        let mut monitor = StatusMonitor::default();
        stamina.set_reported_max(Some(100.0), 0.0);
        xp.handle(&[(2, 10)], 0.0);
        xp.handle(&[(2, 20)], 1.0);
        stamina.handle(50.0, 1.0);
        stamina.handle(51.0, 2.0);
        // One tick isn't resting yet (could be regen between actions).
        ActivityCheck::default().evaluate(&xp, &stamina, None, None, &mut monitor, 2.0);
        assert_eq!(monitor.sorted_reports()[0].message, "Gaining experience");
        stamina.handle(52.0, 3.0);
        ActivityCheck::default().evaluate(&xp, &stamina, None, None, &mut monitor, 3.0);
        assert_eq!(monitor.sorted_reports()[0].message, "Resting");
        stamina.handle(100.0, 4.0);
        ActivityCheck::default().evaluate(&xp, &stamina, None, None, &mut monitor, 4.0);
        assert_eq!(monitor.sorted_reports()[0].message, "Idle: stamina full");
    }

    #[test]
    fn regen_tick_between_craft_actions_is_not_craft_idle() {
        let mut xp = ExperienceTracker::default();
        let mut stamina = StaminaTracker::default();
        let mut monitor = StatusMonitor::default();
        let check = ActivityCheck::default();
        stamina.set_reported_max(Some(100.0), 0.0);
        stamina.handle(100.0, 0.0);
        xp.handle(&[(2, 10)], 0.0);
        let craft = |t: f64| Craft {
            id: "1".into(),
            name: "Plank".into(),
            building: None,
            progress: 5,
            total: 100,
            last_progress_at: Some(t),
            kind: None,
            tier: None,
            skill: None,
            worked_at: Some(t),
            ..Default::default()
        };
        // Action: spend + XP, then regen tops stamina back up to full.
        stamina.handle(98.0, 1.0);
        xp.handle(&[(2, 20)], 1.0);
        stamina.handle(100.0, 1.5);
        check.evaluate(&xp, &stamina, Some(&craft(1.0)), None, &mut monitor, 1.6);
        assert_eq!(monitor.sorted_reports()[0].message, "Gaining experience");
        // Next action's spend arrives before its XP.
        stamina.handle(98.0, 2.0);
        check.evaluate(&xp, &stamina, Some(&craft(2.0)), None, &mut monitor, 2.1);
        assert_eq!(monitor.sorted_reports()[0].message, "Gaining experience");
    }

    #[test]
    fn xp_after_regen_is_gaining_immediately() {
        let mut xp = ExperienceTracker::default();
        let mut stamina = StaminaTracker::default();
        let mut monitor = StatusMonitor::default();
        stamina.set_reported_max(Some(100.0), 0.0);
        xp.handle(&[(2, 10)], 0.0);
        stamina.handle(50.0, 1.0);
        stamina.handle(51.0, 2.0);
        stamina.handle(52.0, 2.5);
        let check = ActivityCheck::default();
        check.evaluate(&xp, &stamina, None, None, &mut monitor, 2.0);
        assert_eq!(monitor.sorted_reports()[0].message, "Resting");
        // XP arrives before the stamina spend: no longer resting.
        xp.handle(&[(2, 20)], 3.0);
        check.evaluate(&xp, &stamina, None, None, &mut monitor, 3.0);
        assert_eq!(monitor.sorted_reports()[0].message, "Gaining experience");
    }

    #[test]
    fn xp_after_moving_is_gaining() {
        let mut xp = ExperienceTracker::default();
        let mut stamina = StaminaTracker::default();
        let mut monitor = StatusMonitor::default();
        stamina.set_reported_max(Some(100.0), 0.0);
        stamina.handle(100.0, 0.0);
        xp.handle(&[(2, 10)], 0.0);
        xp.handle(&[(2, 20)], 6.0);
        ActivityCheck::default().evaluate(&xp, &stamina, None, Some(5.0), &mut monitor, 7.0);
        assert_eq!(monitor.sorted_reports()[0].message, "Gaining experience");
    }

    #[test]
    fn xp_snapshot_is_not_a_gain() {
        let mut xp = ExperienceTracker::default();
        xp.handle(&[(2, 10), (12, 5)], 0.0);
        assert_eq!((xp.last_gain_at, xp.last_skill_id, xp.total), (None, None, Some(15)));
        xp.handle(&[(2, 10), (12, 9)], 1.0);
        assert_eq!((xp.last_gain_at, xp.last_skill_id, xp.last_gain_amount), (Some(1.0), Some(12), 4));
    }

    #[test]
    fn craft_eta_is_rough_and_steady() {
        let info = CraftInfo {
            id: "1".into(),
            name: "Plank".into(),
            building: None,
            progress: 0,
            total: 1000,
            completed: false,
            kind: None,
            tier: None,
            site: Site::default(),
            own: true,
            targeted: false,
            skill: None,
        };
        let mut crafts = CraftTracker::default();
        crafts.update(&[info]);
        // 10 progress every 2s = 5/s, own progress.
        let work = |crafts: &mut CraftTracker, t: f64, p: i64| {
            crafts.handle_progress("1", p, t);
            crafts.mark_worked("1");
        };
        for i in 1..=10 {
            work(&mut crafts, i as f64 * 2.0, i * 10);
        }
        // Stamina unknown: the recent pace, rests included.
        let none = StaminaTracker::default();
        // Too short a span (18s) for an estimate yet.
        assert_eq!(crafts.crafts["1"].eta_left(&none, 20.0), None);
        work(&mut crafts, 22.0, 110);
        // 890 left at 5/s = 178s.
        assert_eq!(crafts.crafts["1"].eta_left(&none, 22.0).map(f64::round), Some(178.0));
        // A slightly slower action doesn't move it; it counts down.
        work(&mut crafts, 25.0, 120);
        assert_eq!(crafts.crafts["1"].eta_left(&none, 25.0).map(f64::round), Some(175.0));
        // Not worked on for 5 minutes: unknown again.
        assert_eq!(crafts.crafts["1"].eta_left(&none, 25.0 + ETA_WINDOW + 1.0), None);
    }

    #[test]
    fn craft_eta_without_rests_within_one_bar() {
        let info = CraftInfo {
            id: "1".into(),
            name: "Plank".into(),
            building: None,
            progress: 0,
            total: 300,
            completed: false,
            kind: None,
            tier: None,
            site: Site::default(),
            own: true,
            targeted: false,
            skill: None,
        };
        let mut crafts = CraftTracker::default();
        crafts.update(&[info]);
        let mut stamina = StaminaTracker::default();
        stamina.set_reported_max(Some(100.0), 0.0);
        stamina.handle(20.0, 0.0);
        // 10 progress per 2s action for 1 stamina, out of stamina at 20s.
        let mut t = 0.0;
        let mut p = 0;
        let mut s = 20.0;
        let act = |crafts: &mut CraftTracker, stamina: &mut StaminaTracker, t: &mut f64, p: &mut i64, s: &mut f64| {
            *t += 2.0;
            *p += 10;
            *s -= 1.0;
            crafts.handle_progress("1", *p, *t);
            crafts.mark_worked("1");
            stamina.handle(*s, *t);
        };
        for _ in 0..10 {
            act(&mut crafts, &mut stamina, &mut t, &mut p, &mut s);
        }
        // Rest to a full bar (ticks up until 5s before working again),
        // then 10 more actions.
        for k in 1..=9 {
            stamina.handle(10.0 + k as f64 * 10.0, t + k as f64 * 11.5);
        }
        s = 100.0;
        t += 108.0;
        for _ in 0..10 {
            act(&mut crafts, &mut stamina, &mut t, &mut p, &mut s);
        }
        let craft = crafts.crafts["1"].clone();
        // 100 left = 10 stamina, 90 in stock: no rest ahead. Working pace
        // 5/s → 20s; the average with the rest would say ~65s.
        assert_eq!(craft.stamina_refills(&stamina, t), Some(0));
        assert_eq!(craft.eta_left(&stamina, t).map(f64::round), Some(20.0));
        assert!(craft.eta_left(&StaminaTracker::default(), t).unwrap() > 60.0);
    }

    #[test]
    fn craft_stamina_refills() {
        let info = CraftInfo {
            id: "1".into(),
            name: "Plank".into(),
            building: None,
            progress: 0,
            total: 1000,
            completed: false,
            kind: None,
            tier: None,
            site: Site::default(),
            own: true,
            targeted: false,
            skill: None,
        };
        let mut crafts = CraftTracker::default();
        crafts.update(&[info]);
        let mut stamina = StaminaTracker::default();
        stamina.set_reported_max(Some(100.0), 0.0);
        stamina.handle(100.0, 0.0);
        // Every 2s: 10 progress for 2 stamina (0.2 per progress).
        for i in 1..=11 {
            let t = i as f64 * 2.0;
            crafts.handle_progress("1", i * 10, t);
            crafts.mark_worked("1");
            stamina.handle(100.0 - i as f64 * 2.0, t);
        }
        // Long rest: regen far from any progress doesn't count.
        stamina.handle(90.0, 40.0);
        let craft = |c: &CraftTracker| c.crafts["1"].clone();
        // 890 left × 0.2 = 178 needed, 90 in stock → 88 short → 1 refill.
        assert_eq!(craft(&crafts).stamina_refills(&stamina, 60.0), Some(1));
        // Almost done: the current stamina is enough.
        crafts.handle_progress("1", 700, 62.0);
        crafts.mark_worked("1");
        stamina.handle(88.0, 62.0);
        // Rate now ~750 progress for 24 stamina; 300 left → ~10 needed.
        assert_eq!(craft(&crafts).stamina_refills(&stamina, 62.0), Some(0));
        // Not worked on for 5 minutes: unknown.
        assert_eq!(craft(&crafts).stamina_refills(&stamina, 62.0 + ETA_WINDOW + 1.0), None);
    }

    #[test]
    fn passive_bulk_is_one_notification() {
        let craft = |id: &str, name: &str, end: f64| PassiveCraft {
            id: id.into(),
            name: name.into(),
            building: "Loom".into(),
            started_at: Some(end - 60.0),
            reported_complete: false,
            duration: Some(60.0),
            kind: None,
            tier: None,
            site: Site::default(),
        };
        let mut passive = PassiveCraftTracker::default();
        // A bulk 7s apart, another item, and a far-off one of the same item.
        let list = vec![
            craft("1", "Cloth", 100.0),
            craft("2", "Cloth", 107.0),
            craft("3", "Cloth", 114.0),
            craft("4", "Rope", 100.0),
            craft("5", "Cloth", 500.0),
        ];
        passive.update(list, 0.0);
        let names = |p: &mut PassiveCraftTracker| p.take_finished().iter().map(|c| c.id.clone()).collect::<Vec<_>>();
        passive.tick(100.0);
        assert_eq!(names(&mut passive), vec!["4"]);
        passive.tick(107.0);
        assert!(names(&mut passive).is_empty());
        // The last of the bulk: all three at once (500 is too far off).
        passive.tick(114.0);
        assert_eq!(names(&mut passive), vec!["1", "2", "3"]);
        passive.tick(500.0);
        assert_eq!(names(&mut passive), vec!["5"]);
    }

    #[test]
    fn finished_crafts_stay_until_collected() {
        let info = |id: &str, progress| CraftInfo {
            id: id.into(),
            name: "Thread".into(),
            building: None,
            progress,
            total: 100,
            completed: progress >= 100,
            kind: None,
            tier: None,
            site: Site::default(),
            own: true,
            targeted: false,
            skill: None,
        };
        let mut crafts = CraftTracker::default();
        // Already finished when first seen: listed, but not news.
        crafts.update(&[info("1", 100), info("2", 40)]);
        assert_eq!(crafts.sorted().len(), 2);
        assert!(crafts.take_completed().is_empty());
        // Finishing while tracked: news once, and still listed.
        crafts.update(&[info("1", 100), info("2", 100)]);
        assert_eq!(crafts.take_completed().len(), 1);
        crafts.update(&[info("1", 100), info("2", 100)]);
        assert!(crafts.take_completed().is_empty());
        assert!(crafts.sorted().iter().all(|c| c.is_complete()));
        // Collected: gone.
        crafts.update(&[info("2", 100)]);
        assert_eq!(crafts.sorted().len(), 1);
    }

    #[test]
    fn only_the_targeted_craft_can_be_the_players() {
        let info = |id: &str, progress, own, targeted| CraftInfo {
            id: id.into(),
            name: "Thread".into(),
            building: None,
            progress,
            total: 100,
            completed: false,
            kind: None,
            tier: None,
            site: Site::default(),
            own,
            targeted,
            skill: None,
        };
        let ids = |crafts: &CraftTracker| {
            let mut ids: Vec<String> = crafts.unattributed().into_iter().map(|(id, _, _)| id).collect();
            ids.sort();
            ids
        };
        let mut crafts = CraftTracker::default();
        crafts.update(&[info("1", 10, false, false), info("2", 10, true, true)]);
        // Both progress; the player's latest action is on their own (2):
        // the helped craft's progress is the other player's.
        crafts.handle_progress("1", 20, 100.0);
        crafts.handle_progress("2", 20, 100.0);
        assert_eq!(ids(&crafts), ["2"]);
        // No action on any craft known: the XP rule decides for each.
        crafts.update(&[info("1", 20, false, false), info("2", 20, true, false)]);
        assert_eq!(ids(&crafts), ["1", "2"]);
    }

    #[test]
    fn craft_progress_never_goes_back() {
        let mut crafts = CraftTracker::default();
        crafts.update(&[CraftInfo {
            id: "1".into(),
            name: "Plank".into(),
            building: None,
            progress: 10,
            total: 100,
            completed: false,
            kind: None,
            tier: None,
            site: Site::default(),
            own: true,
            targeted: false,
            skill: None,
        }]);
        crafts.handle_progress("1", 12, 5.0);
        // Someone else's progress (not marked): not the player's activity.
        assert!(crafts.active(5.0).is_none() && crafts.last_worked.is_none());
        crafts.mark_worked("1");
        assert_eq!(crafts.active(6.0).map(|c| c.id), Some("1".into()));
        // An older value (or the same one again) isn't progress.
        crafts.handle_progress("1", 11, 6.0);
        crafts.handle_progress("1", 12, 7.0);
        let craft = &crafts.sorted()[0];
        assert_eq!((craft.progress, craft.last_progress_at), (12, Some(5.0)));
    }

    #[test]
    fn moving_is_active() {
        let xp = ExperienceTracker::default();
        let mut stamina = StaminaTracker::default();
        let mut monitor = StatusMonitor::default();
        stamina.set_reported_max(Some(100.0), 0.0);
        stamina.handle(100.0, 0.0);
        let check = ActivityCheck::default();
        check.evaluate(&xp, &stamina, None, Some(5.0), &mut monitor, 12.0);
        assert_eq!(monitor.sorted_reports()[0].message, "Active");
        check.evaluate(&xp, &stamina, None, Some(5.0), &mut monitor, 16.0);
        assert_eq!(monitor.sorted_reports()[0].message, "Idle: stamina full");
    }

    #[test]
    fn fishing_is_ready_at_20_percent() {
        let mut xp = ExperienceTracker::default();
        let mut stamina = StaminaTracker::default();
        let mut monitor = StatusMonitor::default();
        stamina.set_reported_max(Some(100.0), 0.0);
        xp.handle(&[(12, 10)], 0.0);
        xp.handle(&[(12, 42)], 1.0);
        stamina.handle(30.0, 1.0);
        ActivityCheck::default().evaluate(&xp, &stamina, None, None, &mut monitor, 40.0);
        let report = &monitor.sorted_reports()[0];
        assert_eq!((report.status, report.message.as_str()), (HealthStatus::Warning, "Idle: stamina above 20%"));
    }

    #[test]
    fn finished_craft_is_warning() {
        let xp = ExperienceTracker::default();
        let stamina = StaminaTracker::default();
        let mut monitor = StatusMonitor::default();
        let craft = Craft {
            id: "1".into(),
            name: "Plank".into(),
            building: None,
            progress: 10,
            total: 10,
            last_progress_at: Some(5.0),
            kind: None,
            tier: None,
            skill: None,
            worked_at: Some(5.0),
            ..Default::default()
        };
        ActivityCheck::default().evaluate(&xp, &stamina, Some(&craft), None, &mut monitor, 6.0);
        let report = &monitor.sorted_reports()[0];
        assert_eq!((report.status, report.message.as_str()), (HealthStatus::Warning, "Craft finished"));
    }

    #[test]
    fn plant_stages_and_summary() {
        let plant = |name: &str, tier| Plant {
            id: String::new(),
            name: name.into(),
            tier,
            reported_end: None,
            started_growing_at: None,
            growth_duration: None,
        };
        let mut tracker = PlantTracker::default();
        tracker.update(&[plant("Grown Starbulb", 1), plant("Planted Embergrain", 2), plant("Sift", 1)], 0.0);
        assert_eq!(tracker.summary().as_deref(), Some("T1 grown; T2 needs fertilizer"));
    }

    #[test]
    fn plant_tiers_finishing_together_are_one_notification() {
        let growing = |tier, end| Plant {
            id: String::new(),
            name: "Growing Basic Embergrain".into(),
            tier,
            reported_end: Some(end),
            started_growing_at: None,
            growth_duration: None,
        };
        let grown = |tier| Plant { name: "Grown Basic Embergrain".into(), reported_end: None, ..growing(tier, 0.0) };
        let tiers = |t: &mut PlantTracker| t.take_finished().iter().map(|s| s.tier).collect::<Vec<_>>();
        let mut tracker = PlantTracker::default();
        tracker.update(&[growing(1, 100.0), growing(2, 108.0), growing(3, 900.0)], 0.0);
        // T1 done; T2 finishes in 8s: wait.
        tracker.update(&[grown(1), growing(2, 108.0), growing(3, 900.0)], 100.0);
        assert!(tiers(&mut tracker).is_empty());
        tracker.tick(105.0);
        assert!(tiers(&mut tracker).is_empty());
        // T2 done too; T3 is far off: both at once.
        tracker.update(&[grown(1), grown(2), growing(3, 900.0)], 108.0);
        assert_eq!(tiers(&mut tracker), vec![1, 2]);
        // T3 later, on its own.
        tracker.update(&[grown(1), grown(2), grown(3)], 900.0);
        assert_eq!(tiers(&mut tracker), vec![3]);
    }
}
