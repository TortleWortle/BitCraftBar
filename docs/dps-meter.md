# DPS meter, cast bar, threat alert

> Part of the project docs; the rules in `AGENTS.md` (keep current and compact, decided = user decisions, unverified flags) apply here too.

`src/core/combat.rs`, `src/dps_window.rs`. "A dps meter window like WoW
addons", for dungeon bosses whose loot is weighted by contribution.
Setting `dps_meter`, off by default.

**Data**: `contribution_state`, one row per player per enemy.
- Its value is a **running total in ‰ of the enemy's max health**
  (checked: every killed enemy summed to exactly 1000). It updates on
  every hit and the row is **deleted when the enemy dies**.
- Damage = contribution × `enemy_desc.max_health` / 1000
  (`enemy_scaling_desc` doesn't change health).
- There's no per-hit time or damage for other players (`attack_event` is
  websocket v2 only), so DPS uses the time updates arrive.
- `contribution_loot_desc` has loot thresholds in the same ‰ (not used).

**Groups** (`DpsMeter`, `combat::group_key`):
- Inside a dungeon room, enemies of the same `enemy_type` are one group,
  keyed by room + type: damage to all Starseeker Skirmishers is summed.
- Outside a room, each enemy is its own group (else every deer ever hit
  would sum).
- A group keeps its dead enemies' damage. Room groups are forgotten once
  the player is in another room.
- **Which group shows**: the player's own fight first, then the biggest
  max health (the boss over its adds). A running group is only replaced
  by a higher one. When its last enemy dies it shows "Defeated"; it stays
  until the player's next fight, or 30s for others' fights
  (`ENDED_HOLD`).

**Time and DPS**:
- Only stretches with a live enemy count. A stretch ends at its last hit;
  a new one starts one hit before its first row.
- DPS = damage / that time (WoW's "effective" DPS, so DPS order = damage
  order).
- An enemy first seen with more than 30‰ done is "joined late": only
  contribution after first sight counts (with a note).

**Pulled by / first hit**:
- Row ids of `threat_state` and `contribution_state` **only go up**
  (checked live). So the enemy's lowest threat row = who it aggroed on
  first, and its lowest contribution row = who damaged it first.
- Lookup per enemy: `threat_state WHERE owner_entity_id = …`. The lowest
  ids seen are kept (`Segment::pull`), so a dead puller stays.
- A group shows its first enemy's pull. Shown as "Pulled by A · first
  hit B".

**Room lines** (lookups while in a combat dimension; `Feed::presence`,
part of `Feed::dungeon_room`):
- **Final room**: "Boss room 12 / 15 · 80%", or green "Everyone's in the
  boss room", plus "(not you)". Multi-room dungeons only.
  - Room → dungeon: `dimension_description_state` by the room's
    dimension gives its network (= `dungeon_state.entity_id`), then all
    the dungeon's rooms. Dimension type 4 = dungeon.
  - The **final room** is the one holding the dungeon's
    `interior_collapse_trigger_state` entities (checked on two
    dungeons). Portal locations don't count as triggers
    (`Feed::final_room`).
  - Players per room: `mobile_entity_state JOIN player_state … WHERE
    dimension = <room> AND signed_in = true`. Online only: offline rows
    stay where the player logged out. The total includes the entrance.
  - `interior_player_count_state` isn't used here: unclear whether it
    counts offline players.
