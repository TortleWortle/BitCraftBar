//! DPS meter (user request: "like WoW addons", for the Starseeker Armory
//! boss whose loot depends on contribution). From the relay's
//! `contribution_state` = [entity_id, player_entity_id, enemy_entity_id,
//! contribution]: one row per player per enemy, a running total in
//! **thousandths of the enemy's max health** (every enemy killed so far had
//! its rows add up to exactly 1000), deleted when the enemy dies. So damage
//! = contribution × max_health / 1000 (`enemy_desc.max_health`; scaling
//! with the player count only adds armor). Inside a dungeon room, enemies
//! of the same type are one group (user request: "all damage done to a
//! starseeker skirmisher would count as a sum for that room"). See
//! AGENTS.md "DPS meter".

use std::collections::HashMap;


/// Contribution is per mille of the enemy's max health.
pub const FULL_CONTRIBUTION: f64 = 1000.0;
/// An enemy first seen with more than this much contribution (‰) already
/// done was fought before the meter saw it: only what's done after counts.
const FRESH_CONTRIBUTION: f64 = 30.0;
/// A fight first seen fresh started about one hit before.
const FIRST_HIT: f64 = 1.0;
/// An ended group stays shown this long before a fight the player isn't
/// in (others in the room) replaces it; one of the player's own replaces
/// it right away.
const ENDED_HOLD: f64 = 30.0;

/// One player's contribution to one enemy.
#[derive(Clone, Debug, PartialEq)]
pub struct Contribution {
    /// `contribution_state.entity_id`: ids only go up (checked live), so
    /// the lowest of an enemy is the first player who damaged it.
    pub row: i64,
    pub player: String,
    pub name: Option<String>,
    /// ‰ of the enemy's max health.
    pub value: f64,
}

/// An enemy that's being fought (has contribution rows).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Fight {
    pub enemy: String,
    /// `enemy_desc.enemy_type`: enemies of one type in a room are grouped.
    pub kind: Option<i64>,
    pub name: Option<String>,
    pub max_health: Option<f64>,
    pub health: Option<f64>,
    pub contributions: Vec<Contribution>,
    /// The enemy's aggro list (`threat_state` owned by it).
    pub threat: Vec<Threat>,
    /// Attacks it's winding up (`attack_timer`).
    pub casts: Vec<Cast>,
}

/// An attack an enemy is winding up (user request: show the boss's
/// windups in the DPS window).
#[derive(Clone, Debug, PartialEq)]
pub struct Cast {
    /// `combat_action_desc.name` ("Web Throw").
    pub name: Option<String>,
    /// When it lands (Unix s).
    pub lands_at: f64,
    /// The action's windup (`lead_in_time`, s): the bar's length.
    pub lead_in: Option<f64>,
    /// Who it's aimed at (None: itself).
    pub target: Option<String>,
    pub target_name: Option<String>,
}

/// One player on an enemy's aggro list.
#[derive(Clone, Debug, PartialEq)]
pub struct Threat {
    /// `threat_state.entity_id`: the lowest is who the enemy aggroed on
    /// first (threat 0 then: walked into its range).
    pub row: i64,
    pub player: String,
    pub name: Option<String>,
    pub threat: f64,
}

impl Fight {
    fn done(&self) -> f64 {
        self.contributions.iter().map(|c| c.value).sum()
    }
}

/// Which group a fight counts in: its type within the room (dungeon room
/// = `room` is Some), else just itself (the overworld would pile up every
/// deer ever hit).
fn group_key(fight: &Fight, room: Option<i64>) -> String {
    match (room, fight.kind) {
        (Some(room), Some(kind)) => format!("{room}:{kind}"),
        _ => format!("enemy:{}", fight.enemy),
    }
}

#[derive(Clone, Debug)]
struct Sample {
    /// Contribution when the meter first saw it (0 unless the enemy was
    /// already being fought).
    baseline: f64,
    value: f64,
}

impl Sample {
    fn counted(&self) -> f64 {
        (self.value - self.baseline).max(0.0)
    }
}

