//! Inside a dungeon: what's special about some dungeons ([`DungeonProfile`],
//! user requests for the T7 Araknir Den), who's where (final room, boss
//! door), mobs left in the room, a boss mechanic's countdown, and the
//! alerts that come with them ([`DungeonRun`]). The entrances seen from
//! outside (respawns, range) are in [`crate::core::dungeons`]; the DPS
//! meter in [`crate::core::combat`].

/// A boss ability worth watching (user request: the T7 boss turning
/// defenseless): the combat action it casts, the buff that gives it, and
/// its cooldown. Ids from the catalog (`enemy_desc`, `combat_action_desc`,
/// `buff_desc`).
#[derive(Debug, PartialEq)]
pub struct BossMechanic {
    /// Shown name, e.g. "Defenseless".
    pub name: &'static str,
    /// `enemy_desc.enemy_type` of the boss that casts it.
    pub enemy_type: i64,
    /// `combat_action_desc.id` of the cast.
    pub action: i64,
    /// Its lead-in (cast → landing), seconds.
    pub lead_in: f64,
    /// `buff_desc.id` of the buff it gives the boss.
    pub buff: i64,
    /// Buff length, seconds (the bar's fallback when the buff's own
    /// duration isn't known).
    pub buff_duration: f64,
    /// Cooldown counted from the cast's landing, as the server stores it
    /// (`ability_state`: cooldown − lead-in).
    pub cooldown: f64,
}

/// What's special about one dungeon, by tier (`Dungeon::tier`, from the
/// building's function level). Everything a dungeon does differently is
/// switched here, so supporting another one is a new entry in
/// [`PROFILES`].
#[derive(Debug, PartialEq)]
pub struct DungeonProfile {
    pub tier: i64,
    pub name: &'static str,
    /// Alert when other players go into the boss room ([`BossRoomAlert`]).
    pub boss_room_alert: bool,
    /// Who's at the door to the boss room once the room before it is
    /// cleared ([`ExitGathering`]).
    pub boss_door: bool,
    /// The boss's mechanic: its countdown in the DPS meter and on the cast
    /// bar (which then shows only that, no windups; user request), and its
    /// sound.
    pub mechanic: Option<BossMechanic>,
}

/// The T7 dungeon. Its boss, the Araknir Nest (`enemy_desc` type 40;
/// 25,000 health, armor 50,000), casts "Defenseless" (1s lead-in, 30s
/// cooldown, self-targeted): a 15s buff that takes its armor away.
pub const ARAKNIR_DEN: DungeonProfile = DungeonProfile {
    tier: 7,
    name: "Araknir Den",
    boss_room_alert: true,
    boss_door: true,
    mechanic: Some(BossMechanic {
        name: "Defenseless",
        enemy_type: 40,
        action: 1996470085,
        lead_in: 1.0,
        buff: 1887542232,
        buff_duration: 15.0,
        cooldown: 29.0,
    }),
};

pub const PROFILES: [&DungeonProfile; 1] = [&ARAKNIR_DEN];

impl DungeonProfile {
    pub fn of_tier(tier: Option<i64>) -> Option<&'static DungeonProfile> {
        PROFILES.into_iter().find(|p| Some(p.tier) == tier)
    }

    /// "Araknir Den (T7)" (settings group).
    pub fn title(&self) -> String {
        format!("{} (T{})", self.name, self.tier)
    }
}

/// Every boss mechanic watched (relay lookups for the bosses in the room).
pub fn mechanics() -> impl Iterator<Item = &'static BossMechanic> {
    PROFILES.into_iter().filter_map(|p| p.mechanic.as_ref())
}

/// A boss mechanic's state in the player's room (the T7 boss lowering
/// its defenses: its "Defenseless" cast and buff).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BossWeakness {
    pub mechanic: &'static BossMechanic,
    /// When the cast lands (`attack_timer.scheduled_at`), while it's
    /// being cast.
    pub casting_at: Option<f64>,
    /// The buff's (start, end), the latest one.
    pub active: Option<(f64, f64)>,
    /// When the boss can start casting it again (its `ability_state`
    /// cooldown: last landing + [`BossMechanic::cooldown`], so the buff
    /// comes a lead-in later). Past = ready; when it actually casts is up
    /// to the game's enemy AI.
    pub ready_at: Option<f64>,
}

/// What the weakness countdown shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WeaknessPhase {
    /// Being cast: lands at this time.
    Casting(f64),
    /// The buff is on until this time.
    Active(f64),
    /// On cooldown until this time.
    Cooldown(f64),
    /// Off cooldown: can come any moment.
    Ready,
}

