//! DPS meter (user request: "like WoW addons", for the Starseeker Armory
//! boss whose loot depends on contribution). From the relay's
//! `contribution_state` = [entity_id, player_entity_id, enemy_entity_id,
//! contribution]: one row per player per enemy, a running total in
//! **thousandths of the enemy's max health** (every enemy killed so far had
//! its rows add up to exactly 1000), deleted when the enemy dies. So damage
//! = contribution × max_health / 1000 (`enemy_desc.max_health`; scaling
//! with the player count only adds armor). See AGENTS.md "DPS meter".

use std::collections::HashMap;

/// Contribution is per mille of the enemy's max health.
pub const FULL_CONTRIBUTION: f64 = 1000.0;
/// A segment first seen with more than this much contribution (‰) already
/// done started before the meter saw it: only what's done after counts.
const FRESH_CONTRIBUTION: f64 = 30.0;
/// A fight first seen fresh started about one hit before.
const FIRST_HIT: f64 = 1.0;
/// An ended fight stays shown this long before a fight the player isn't
/// in (others in the room) replaces it; one of the player's own replaces
/// it right away.
const ENDED_HOLD: f64 = 30.0;

/// One player's contribution to one enemy.
#[derive(Clone, Debug, PartialEq)]
pub struct Contribution {
    pub player: String,
    pub name: Option<String>,
    /// ‰ of the enemy's max health.
    pub value: f64,
}

/// An enemy that's being fought (has contribution rows).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Fight {
    pub enemy: String,
    pub name: Option<String>,
    pub max_health: Option<f64>,
    pub health: Option<f64>,
    pub contributions: Vec<Contribution>,
}

impl Fight {
    fn has(&self, player: &str) -> bool {
        self.contributions.iter().any(|c| c.player == player)
    }

    /// Which fight to show: the player's own over others', then the
    /// biggest enemy (the boss over its adds).
    fn priority(&self, user: &str) -> (bool, i64) {
        (self.has(user), self.max_health.unwrap_or(0.0) as i64)
    }
}

#[derive(Clone, Debug)]
struct Sample {
    name: Option<String>,
    /// Contribution when the meter first saw it (0 unless the fight was
    /// joined late).
    baseline: f64,
    value: f64,
}

/// The fight the meter shows, from when it was first seen.
#[derive(Clone, Debug)]
pub struct Segment {
    pub enemy: String,
    pub name: Option<String>,
    pub max_health: Option<f64>,
    pub health: Option<f64>,
    pub started_at: f64,
    /// Last time any contribution went up.
    pub last_hit_at: f64,
    /// The enemy's rows are gone (died, or reset).
    pub ended_at: Option<f64>,
    /// First seen with a lot already done: only damage after that counts.
    pub joined_late: bool,
    players: HashMap<String, Sample>,
}

/// One meter row.
#[derive(Clone, Debug, PartialEq)]
pub struct MeterRow {
    /// 1-based, by damage counted.
    pub rank: usize,
    pub player: String,
    pub name: Option<String>,
    /// Damage counted in this segment (None without the enemy's max health).
    pub damage: Option<f64>,
    pub dps: Option<f64>,
    /// Counted contribution (‰): what the ranking and DPS use.
    pub counted: f64,
    /// Total contribution (‰ of max health), what the loot uses.
    pub contribution: f64,
    pub is_self: bool,
}

impl Segment {
    fn new(fight: &Fight, now: f64) -> Self {
        let done: f64 = fight.contributions.iter().map(|c| c.value).sum();
        let joined_late = done > FRESH_CONTRIBUTION;
        let players = fight
            .contributions
            .iter()
            .map(|c| {
                let baseline = if joined_late { c.value } else { 0.0 };
                (c.player.clone(), Sample { name: c.name.clone(), baseline, value: c.value })
            })
            .collect();
        Segment {
            enemy: fight.enemy.clone(),
            name: fight.name.clone(),
            max_health: fight.max_health,
            health: fight.health,
            started_at: if joined_late { now } else { now - FIRST_HIT },
            last_hit_at: now,
            ended_at: None,
            joined_late,
            players,
        }
    }