/// One enemy of a group; kept after it dies (its damage still counts).
#[derive(Clone, Debug)]
struct Enemy {
    /// Lowest threat row and contribution row seen (row id, player):
    /// pulled by / first hit. Kept if the rows go later.
    puller: Option<(i64, String)>,
    first_hit: Option<(i64, String)>,
    max_health: Option<f64>,
    health: Option<f64>,
    alive: bool,
    players: HashMap<String, Sample>,
    /// Its aggro list now (player → threat); emptied when it dies.
    threat: HashMap<String, f64>,
}

impl Enemy {
    fn damage(&self, sample: &Sample) -> Option<f64> {
        self.max_health.map(|h| sample.counted() * h / FULL_CONTRIBUTION)
    }
}

/// A group of fights (one enemy type in a room, or one enemy) and every
/// player's damage to it since the meter saw it.
#[derive(Clone, Debug)]
pub struct Segment {
    pub key: String,
    pub name: Option<String>,
    /// The type's max health (the biggest seen in the group).
    pub max_health: Option<f64>,
    /// Last time any contribution went up.
    pub last_hit_at: f64,
    /// When its last live enemy went (None while any is alive).
    pub ended_at: Option<f64>,
    /// An enemy was first seen with a lot already done: only damage after
    /// that counts.
    pub joined_late: bool,
    enemies: HashMap<String, Enemy>,
    names: HashMap<String, String>,
    /// Time with live enemies before the current stretch, and when the
    /// current stretch started (DPS doesn't drop between pulls).
    fought: f64,
    fighting_since: Option<f64>,
    /// Windups of its live enemies, soonest first.
    casts: Vec<Cast>,
}

/// The player's place on an enemy's aggro list (cast bar's threat bar).
#[derive(Clone, Debug, PartialEq)]
pub struct ThreatStanding {
    /// The player's threat.
    pub mine: f64,
    /// The highest threat on the list, and whose (the player's own when
    /// they're on top; ties go to the player).
    pub top: f64,
    pub top_player: String,
    /// Highest threat of anyone else (0 when alone on the list).
    pub next: f64,
    /// The enemy's max health (the threat alert skips small ones).
    pub max_health: Option<f64>,
}

impl ThreatStanding {
    /// The player's threat / the top threat (0–1); 1 while on top.
    pub fn fraction(&self) -> f64 {
        if self.top > 0.0 { (self.mine / self.top).clamp(0.0, 1.0) } else { 1.0 }
    }
}

/// Default threat alert: at 90% of the top threat (user request).
pub const DEFAULT_THREAT_ALERT_PERCENT: u32 = 90;
/// The threat alert only sounds for enemies with more max health than
/// this (user request: "only for enemies > 1k hp").
pub const THREAT_ALERT_MIN_HEALTH: f64 = 1000.0;
/// The threat alert re-arms once the player's share drops this far (of
/// the top threat) under the alert's, so hovering around it doesn't
/// repeat the sound.
const THREAT_REARM: f64 = 0.1;

/// Threat sound cue (user request: a sound when threat reaches a set
/// percent of the top threat): once per crossing, re-armed below the
/// line by [`THREAT_REARM`] or when there's no standing (fight over,
/// off the list). Alone on the list (nobody else has threat) doesn't
/// count: you'd be at 100% on every mob you solo.
#[derive(Debug)]
pub struct ThreatCue {
    armed: bool,
}

impl Default for ThreatCue {
    fn default() -> Self {
        ThreatCue { armed: true }
    }
}

impl ThreatCue {
    /// `at`: the alert's share of the top threat (0-1). True = play it.
    pub fn update(&mut self, standing: Option<&ThreatStanding>, at: f64) -> bool {
        let fraction = standing
            .filter(|t| t.next > 0.0 && t.max_health.is_some_and(|h| h > THREAT_ALERT_MIN_HEALTH))
            .map_or(0.0, ThreatStanding::fraction);
        if fraction >= at && self.armed {
            self.armed = false;
            return true;
        }
        if fraction < at - THREAT_REARM {
            self.armed = true;
        }
        false
    }
}

