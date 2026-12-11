# Dungeons

> Part of the project docs; the rules in `AGENTS.md` (keep current and compact, decided = user decisions, unverified flags) apply here too.

`src/core/dungeons.rs`. Dungeon entrances seen from outside.

**Nearby dungeons** (Dungeons page):
- **Range**: `dungeons::RANGES` in small hex tiles: Off, 250, 500,
  **1,000** (default; covers your dungeon plus its nearest neighbors),
  2,500, 5,000, or **Global** (`u32::MAX`; every dungeon in every
  region, even without a known position). Off hides the list and stops
  the alerts.
- **Tier filter**: a checkbox per tier seen so far
  (`AppState::dungeon_tiers`). Saved as *hidden* tiers, so new ones show;
  an unknown tier always shows (`DungeonFilter`).
- **Respawn alert lead**: when it opens, or 5s / **10s** / 15s before
  (`dungeons::LEADS`).
- The respawn alert always plays its sound; there's no checkbox. The
  range is the switch.

**Dungeon runs** (`core::dungeons::{runs, DungeonRuns}`,
`AppState::alert_dungeon_runs`): alerts when a big group runs a tracked
tier, so the user can join.
- **A run** = an open dungeon (not cleared or collapsed) with players
  inside (`Dungeon::run_players`, from `interior_player_count_state`). It
  covers every region, with no range: joining means traveling anyway.
- **Settings** (Dungeon runs group; off by default):
  - Tiers to track (default T3, T7; unknown tiers never).
  - The group size that alerts (default 10).
  - Sound (off by default).
  These are independent of the nearby range and filter.
- **List**: biggest group first: name, "42 players" (green at the alert
  size), "T7 · Region 17 · 3,200 tiles".
- **Alert**: "Dungeon run — 42 players in Araknir Den (T7) · Region 17 ·
  3,200 tiles away", **once per run**.
  - The run ends when the dungeon empties, is cleared or collapses.
    Dipping under the size and back isn't a new run.
  - A group already that big when first seen alerts too (the point is to
    join it).
  - It's run by `AppState`, not per character: it reads the first loaded
    character, the title has no name, and it plays the sound unless
    every character is muted. It alerts while offline too.
- **Unverified**: what `interior_player_count_state` counts (offline
  players? spectators?). No run has been seen yet.

## T7 dungeon (Araknir Den)

`src/core/dungeon_run.rs`. Everything the T7 dungeon does differently
comes from its `DungeonProfile` (`ARAKNIR_DEN`, found by tier) in
`PROFILES`, never from `tier == 7` checks. Another dungeon's specials
would be a new profile.
- **Boss**: the **Araknir Nest** (`enemy_desc` type 40). Its combat
  action **Defenseless** (1996470085: lead-in 1.0s, cooldown 30s,
  self-targeted) gives it the buff **Defenseless** (1887542232: 15s,
  armor −100%). (The "Exposed Weakness" buffs are a player dagger
  ability's, not this.)
- The ids are the profile's `BossMechanic`. The relay looks up every
  profile's mechanic (`dungeon_run::mechanics`), and the cast bar shows
  only that (`DungeonRun::mechanic`).

**Weakness detection**:
- **Activation**: the buff appears in the nest's `active_buff_state` row
  (a lookup per nest in the player's room; seen live).
- **~1s early**: the `attack_timer` row at the cast (lookup per nest).
  BitCraftPublic's `attack_start` inserts it with no exception for
  self-targeted actions, so it should come. Unverified in a fight. The
  user confirmed the alert works, but not whether it came early.
- **Countdown**: `ability_state` (per enemy ability; lookup per nest)
  holds the cooldown start (Unix ms) + cooldown (s).
  - The server stamps it when the cast lands, with cooldown − lead-in
    (29s, seen live).
  - So `BossWeakness::ready_at` = the earliest next cast.
  - `BossWeakness::phase`: casting (purple) → active (green, "12s left")
    → cooldown (orange, "Defenseless ready in 12s") → "ready · any
    moment".
  - The actual cast time is decided by an outside AI service (not in the
    public repo), so it isn't predicted from the cooldown.
- Shown as a **Weakness** row in the meter and on the cast bar
  (`dps_window::weakness_text`).
- **Cue** (`dungeon_run::WeaknessCue`): one sound per window: at the cast
  when seen, else at the buff's start. The same window is matched within
  20s. A buff started more than 10s ago, or expired, doesn't sound. Only
  in a room with a nest; off by default.

**Boss room alert** (`dungeon_run::BossRoomAlert`, run by
`DungeonRun::update`):
- Fires when at least N **other** online players are in the final room
  (default 8, 1–99). It used to be 5% of the dungeon's players.
- Text: "Boss room — 8 players are in the boss room (20% of 40)".
- Once, until the boss room empties or the character leaves. Already past
  N when first seen alerts too.
- Uses the meter's final room counts (`DungeonPresence`, with the
  dungeon's tier), so it works without the meter on. Not seen in a real
  run.