    fn update(&mut self, fight: &Fight, now: f64) {
        self.name = fight.name.clone().or(self.name.take());
        self.max_health = fight.max_health.or(self.max_health);
        self.health = fight.health.or(self.health);
        for c in &fight.contributions {
            let sample = self.players.entry(c.player.clone()).or_insert(Sample { name: None, baseline: 0.0, value: 0.0 });
            if c.value > sample.value {
                self.last_hit_at = now;
            }
            sample.value = c.value;
            if c.name.is_some() {
                sample.name = c.name.clone();
            }
        }
    }

    /// Seconds the DPS is over: start to now, or to the last hit once
    /// ended (at least 1s).
    pub fn duration(&self, now: f64) -> f64 {
        let end = if self.ended_at.is_some() { self.last_hit_at } else { now };
        (end - self.started_at).max(1.0)
    }

    /// Players by damage counted (ties: total contribution), most first.
    pub fn rows(&self, user: &str, now: f64) -> Vec<MeterRow> {
        let duration = self.duration(now);
        let mut rows: Vec<MeterRow> = self
            .players
            .iter()
            .map(|(player, s)| {
                let counted = (s.value - s.baseline).max(0.0);
                let damage = self.max_health.map(|h| counted * h / FULL_CONTRIBUTION);
                MeterRow {
                    rank: 0,
                    player: player.clone(),
                    name: s.name.clone(),
                    damage,
                    dps: damage.map(|d| d / duration),
                    counted,
                    contribution: s.value,
                    is_self: player == user,
                }
            })
            .filter(|r| r.counted > 0.0 || r.is_self && r.contribution > 0.0)
            .collect();
        rows.sort_by(|a, b| b.counted.total_cmp(&a.counted).then(b.contribution.total_cmp(&a.contribution)).then(a.player.cmp(&b.player)));
        for (i, r) in rows.iter_mut().enumerate() {
            r.rank = i + 1;
        }
        rows
    }

    /// Everyone's DPS together.
    pub fn group_dps(&self, now: f64) -> Option<f64> {
        let counted: f64 = self.players.values().map(|s| (s.value - s.baseline).max(0.0)).sum();
        self.max_health.map(|h| counted * h / FULL_CONTRIBUTION / self.duration(now))
    }
}

/// Picks the fight to show from the fights the relay reports and keeps its
/// segment (start time, per-player baselines) across updates.
#[derive(Default)]
pub struct DpsMeter {
    pub segment: Option<Segment>,
}