/// One row of the meter's threat view.
#[derive(Clone, Debug, PartialEq)]
pub struct ThreatRow {
    /// 1-based, by threat.
    pub rank: usize,
    pub player: String,
    pub name: Option<String>,
    pub threat: f64,
    /// Of the top threat (0-1).
    pub share: f64,
    pub is_self: bool,
}

/// One meter row.
#[derive(Clone, Debug, PartialEq)]
pub struct MeterRow {
    /// 1-based, by damage.
    pub rank: usize,
    pub player: String,
    pub name: Option<String>,
    /// Damage counted (None while an enemy's max health is unknown).
    pub damage: Option<f64>,
    pub dps: Option<f64>,
    /// Contribution counted (‰ of one enemy's health, summed over the
    /// group): ranks when damage is unknown.
    pub counted: f64,
    /// Share of everyone's damage to the group (0–1).
    pub share: f64,
    pub is_self: bool,
}

impl Segment {
    fn new(key: String) -> Self {
        Segment {
            key,
            name: None,
            max_health: None,
            last_hit_at: 0.0,
            ended_at: None,
            joined_late: false,
            enemies: HashMap::new(),
            names: HashMap::new(),
            fought: 0.0,
            fighting_since: None,
            casts: Vec::new(),
        }
    }

    /// Attacks its live enemies are winding up, soonest first.
    pub fn casts(&self) -> &[Cast] {
        &self.casts
    }

    /// `fights`: this group's enemies that are alive now; others it saw
    /// before are dead.
    fn update(&mut self, fights: &[&Fight], now: f64) {
        self.casts = fights.iter().flat_map(|f| f.casts.iter().cloned()).collect();
        self.casts.sort_by(|a, b| a.lands_at.total_cmp(&b.lands_at));
        let mut fresh_start = false;
        for e in self.enemies.values_mut() {
            e.alive = false;
            e.threat.clear();
        }
        for f in fights {
            self.name = f.name.clone().or(self.name.take());
            if let Some(h) = f.max_health {
                self.max_health = Some(self.max_health.map_or(h, |m| m.max(h)));
            }
            let enemy = self.enemies.entry(f.enemy.clone()).or_insert_with(|| {
                let late = f.done() > FRESH_CONTRIBUTION;
                self.joined_late |= late;
                fresh_start |= !late;
                let players = f
                    .contributions
                    .iter()
                    .map(|c| (c.player.clone(), Sample { baseline: if late { c.value } else { 0.0 }, value: c.value }))
                    .collect();
                self.last_hit_at = now;
                Enemy { puller: None, first_hit: None, max_health: None, health: None, alive: true, players, threat: HashMap::new() }
            });
            enemy.alive = true;
            enemy.max_health = f.max_health.or(enemy.max_health);
            enemy.health = f.health.or(enemy.health);
            let lowest = |current: &mut Option<(i64, String)>, row: i64, player: &str| {
                if current.as_ref().is_none_or(|(r, _)| row < *r) {
                    *current = Some((row, player.to_string()));
                }
            };
            for t in &f.threat {
                enemy.threat.insert(t.player.clone(), t.threat);
                lowest(&mut enemy.puller, t.row, &t.player);
                if let Some(name) = &t.name {
                    self.names.insert(t.player.clone(), name.clone());
                }
            }
            for c in &f.contributions {
                lowest(&mut enemy.first_hit, c.row, &c.player);
                let sample = enemy.players.entry(c.player.clone()).or_insert(Sample { baseline: 0.0, value: 0.0 });
                if c.value > sample.value {
                    self.last_hit_at = now;
                }
                sample.value = c.value;
                if let Some(name) = &c.name {
                    self.names.insert(c.player.clone(), name.clone());
                }
            }
        }
        let alive = self.alive() > 0;
        match (alive, self.fighting_since) {
            (true, None) => {
                self.fighting_since = Some(if fresh_start { now - FIRST_HIT } else { now });
                self.ended_at = None;
            }
            (false, Some(since)) => {
                self.fought += (self.last_hit_at - since).max(0.0);
                self.fighting_since = None;
                self.ended_at = Some(now);
            }
            _ => {}
        }
    }