- **Room** (mobs): "7 / 19 alive · 63% cleared" with a bar of the
  cleared part; green "Cleared (19)" at 0 alive. The percent counts
  **up** (`RoomMobs::percent_cleared`). `Feed::room_mobs`:
  - Alive = enemies in the room now (`enemy_state` ⋈
    `mobile_entity_state` by dimension; dead enemies' rows are deleted).
  - Total = the room's spawn catalog:
    `dimension_description_state.interior_instance_id` →
    `interior_spawn_desc` (enemy spawns = spawn_type 5) → its herd's
    `enemy_ai_params_desc.avg_herd_size`, summed.
  - The relay mislabels the spawn's herd column as
    `traveler_ruin_entity_id`: its schema is a version off.
  - Matched live counts in three rooms.
- **Boss door** (T7 only, via `DungeonProfile::boss_door`; in the room
  with the door, once Room = Cleared): "Everyone's at the door" / "Ready ·
  3 missing" (green) or "12 missing" (orange)
  (`dungeon_run::ExitGathering`).
  - Gathered = online players within 12 tiles (`EXIT_RADIUS`, a guess) of
    the portal to the boss room, plus those already inside it.
  - Ready = none missing, or at most 5 when more than 80 are in the
    dungeon.
  - The door is the `portal_state` row leading to the final room, at its
    `location_state`. Not seen in a real run.
- `Feed::position` / `health` / `signed_in` / `buffs` read the player's
  own row by id, since these lookups add other entities' rows.

**Window**:
- **Header**: enemy name, "×3" for several, timer, **DPS / Threat**
  toggle, **All / Claim** toggle, ✕.
- Then the room lines, **In Combat** (the live enemies' health together,
  "2 alive"), Windups, the pull line.
- One row per player: rank, name, DPS, share %, a bar = DPS / top; the
  player's own row is green. **15 rows show; the rest scroll.** The
  player's row is pinned below when ranked past 15.
- Hover: damage + share. Footer: group DPS, player count.

**Claim filter** (`dps_claim_only`):
- Shows only members of any claim the character belongs to. Fixed query:
  a self-join on `claim_member_state` (`NetEvent::ClaimMates`).
- Filtered rows rank among themselves, and the player's row always
  shows. DPS and share stay of the whole fight; the footer reads "Claim
  1,234 DPS (40%) · group 3,000".

**Threat view** (`dps_show_threat`): the rows become the aggro list of
the cast bar's enemy (`Segment::threat_rows`): rank, name, threat, % of
top. The player's row uses the threat bar colors, others are blue. The
claim filter still applies. Everything above the rows stays.

**Windups**: attacks the shown group's live enemies are winding up.
- Shown as "Web Throw → you" / "→ <player>" (nothing for self-casts),
  with a purple bar and the time until it lands. Soonest first, at most
  3 (`WINDUPS_SHOWN`).
- One empty row stays during a fight, so the window doesn't jump.
- It redraws every frame while one shows.
- **Data**: `attack_timer` gets a row at the cast; `scheduled_at` = when
  it lands, and the row is deleted then. Rows arrived 0.5–0.7s before
  landing for a 0.7s Bite, so the bar starts partly filled.
- Lookups: per enemy `attack_timer WHERE attacker_entity_id = …`; per
  action `combat_action_desc WHERE id = …` (its pk is the name);
  target names.
- Mobs' basic attacks show too (a boss's auto attacks matter). Not seen
  in a real fight yet.

**When it shows**:
- It opens by itself on entering a **dungeon room** (a dimension in
  `combat_dimension_state`; the entrance room isn't one).
- It **stays open until ✕**, also after the collapse moves everyone out,
  so the result can be read (`dps_window::sync`).
- Outside, the room lines hide and the last fight stays "Defeated".
- ✕ inside a dungeon keeps it closed for that dungeon
  (`AppState::dps_dismissed`).

## Cast bar

`src/cast_window.rs`. A thin (280×22) overlay the user drags under the
boss's name in the game. On by default.
- **Shows**: the soonest windup of the meter's shown enemy
  (`dps_window::windup_text`); else the T7 Defenseless phase. Idle: an
  empty bar with the enemy's name, so it can be found and moved.
- **In the T7 dungeon only Defenseless shows** (the user only cares
  about that): no windups there, idle text "Defenseless".
- One window, for the first character in a dungeon room. Open while one
  is (`sync`, 1s tick); it works without the meter open.
- **Threat bar**: a 3px strip along the bottom edge (on by default). The
  value is the player's threat on the main live enemy (biggest max
  health, then first spawned) / the top threat (`Segment::threat`,
  `ThreatStanding`).
  - Colors (`status::threat_rgb`): green below 60%, yellow at 60% fading
    to red at 100%.
  - Only while the player is on that enemy's list.
- **Unverified**: how threat builds and decays, and whether the enemy
  really attacks the top threat (an outside AI service decides). Not
  seen on screen yet.

## Threat alert

`combat::ThreatCue`. A sound (no notification) when the player's threat
reaches the set percent (default 90, 10–100 in steps of 5) of the top
threat on the cast bar's enemy.
- Once per crossing; re-armed 10 points under (`THREAT_REARM`), or when
  the standing goes away.
- Never when alone on the list: every solo mob would be 100%.
- **Only for enemies over 1,000 max health**
  (`THREAT_ALERT_MIN_HEALTH`); unknown health doesn't sound.
- Dungeon rooms only. Sound off by default.