impl BossWeakness {
    pub fn phase(&self, now: f64) -> Option<WeaknessPhase> {
        if let Some(at) = self.casting_at.filter(|at| *at > now - 0.5) {
            return Some(WeaknessPhase::Casting(at));
        }
        if let Some((_, end)) = self.active.filter(|(start, end)| *start <= now + 1.0 && *end > now) {
            return Some(WeaknessPhase::Active(end));
        }
        match self.ready_at {
            Some(at) if at > now => Some(WeaknessPhase::Cooldown(at)),
            Some(_) => Some(WeaknessPhase::Ready),
            None => None,
        }
    }
}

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

/// Online players in the dungeon the player is in, and in its final
/// (boss) room (user request: is everyone at the boss?).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DungeonPresence {
    pub final_room: i64,
    pub in_final: usize,
    pub total: usize,
    /// The player is in the final room.
    pub here: bool,
    /// The dungeon's tier (`Dungeon::tier`; 7 = Araknir Den).
    pub tier: Option<i64>,
    /// Dungeons with a [`DungeonProfile::boss_door`], once the room
    /// before the boss room is cleared: who's gathered at its exit (user
    /// request).
    pub exit: Option<ExitGathering>,
}

/// Players gathered at the door to the boss room (user request, T7: once
/// the first room is cleared, are all players near its exit? "allow 5
/// players to be missing when in a group > 80"). Players already in the
/// boss room count as there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExitGathering {
    /// Online players within `EXIT_RADIUS` of the exit portal.
    pub near: usize,
    /// Online players already in the boss room.
    pub in_final: usize,
    /// Online players in the dungeon.
    pub total: usize,
}

/// Small tiles from the exit portal that count as "at the door".
pub const EXIT_RADIUS: f64 = 12.0;

impl ExitGathering {
    pub fn gathered(&self) -> usize {
        (self.near + self.in_final).min(self.total)
    }

    pub fn missing(&self) -> usize {
        self.total - self.gathered()
    }

    /// Players allowed to be missing: 5 in a group of more than 80, else
    /// none (the user's rule).
    pub fn allowed_missing(&self) -> usize {
        if self.total > 80 { 5 } else { 0 }
    }

    pub fn ready(&self) -> bool {
        self.total > 0 && self.missing() <= self.allowed_missing()
    }
}

impl DungeonPresence {
    /// What's special about this dungeon, if anything.
    pub fn profile(&self) -> Option<&'static DungeonProfile> {
        DungeonProfile::of_tier(self.tier)
    }

    pub fn everyone(&self) -> bool {
        self.total > 0 && self.in_final >= self.total
    }

    pub fn percent(&self) -> f64 {
        if self.total == 0 { 0.0 } else { self.in_final as f64 / self.total as f64 * 100.0 }
    }
}

/// Mobs alive in the player's dungeon room, of how many it spawns (user
/// request).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoomMobs {
    pub alive: usize,
    /// Sum of the room's herds (None while the catalog isn't in).
    pub total: Option<usize>,
}

impl RoomMobs {
    /// How much of the room is cleared, 0–100 (user request: count up to
    /// 100% cleared rather than down from 100% alive).
    pub fn percent_cleared(&self) -> Option<f64> {
        let total = self.total.filter(|t| *t > 0)?;
        Some(total.saturating_sub(self.alive) as f64 / total as f64 * 100.0)
    }
}

/// Alert once this many other players are in the boss room (user
/// request: configurable, "default to 8"; it first was 5% of the
/// dungeon's players).
pub const DEFAULT_BOSS_ROOM_PLAYERS: u32 = 8;

/// "People are going into the boss room" (user request, dungeons with a
/// [`DungeonProfile::boss_room_alert`]: T7): fires
/// when the online players in the final room, the character left out
/// (going in yourself isn't news), reach `min_players` (setting).
/// Once until the boss room is empty again (wipe, collapse) or the
/// character leaves the dungeon. Already past 5% when first seen
/// (entering the dungeon, app start) alerts too: they're in there.
#[derive(Debug, Default)]
pub struct BossRoomAlert {
    /// The final room alerted for (None: armed).
    alerted: Option<i64>,
}

impl BossRoomAlert {
    /// (others in the boss room, players in the dungeon) when it fires.
    pub fn update(&mut self, presence: Option<&DungeonPresence>, min_players: usize) -> Option<(usize, usize)> {
        let Some(p) = presence.filter(|p| p.profile().is_some_and(|d| d.boss_room_alert)) else {
            self.alerted = None;
            return None;
        };
        let others = p.in_final - usize::from(p.here && p.in_final > 0);
        if others == 0 || self.alerted.is_some_and(|room| room != p.final_room) {
            self.alerted = None;
        }
        if self.alerted.is_none() && others > 0 && others >= min_players {
            self.alerted = Some(p.final_room);
            return Some((others, p.total));
        }
        None
    }
}