    /// Who the group's first enemy (lowest id: spawned first) aggroed on
    /// first, and who damaged it first (player ids; names via
    /// [`Self::name_of`]). For a boss, its own.
    pub fn pull(&self) -> (Option<String>, Option<String>) {
        let first = self.enemies.iter().min_by_key(|(id, _)| id.parse::<i64>().unwrap_or(i64::MAX)).map(|(_, e)| e);
        let Some(e) = first else { return (None, None) };
        (e.puller.as_ref().map(|p| p.1.clone()), e.first_hit.as_ref().map(|p| p.1.clone()))
    }

    /// The player's threat on the group's main live enemy (the biggest,
    /// then the first spawned: the boss over its adds), when they're on
    /// its aggro list.
    pub fn threat(&self, user: &str) -> Option<ThreatStanding> {
        let enemy = self.main_threat_enemy(|e| e.threat.contains_key(user))?;
        let mine = enemy.threat[user];
        let (next_player, next) = enemy
            .threat
            .iter()
            .filter(|(p, _)| p.as_str() != user)
            .max_by(|a, b| a.1.total_cmp(b.1).then(b.0.cmp(a.0)))
            .map_or((None, 0.0), |(p, t)| (Some(p.clone()), *t));
        let (top_player, top) = match next_player {
            Some(p) if next > mine => (p, next),
            _ => (user.to_string(), mine),
        };
        Some(ThreatStanding { mine, top, top_player, next, max_health: enemy.max_health })
    }

    /// The group's main live enemy (the biggest, then the first spawned)
    /// among those passing `keep`.
    fn main_threat_enemy(&self, keep: impl Fn(&Enemy) -> bool) -> Option<&Enemy> {
        self.enemies
            .iter()
            .filter(|(_, e)| e.alive && keep(e))
            .max_by(|(a_id, a), (b_id, b)| {
                let id = |s: &str| s.parse::<i64>().unwrap_or(i64::MAX);
                a.max_health.unwrap_or(0.0).total_cmp(&b.max_health.unwrap_or(0.0)).then(id(b_id).cmp(&id(a_id)))
            })
            .map(|(_, e)| e)
    }

    /// The main live enemy's aggro list (the DPS meter's threat view,
    /// user request), most threat first; the same enemy as
    /// [`Self::threat`] when the player is on it.
    pub fn threat_rows(&self, user: &str) -> Vec<ThreatRow> {
        let Some(enemy) = self
            .main_threat_enemy(|e| e.threat.contains_key(user))
            .or_else(|| self.main_threat_enemy(|e| !e.threat.is_empty()))
        else {
            return Vec::new();
        };
        let top = enemy.threat.values().copied().fold(0.0, f64::max);
        let mut rows: Vec<ThreatRow> = enemy
            .threat
            .iter()
            .map(|(player, &threat)| ThreatRow {
                rank: 0,
                player: player.clone(),
                name: self.names.get(player).cloned(),
                threat,
                share: if top > 0.0 { threat / top } else { 0.0 },
                is_self: player == user,
            })
            .collect();
        rows.sort_by(|a, b| b.threat.total_cmp(&a.threat).then(a.player.cmp(&b.player)));
        for (i, r) in rows.iter_mut().enumerate() {
            r.rank = i + 1;
        }
        rows
    }

    pub fn name_of(&self, player: &str) -> Option<&str> {
        self.names.get(player).map(String::as_str)
    }

    /// Enemies of the group alive right now.
    pub fn alive(&self) -> usize {
        self.enemies.values().filter(|e| e.alive).count()
    }

    /// Enemies of the group seen (alive and dead).
    pub fn seen(&self) -> usize {
        self.enemies.len()
    }

    /// Health left / max over the live enemies whose health is known.
    pub fn health(&self) -> Option<(f64, f64)> {
        let live: Vec<(f64, f64)> =
            self.enemies.values().filter(|e| e.alive).filter_map(|e| Some((e.health?, e.max_health?))).collect();
        (!live.is_empty()).then(|| live.iter().fold((0.0, 0.0), |(h, m), (eh, em)| (h + eh, m + em)))
    }

    /// The player has hit a live enemy of the group.
    fn fighting(&self, user: &str) -> bool {
        self.enemies.values().any(|e| e.alive && e.players.contains_key(user))
    }