impl DpsMeter {
    /// `fights`: every enemy with contribution rows the feed has (the
    /// player's own, and others' in the same dungeon room).
    pub fn update(&mut self, user: &str, fights: &[Fight], now: f64) {
        let best = fights.iter().filter(|f| !f.contributions.is_empty()).max_by_key(|f| f.priority(user));
        let current = self.segment.as_ref().and_then(|s| fights.iter().find(|f| f.enemy == s.enemy));
        match (current, best) {
            // Still going: switch only to a fight that matters more (the
            // player hit the boss after an add).
            (Some(cur), Some(best)) if best.enemy != cur.enemy && best.priority(user) > cur.priority(user) => {
                self.segment = Some(Segment::new(best, now));
            }
            (Some(cur), _) => {
                if let Some(s) = self.segment.as_mut() {
                    s.update(cur, now);
                    s.ended_at = None;
                }
            }
            (None, best) => {
                if let Some(s) = self.segment.as_mut() {
                    s.ended_at.get_or_insert(now);
                }
                let Some(best) = best else { return };
                let replace = match &self.segment {
                    None => true,
                    Some(s) => best.has(user) || now - s.ended_at.unwrap_or(now) >= ENDED_HOLD,
                };
                if replace {
                    self.segment = Some(Segment::new(best, now));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fight(enemy: &str, max_health: f64, contributions: &[(&str, f64)]) -> Fight {
        Fight {
            enemy: enemy.into(),
            name: Some(format!("Enemy {enemy}")),
            max_health: Some(max_health),
            health: Some(max_health),
            contributions: contributions.iter().map(|(p, v)| Contribution { player: p.to_string(), name: None, value: *v }).collect(),
        }
    }

    #[test]
    fn dps_from_contribution() {
        let mut meter = DpsMeter::default();
        // Fresh pull: first hit by "a" (counts from one hit before).
        meter.update("me", &[fight("boss", 2500.0, &[("a", 4.0)])], 100.0);
        // 10s in: a did 100‰ (250 damage), me 40‰ (100 damage).
        meter.update("me", &[fight("boss", 2500.0, &[("a", 100.0), ("me", 40.0)])], 110.0);
        let s = meter.segment.as_ref().unwrap();
        assert!(!s.joined_late);
        let rows = s.rows("me", 110.0);
        assert_eq!(rows.iter().map(|r| r.player.as_str()).collect::<Vec<_>>(), ["a", "me"]);
        assert_eq!(rows[0].damage, Some(250.0));
        assert!((rows[0].dps.unwrap() - 250.0 / 11.0).abs() < 1e-9);
        assert!(rows[1].is_self && rows[1].rank == 2);
        assert!((s.group_dps(110.0).unwrap() - 350.0 / 11.0).abs() < 1e-9);
    }

    #[test]
    fn joined_late_counts_from_first_sight() {
        let mut meter = DpsMeter::default();
        meter.update("me", &[fight("boss", 1000.0, &[("a", 300.0), ("me", 10.0)])], 50.0);
        meter.update("me", &[fight("boss", 1000.0, &[("a", 320.0), ("me", 60.0), ("b", 5.0)])], 60.0);
        let s = meter.segment.as_ref().unwrap();
        assert!(s.joined_late);
        let rows = s.rows("me", 60.0);
        // me: +50 ‰ = 50 damage over 10s; a: +20; b new: 5.
        assert_eq!(rows.iter().map(|r| (r.player.as_str(), r.damage.unwrap())).collect::<Vec<_>>(), [("me", 50.0), ("a", 20.0), ("b", 5.0)]);
        assert_eq!(rows[0].dps, Some(5.0));
        assert_eq!(rows[1].contribution, 320.0);
    }

    #[test]
    fn picks_own_and_biggest_and_holds_after_death() {
        let mut meter = DpsMeter::default();
        let add = fight("add", 150.0, &[("me", 5.0)]);
        let boss = fight("boss", 2500.0, &[("a", 5.0)]);
        // Others on the boss, the player on an add: the player's own fight.
        meter.update("me", &[add.clone(), boss.clone()], 0.0);
        assert_eq!(meter.segment.as_ref().unwrap().enemy, "add");
        // The player hits the boss too: the boss (bigger).
        let boss_hit = fight("boss", 2500.0, &[("a", 9.0), ("me", 3.0)]);
        meter.update("me", &[add.clone(), boss_hit.clone()], 2.0);
        assert_eq!(meter.segment.as_ref().unwrap().enemy, "boss");
        // The add dying doesn't matter; the boss dying ends the segment
        // and freezes the timer at the last hit.
        meter.update("me", &[boss_hit.clone()], 3.0);
        meter.update("me", &[], 20.0);
        let s = meter.segment.as_ref().unwrap();
        assert_eq!(s.ended_at, Some(20.0));
        assert_eq!(s.duration(500.0), 2.0 - (2.0 - FIRST_HIT));
        // Others fighting trash in the room: held for a while.
        let trash = fight("trash", 100.0, &[("a", 50.0)]);
        meter.update("me", &[trash.clone()], 30.0);
        assert_eq!(meter.segment.as_ref().unwrap().enemy, "boss");
        meter.update("me", &[trash], 20.0 + ENDED_HOLD);
        assert_eq!(meter.segment.as_ref().unwrap().enemy, "trash");
        // The player's own fight replaces an ended one right away.
        meter.update("me", &[], 60.0);
        meter.update("me", &[add], 61.0);
        assert_eq!(meter.segment.as_ref().unwrap().enemy, "add");
    }
}
