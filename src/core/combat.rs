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

use super::types::BossWeakness;

/// Sound cue for the boss's weakness window (user request: a sound when
/// it activates, 1s before if it can be seen coming). Fires once per
/// window: at the cast (seen ~1s early) or, when the cast wasn't seen, when
/// the buff starts.
#[derive(Debug, Default)]
pub struct WeaknessCue {
    /// When the last alerted window started.
    last: Option<f64>,
}

/// A start this close to the last alerted one is the same window (the
/// cast's landing time vs the buff's start; the cooldown is 30s).
const SAME_WINDOW: f64 = 20.0;
/// A buff that started longer ago than this is old news (entering the
/// room mid-window, app start); leaves room for clock differences.
const FRESH: f64 = 10.0;

impl WeaknessCue {
    pub fn update(&mut self, weakness: Option<&BossWeakness>, now: f64) -> bool {
        let Some(w) = weakness else { return false };
        let Some(at) = w.casting_at.or(w.active.filter(|(_, end)| *end > now).map(|(start, _)| start)) else {
            return false;
        };
        if self.last.is_some_and(|last| (last - at).abs() < SAME_WINDOW) {
            return false;
        }
        self.last = Some(at);
        at > now - FRESH
    }
}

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
                Enemy { puller: None, first_hit: None, max_health: None, health: None, alive: true, players }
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
    fn weakness_cue_once_per_window() {
        let mut cue = WeaknessCue::default();
        let cast = |at| BossWeakness { casting_at: Some(at), active: None, ready_at: None };
        let buff = |start: f64| BossWeakness { casting_at: None, active: Some((start, start + 15.0)), ready_at: None };
        // An old window (app start, entering the room): nothing.
        assert!(!cue.update(Some(&buff(70.0)), 100.0));
        assert!(!cue.update(None, 100.0));
        // The cast is seen 1s early: alert; the buff that follows is the
        // same window.
        assert!(cue.update(Some(&cast(131.0)), 130.0));
        assert!(!cue.update(Some(&buff(131.1)), 131.2));
        // Next window, cast not seen: alert on the buff.
        assert!(cue.update(Some(&buff(162.0)), 162.3));
        assert!(!cue.update(Some(&buff(162.0)), 165.0));
        // Expired buff: nothing.
        assert!(!cue.update(Some(&buff(162.0)), 180.0));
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