    /// Which group to show: the player's own fight over others', then the
    /// biggest enemy (the boss over its adds).
    fn priority(&self, user: &str) -> (bool, i64) {
        (self.fighting(user), self.max_health.unwrap_or(0.0) as i64)
    }

    /// Seconds with live enemies (at least 1s): gaps between pulls of the
    /// group don't count, a stretch ends at its last hit.
    pub fn duration(&self, now: f64) -> f64 {
        (self.fought + self.fighting_since.map_or(0.0, |s| now - s)).max(1.0)
    }

    /// Players by damage (ties: contribution), most first.
    pub fn rows(&self, user: &str, now: f64) -> Vec<MeterRow> {
        let duration = self.duration(now);
        let known = self.enemies.values().all(|e| e.max_health.is_some());
        let mut totals: HashMap<&str, (f64, f64)> = HashMap::new();
        for e in self.enemies.values() {
            for (player, s) in &e.players {
                let t = totals.entry(player.as_str()).or_default();
                t.0 += e.damage(s).unwrap_or(0.0);
                t.1 += s.counted();
            }
        }
        let all_damage: f64 = totals.values().map(|t| t.0).sum();
        let all_counted: f64 = totals.values().map(|t| t.1).sum();
        let mut rows: Vec<MeterRow> = totals
            .into_iter()
            .filter(|(player, (_, counted))| *counted > 0.0 || *player == user)
            .map(|(player, (damage, counted))| MeterRow {
                rank: 0,
                player: player.to_string(),
                name: self.names.get(player).cloned(),
                damage: known.then_some(damage),
                dps: known.then_some(damage / duration),
                counted,
                share: if known && all_damage > 0.0 {
                    damage / all_damage
                } else if all_counted > 0.0 {
                    counted / all_counted
                } else {
                    0.0
                },
                is_self: player == user,
            })
            .collect();
        rows.sort_by(|a, b| {
            let by = |r: &MeterRow| r.damage.unwrap_or(r.counted);
            by(b).total_cmp(&by(a)).then(b.counted.total_cmp(&a.counted)).then(a.player.cmp(&b.player))
        });
        for (i, r) in rows.iter_mut().enumerate() {
            r.rank = i + 1;
        }
        rows
    }

    /// Everyone's DPS together.
    pub fn group_dps(&self, now: f64) -> Option<f64> {
        let mut damage = 0.0;
        for e in self.enemies.values() {
            for s in e.players.values() {
                damage += e.damage(s)?;
            }
        }
        Some(damage / self.duration(now))
    }
}

/// Keeps the groups being fought (start times, baselines, damage of dead
/// enemies) and picks the one to show.
#[derive(Default)]
pub struct DpsMeter {
    groups: HashMap<String, Segment>,
    shown: Option<String>,
}

impl DpsMeter {
    pub fn segment(&self) -> Option<&Segment> {
        self.groups.get(self.shown.as_ref()?)
    }