/// What the relay has about the dungeon room the player is in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DungeonRoom {
    /// Who's in the final room (multi-room dungeons).
    pub presence: Option<DungeonPresence>,
    /// Mobs alive in the room.
    pub mobs: Option<RoomMobs>,
    /// A boss mechanic, when its boss is in the room.
    pub weakness: Option<BossWeakness>,
}

/// The character's dungeon run: the room it's in (None outside a dungeon
/// room, or offline) and the alerts that come with it.
#[derive(Debug, Default)]
pub struct DungeonRun {
    room: Option<DungeonRoom>,
    weakness_cue: WeaknessCue,
    boss_room_alert: BossRoomAlert,
}

/// News from a [`DungeonRun::update`].
#[derive(Debug, Default, PartialEq)]
pub struct RunNews {
    /// Boss room filling: (other players in it, players in the dungeon).
    pub boss_room: Option<(usize, usize)>,
    /// The boss mechanic starts (its sound).
    pub weakness: bool,
}

impl DungeonRun {
    /// New relay data; `boss_room_players`: the boss room alert's setting.
    pub fn update(&mut self, room: Option<DungeonRoom>, boss_room_players: usize, now: f64) -> RunNews {
        self.room = room;
        let presence = self.room.as_ref().and_then(|r| r.presence.as_ref());
        let weakness = self.room.as_ref().and_then(|r| r.weakness.as_ref());
        RunNews {
            boss_room: self.boss_room_alert.update(presence, boss_room_players),
            weakness: self.weakness_cue.update(weakness, now),
        }
    }

    /// In a dungeon room (relay `combat_dimension_state`).
    pub fn in_dungeon(&self) -> bool {
        self.room.is_some()
    }

    pub fn presence(&self) -> Option<&DungeonPresence> {
        self.room.as_ref()?.presence.as_ref()
    }

    pub fn mobs(&self) -> Option<&RoomMobs> {
        self.room.as_ref()?.mobs.as_ref()
    }

    pub fn weakness(&self) -> Option<&BossWeakness> {
        self.room.as_ref()?.weakness.as_ref()
    }