    /// `fights`: every enemy with contribution rows the feed has (the
    /// player's own, and others' in the same dungeon room). `room`: the
    /// player's dungeon room (dimension), None outside one.
    pub fn update(&mut self, user: &str, fights: &[Fight], room: Option<i64>, now: f64) {
        let mut by_group: HashMap<String, Vec<&Fight>> = HashMap::new();
        for f in fights.iter().filter(|f| !f.contributions.is_empty()) {
            by_group.entry(group_key(f, room)).or_default().push(f);
        }
        for key in by_group.keys() {
            self.groups.entry(key.clone()).or_insert_with(|| Segment::new(key.clone()));
        }
        for (key, group) in self.groups.iter_mut() {
            group.update(by_group.get(key).map(Vec::as_slice).unwrap_or(&[]), now);
        }
        // Forget ended groups that aren't shown: another room's, or single
        // enemies (a new one of the same room and type joins its group
        // again while it's kept, so room groups stay while in the room).
        let room_prefix = room.map(|r| format!("{r}:"));
        let shown = self.shown.clone();
        self.groups.retain(|key, g| {
            g.alive() > 0 || Some(key) == shown.as_ref() || room_prefix.as_ref().is_some_and(|p| key.starts_with(p))
        });

        let best = self.groups.values().filter(|g| g.alive() > 0).max_by_key(|g| g.priority(user)).map(|g| g.key.clone());
        let Some(best) = best else { return };
        let switch = match self.segment() {
            None => true,
            // Still going: only for a fight that matters more (the player
            // hit the boss after an add).
            Some(cur) if cur.alive() > 0 => self.groups[&best].priority(user) > cur.priority(user),
            // Ended: the player's next fight right away, others' after a
            // while.
            Some(cur) => self.groups[&best].fighting(user) || now - cur.ended_at.unwrap_or(now) >= ENDED_HOLD,
        };
        if switch {
            self.shown = Some(best);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fight(enemy: &str, kind: i64, max_health: f64, contributions: &[(&str, f64)]) -> Fight {
        Fight {
            enemy: enemy.into(),
            kind: Some(kind),
            name: Some(format!("Kind {kind}")),
            max_health: Some(max_health),
            health: Some(max_health),
            contributions: contributions
                .iter()
                .enumerate()
                .map(|(i, (p, v))| Contribution { row: i as i64, player: p.to_string(), name: None, value: *v })
                .collect(),
            threat: Vec::new(),
            casts: Vec::new(),
        }
    }

    #[test]
    fn dps_from_contribution() {
        let mut meter = DpsMeter::default();
        // Fresh pull: first hit by "a" (counts from one hit before).
        meter.update("me", &[fight("boss", 61, 2500.0, &[("a", 4.0)])], Some(380), 100.0);
        // 10s in: a did 100‰ (250 damage), me 40‰ (100 damage).
        meter.update("me", &[fight("boss", 61, 2500.0, &[("a", 100.0), ("me", 40.0)])], Some(380), 110.0);
        let s = meter.segment().unwrap();
        assert!(!s.joined_late);
        let rows = s.rows("me", 110.0);
        assert_eq!(rows.iter().map(|r| r.player.as_str()).collect::<Vec<_>>(), ["a", "me"]);
        assert_eq!(rows[0].damage, Some(250.0));
        assert!((rows[0].dps.unwrap() - 250.0 / 11.0).abs() < 1e-9);
        assert!((rows[0].share - 250.0 / 350.0).abs() < 1e-9);
        assert!(rows[1].is_self && rows[1].rank == 2);
        assert!((s.group_dps(110.0).unwrap() - 350.0 / 11.0).abs() < 1e-9);
    }

    #[test]
    fn joined_late_counts_from_first_sight() {
        let mut meter = DpsMeter::default();
        meter.update("me", &[fight("boss", 61, 1000.0, &[("a", 300.0), ("me", 10.0)])], Some(380), 50.0);
        meter.update("me", &[fight("boss", 61, 1000.0, &[("a", 320.0), ("me", 60.0), ("b", 5.0)])], Some(380), 60.0);
        let s = meter.segment().unwrap();
        assert!(s.joined_late);
        let rows = s.rows("me", 60.0);
        // me: +50 ‰ = 50 damage over 10s; a: +20; b new: 5.
        assert_eq!(rows.iter().map(|r| (r.player.as_str(), r.damage.unwrap())).collect::<Vec<_>>(), [("me", 50.0), ("a", 20.0), ("b", 5.0)]);
        assert_eq!(rows[0].dps, Some(5.0));
    }

    #[test]
    fn same_type_in_a_room_is_summed() {
        let mut meter = DpsMeter::default();
        let room = Some(380);
        // Two skirmishers (500 hp) at once, then the first dies.
        meter.update("me", &[fight("s1", 60, 500.0, &[("me", 10.0)]), fight("s2", 60, 500.0, &[("a", 10.0)])], room, 0.0);
        meter.update("me", &[fight("s1", 60, 500.0, &[("me", 600.0), ("a", 400.0)]), fight("s2", 60, 500.0, &[("a", 200.0)])], room, 9.0);
        meter.update("me", &[fight("s2", 60, 500.0, &[("a", 300.0), ("me", 100.0)])], room, 10.0);
        let s = meter.segment().unwrap();
        assert_eq!((s.alive(), s.seen()), (1, 2));
        let rows = s.rows("me", 10.0);
        // a: 400 ‰ of s1 + 300 ‰ of s2 = 350 damage; me: 300 + 50.
        assert_eq!(rows.iter().map(|r| (r.player.as_str(), r.damage.unwrap())).collect::<Vec<_>>(), [("a", 350.0), ("me", 350.0)]);
        // All dead: the timer stops at the last hit; the next one in the
        // room joins the same group and the gap doesn't count.
        meter.update("me", &[], room, 15.0);
        let s = meter.segment().unwrap();
        assert_eq!(s.ended_at, Some(15.0));
        assert_eq!(s.duration(100.0), 11.0);
        meter.update("me", &[fight("s3", 60, 500.0, &[("me", 20.0)])], room, 100.0);
        let s = meter.segment().unwrap();
        assert_eq!((s.alive(), s.seen()), (1, 3));
        assert_eq!(s.duration(104.0), 11.0 + 5.0);
        assert_eq!(s.rows("me", 104.0)[0].damage, Some(360.0));
        // Outside a room (overworld) every enemy is its own.
        let mut meter = DpsMeter::default();
        meter.update("me", &[fight("d1", 9, 100.0, &[("me", 5.0)]), fight("d2", 9, 200.0, &[("me", 5.0)])], None, 0.0);
        assert_eq!(meter.segment().unwrap().seen(), 1);
        assert_eq!(meter.segment().unwrap().key, "enemy:d2");
    }

    #[test]
    fn pulled_by_and_first_hit() {
        let mut meter = DpsMeter::default();
        let threat = |row: i64, player: &str| Threat { row, player: player.into(), name: Some(format!("N{player}")), threat: 0.0 };
        // Seen live: the boss aggroes "a" (walked into range), "b" hits
        // first; rows arrive in any order, the lowest id wins.
        let mut boss = fight("boss", 61, 2500.0, &[]);
        boss.contributions = vec![
            Contribution { row: 30, player: "me".into(), name: None, value: 2.0 },
            Contribution { row: 20, player: "b".into(), name: None, value: 5.0 },
        ];
        boss.threat = vec![threat(25, "b"), threat(10, "a")];
        meter.update("me", &[boss.clone()], Some(380), 0.0);
        let s = meter.segment().unwrap();
        assert_eq!(s.pull(), (Some("a".into()), Some("b".into())));
        assert_eq!(s.name_of("a"), Some("Na"));
        // "a"'s threat row going (died) doesn't change who pulled it.
        boss.threat.retain(|t| t.player != "a");
        meter.update("me", &[boss], Some(380), 1.0);
        assert_eq!(meter.segment().unwrap().pull().0.as_deref(), Some("a"));
    }

    #[test]
    fn threat_standing_on_the_main_enemy() {
        let mut meter = DpsMeter::default();
        let threat = |row: i64, player: &str, t: f64| Threat { row, player: player.into(), name: None, threat: t };
        let mut boss = fight("2", 61, 2500.0, &[("me", 5.0)]);
        boss.threat = vec![threat(1, "tank", 800.0), threat(2, "me", 600.0)];
        let mut add = fight("1", 61, 100.0, &[("me", 5.0)]);
        add.threat = vec![threat(3, "me", 50.0)];
        meter.update("me", &[boss.clone(), add], Some(380), 0.0);
        let t = meter.segment().unwrap().threat("me").unwrap();
        // The boss (bigger), not the add the player tops.
        assert_eq!((t.mine, t.top, t.next, t.top_player.as_str()), (600.0, 800.0, 800.0, "tank"));
        assert!(t.top_player != "me" && (t.fraction() - 0.75).abs() < 1e-9);
        // The player overtakes: on top, next = the tank.
        boss.threat = vec![threat(1, "tank", 800.0), threat(2, "me", 900.0)];
        meter.update("me", &[boss.clone()], Some(380), 1.0);
        let t = meter.segment().unwrap().threat("me").unwrap();
        assert!(t.top_player == "me" && t.fraction() == 1.0 && t.next == 800.0);
        let rows = meter.segment().unwrap().threat_rows("me");
        assert_eq!(rows.iter().map(|r| (r.rank, r.player.as_str(), r.is_self)).collect::<Vec<_>>(), [(1, "me", true), (2, "tank", false)]);
        assert!((rows[1].share - 800.0 / 900.0).abs() < 1e-9);
        // Not on the list, or the enemy dead: nothing.
        boss.threat = vec![threat(1, "tank", 800.0)];
        meter.update("me", &[boss], Some(380), 2.0);
        assert_eq!(meter.segment().unwrap().threat("me"), None);
        // The view still lists the boss's aggro list.
        assert_eq!(meter.segment().unwrap().threat_rows("me").len(), 1);
        meter.update("me", &[], Some(380), 3.0);
        assert_eq!(meter.segment().unwrap().threat("me"), None);
    }

    #[test]
    fn threat_cue_once_per_crossing() {
        let standing = |mine: f64, other: f64| {
            let (top, top_player) = if mine >= other { (mine, "me") } else { (other, "tank") };
            ThreatStanding { mine, top, top_player: top_player.into(), next: other, max_health: Some(2500.0) }
        };
        let mut cue = ThreatCue::default();
        assert!(!cue.update(Some(&standing(500.0, 1000.0)), 0.9));
        assert!(cue.update(Some(&standing(900.0, 1000.0)), 0.9));
        // Still above, on top, dipping a little: once.
        assert!(!cue.update(Some(&standing(1200.0, 1000.0)), 0.9));
        assert!(!cue.update(Some(&standing(850.0, 1000.0)), 0.9));
        assert!(!cue.update(Some(&standing(950.0, 1000.0)), 0.9));
        // Well under re-arms.
        assert!(!cue.update(Some(&standing(700.0, 1000.0)), 0.9));
        assert!(cue.update(Some(&standing(950.0, 1000.0)), 0.9));
        // Fight over re-arms; alone on the list never sounds.
        assert!(!cue.update(None, 0.9));
        assert!(!cue.update(Some(&standing(300.0, 0.0)), 0.9));
        assert!(cue.update(Some(&standing(300.0, 10.0)), 0.9));
        // Small enemies (1k max health or less) never sound.
        let mut cue = ThreatCue::default();
        let small = ThreatStanding { max_health: Some(1000.0), ..standing(950.0, 1000.0) };
        assert!(!cue.update(Some(&small), 0.9));
        assert!(!cue.update(Some(&ThreatStanding { max_health: None, ..small }), 0.9));
    }

    #[test]
    fn picks_own_and_biggest_and_holds_after_death() {
        let mut meter = DpsMeter::default();
        let room = Some(380);
        let add = fight("add", 54, 150.0, &[("me", 5.0)]);
        let boss = fight("boss", 61, 2500.0, &[("a", 5.0)]);
        // Others on the boss, the player on an add: the player's own fight.
        meter.update("me", &[add.clone(), boss.clone()], room, 0.0);
        assert_eq!(meter.segment().unwrap().key, "380:54");
        // The player hits the boss too: the boss (bigger).
        let boss_hit = fight("boss", 61, 2500.0, &[("a", 9.0), ("me", 3.0)]);
        meter.update("me", &[add.clone(), boss_hit.clone()], room, 2.0);
        assert_eq!(meter.segment().unwrap().key, "380:61");
        // The add dying doesn't matter; the boss dying ends the group.
        meter.update("me", &[boss_hit.clone()], room, 3.0);
        meter.update("me", &[], room, 20.0);
        assert_eq!(meter.segment().unwrap().ended_at, Some(20.0));
        // Others fighting trash: held for a while.
        let trash = fight("trash", 55, 100.0, &[("a", 50.0)]);
        meter.update("me", &[trash.clone()], room, 30.0);
        assert_eq!(meter.segment().unwrap().key, "380:61");
        meter.update("me", &[trash], room, 20.0 + ENDED_HOLD);
        assert_eq!(meter.segment().unwrap().key, "380:55");
        // The player's own fight replaces an ended one right away.
        meter.update("me", &[], room, 60.0);
        meter.update("me", &[add], room, 61.0);
        assert_eq!(meter.segment().unwrap().key, "380:54");
    }
}