    /// The boss mechanic that matters here: its boss is in the room, or
    /// the dungeon has one (e.g. in its first room). The cast bar then
    /// shows only that.
    pub fn mechanic(&self) -> Option<&'static BossMechanic> {
        self.weakness().map(|w| w.mechanic).or_else(|| self.presence()?.profile()?.mechanic.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFENSELESS: &BossMechanic = ARAKNIR_DEN.mechanic.as_ref().unwrap();

    fn weakness(casting_at: Option<f64>, active: Option<(f64, f64)>, ready_at: Option<f64>) -> BossWeakness {
        BossWeakness { mechanic: DEFENSELESS, casting_at, active, ready_at }
    }

    #[test]
    fn profiles_by_tier() {
        assert_eq!(DungeonProfile::of_tier(Some(7)), Some(&ARAKNIR_DEN));
        assert_eq!(DungeonProfile::of_tier(Some(3)), None);
        assert_eq!(DungeonProfile::of_tier(None), None);
        assert_eq!(ARAKNIR_DEN.title(), "Araknir Den (T7)");
        assert_eq!(mechanics().map(|m| m.name).collect::<Vec<_>>(), ["Defenseless"]);
    }

    #[test]
    fn run_news_and_mechanic() {
        let presence = |in_final, tier| DungeonPresence { final_room: 437, in_final, total: 20, here: false, tier: Some(tier), exit: None };
        let room = |p, w| Some(DungeonRoom { presence: Some(p), mobs: None, weakness: w });
        let mut run = DungeonRun::default();
        // T7 first room: the mechanic is known before the boss is seen.
        assert_eq!(run.update(room(presence(0, 7), None), 8, 100.0), RunNews::default());
        assert_eq!(run.mechanic().map(|m| m.name), Some("Defenseless"));
        // Boss room filling, then the cast seen ahead.
        assert_eq!(run.update(room(presence(8, 7), None), 8, 101.0).boss_room, Some((8, 20)));
        assert!(run.update(room(presence(8, 7), Some(weakness(Some(131.0), None, None))), 8, 130.0).weakness);
        // Other dungeons: nothing special.
        let mut other = DungeonRun::default();
        assert_eq!(other.update(room(presence(10, 3), None), 8, 100.0), RunNews::default());
        assert_eq!(other.mechanic(), None);
        // Outside.
        assert_eq!(other.update(None, 8, 100.0), RunNews::default());
        assert!(!other.in_dungeon());
    }

    #[test]
    fn weakness_phases() {
        // Landed at 100: buff 100–115, castable again at 129.
        let w = weakness(Some(100.0), Some((100.0, 115.0)), Some(129.0));
        assert_eq!(w.phase(99.5), Some(WeaknessPhase::Casting(100.0)));
        assert_eq!(w.phase(101.0), Some(WeaknessPhase::Active(115.0)));
        assert_eq!(w.phase(120.0), Some(WeaknessPhase::Cooldown(129.0)));
        assert_eq!(w.phase(130.0), Some(WeaknessPhase::Ready));
        // The next cast wins over the cooldown.
        let next = BossWeakness { casting_at: Some(131.0), ..w };
        assert_eq!(next.phase(130.2), Some(WeaknessPhase::Casting(131.0)));
        assert_eq!(weakness(None, None, None).phase(0.0), None);
    }

    #[test]
    fn weakness_cue_once_per_window() {
        let mut cue = WeaknessCue::default();
        let cast = |at| weakness(Some(at), None, None);
        let buff = |start: f64| weakness(None, Some((start, start + 15.0)), None);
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
    fn boss_room_alert_at_player_count() {
        let p = |in_final, total, here, tier| DungeonPresence { final_room: 437, in_final, total, here, tier: Some(tier), exit: None };
        let mut a = BossRoomAlert::default();
        // Alert at 8 others: 0 and 7 aren't enough.
        assert_eq!(a.update(Some(&p(0, 40, false, 7)), 8), None);
        assert_eq!(a.update(Some(&p(7, 40, false, 7)), 8), None);
        // 8: alert, once.
        assert_eq!(a.update(Some(&p(8, 40, false, 7)), 8), Some((8, 40)));
        assert_eq!(a.update(Some(&p(12, 40, false, 7)), 8), None);
        // Room empties (wipe / collapse): armed again.
        assert_eq!(a.update(Some(&p(0, 40, false, 7)), 8), None);
        assert_eq!(a.update(Some(&p(9, 40, false, 7)), 8), Some((9, 40)));
        // The character doesn't count.
        let mut a = BossRoomAlert::default();
        assert_eq!(a.update(Some(&p(8, 15, true, 7)), 8), None);
        assert_eq!(a.update(Some(&p(9, 15, true, 7)), 8), Some((8, 15)));
        // Other tiers: never.
        let mut a = BossRoomAlert::default();
        assert_eq!(a.update(Some(&p(10, 20, false, 3)), 8), None);
        // Leaving the dungeon re-arms; a setting of 0 still needs someone.
        let mut a = BossRoomAlert::default();
        assert!(a.update(Some(&p(5, 20, false, 7)), 3).is_some());
        assert_eq!(a.update(None, 3), None);
        assert!(a.update(Some(&p(5, 20, false, 7)), 3).is_some());
        assert_eq!(BossRoomAlert::default().update(Some(&p(0, 20, false, 7)), 0), None);
    }


    #[test]
    fn everyone_and_percent() {
        let p = DungeonPresence { final_room: 385, in_final: 12, total: 15, here: true, tier: Some(3), exit: None };
        assert!(!p.everyone());
        assert_eq!(p.percent(), 80.0);
        assert!(DungeonPresence { in_final: 15, ..p }.everyone());
        assert!(!DungeonPresence { in_final: 0, total: 0, ..p }.everyone());
        let mobs = RoomMobs { alive: 7, total: Some(19) };
        // 12 of 19 killed.
        assert!((mobs.percent_cleared().unwrap() - 63.16).abs() < 0.01);
        assert_eq!(RoomMobs { alive: 0, total: Some(19) }.percent_cleared(), Some(100.0));
        assert_eq!(RoomMobs { alive: 0, total: None }.percent_cleared(), None);
    }

    #[test]
    fn exit_gathering_allows_five_missing_over_80() {
        let g = |near, in_final, total| ExitGathering { near, in_final, total };
        // 80 players: everyone must be there.
        assert!(!g(79, 0, 80).ready());
        assert!(g(78, 2, 80).ready());
        // 81+: 5 may be missing.
        assert!(g(76, 0, 81).ready());
        assert!(!g(75, 0, 81).ready());
        assert_eq!(g(75, 0, 81).missing(), 6);
        // Small groups: all of them; nobody: not ready.
        assert!(g(4, 0, 4).ready());
        assert!(!g(3, 0, 4).ready());
        assert!(!g(0, 0, 0).ready());
    }
}
