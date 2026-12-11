# Prospecting

> Part of the project docs; the rules in `AGENTS.md` (keep current and compact, decided = user decisions, unverified flags) apply here too.

`src/core/prospecting.rs`. Shows the estimated location of the next
prospecting step.

**Relay data**:
- `prospecting_state` is the player's row; it moves with the player.
  Every ping updates: steps completed / total; `next_crumb_angle`, a
  radian range of `atan2(z, x)` (0 = east, π/2 = north); and
  `to_next_node`, the distance in small tiles.
- Angle and distance are measured **from where the player stood when
  pinging**, not from the last step. Some searches give a single angle
  instead of a range (magnetic ones, unverified).
- Step locations (`crumb_trail_state`) are private;
  `crumb_trail_exposed_state` only has the steps already found.

**Estimate**:
- `prospecting::estimate`: the ping position + the distance along the
  middle of the angle range.
- Checked against 11 real steps: 1.4–5.2 tiles off. Steps are found
  within 10–12 tiles; distance noise is ±4; the angle range always
  contained the step.

**Ping position** (`Feed::prospect`):
- The feed keeps the last 64 overworld positions with
  `mobile_entity_state.timestamp` and takes the last one not after the
  ping.
- At app start only the current position is known. It counts only if the
  player hasn't moved since the ping.
- The history is per region feed, so a reconnect or region change loses
  it.
- **Earlier pings fill in** (`prospecting::keep_located`): when the last
  ping can't be placed, the last placed ping of the same trail and step
  is shown, marked "earlier ping". "Ping to locate" shows only when no
  ping of the step was placed since the app started.

**Shown** (`Model::active_prospect`):
- Conditions: steps are left, the last ping was within 15 min
  (`STALE_AFTER`), it's more recent than the last gather hit and craft
  progress, and the character is online.
- Distance and direction come from the live position ("21 SW"; "here"
  within 6 tiles).
- **Game coordinates**: N = z / 3, E = x / 3 (small tiles), matched to
  the game's display. This is also the unit of shown distances.
- `Prospect::short_name`: "Argent Ore Prospecting" → "Argent Ore",
  "Magnetic Search for Umbracite" → "Umbracite".
- **Prize found** (`Prospect::prize_found`): completed ≥ total − 1. The
  total counts the prize as a step (seen live). It is *not* found while
  searching for the last step; the user corrected an earlier version
  that said so.

**Sound cues** (`prospecting::Cues`; off by default; no notification):
- **On the spot**: within 6 tiles of the estimate. Once per estimate (a
  new ping re-arms it), and only for searches with more than one step.
- **Found**: the completed count of the same search goes up (read from
  the raw row). Never at the first sight of a search.
- Never both in one update.
- Unverified: whether the last step deletes the row instead of counting
  up. If so, that step is silent.

**Prospecting window** (`src/prospect_window.rs`, per character, 220px
overlay):
- **Opens by itself** while the character is prospecting
  (`Model::prospecting`; unlike the floating row, gathering in between
  doesn't matter) and closes when that ends (`prospect_window::sync`, 1s
  tick).
- ✕ hides it for the rest of that search (`AppState::prospect_dismissed`,
  by trail id).
- Setting *Enabled*: off by default, like every prospecting helper.
- Content: search name (prefixed with the character's name when several
  are tracked), "step 1/11", distance + direction in large text, the
  estimate's coordinates or "Ping to locate", then the map.

**The map**:
- **Framing**: north up and centered on the player. It is zoomed to fit
  only the estimate and its find radius (`view_radius`, 15% margin, at
  least 15 tiles), so it zooms in steadily while walking there. Fitting
  the band, ping and old steps too kept it from zooming in. With no
  estimate it fits the ping and the last step found. Scale bar and "N".
- **Area** (`Prospect::area`): a purple band at distance ± 5
  (`DISTANCE_SLACK`) within the angle range (±0.1 rad for a single
  angle). Also drawn: the ping as a ring; the estimate dot with its
  11-tile find radius (`FIND_RADIUS`) and a dashed line from the player;
  steps found as gray dots and trail.
- **Green once the prize is found**: band, estimate, radius and line,
  also on the minimap overlay (`floating::prospect_map_rgb`). The
  floating windows' bar stays purple.
- **Player arrow**: the direction **moved last** (`prospecting::Heading`;
  moves of at least 0.75 tiles). The relay has no facing or camera
  direction (every table checked). It's a dot until the player moves.
- **Turning map** (off by default): the world rotates so the heading
  points up (`screen_offset`), the player is a solid up-triangle, and a
  bold "N" sits on the edge. It stays north-up until a heading is known.
  Switched with the "north up" / "turns" label in the map's corner.

**Search timer** (off by default; `prospecting::Stopwatch`):
- "Time 12:34" runs from the start of the search and **stops (green)
  when the prize is found**.
- Per kind of search (catalog name): "avg · best · worst (count)" and a
  **Clear** button.
- Steps per hour, this search's and over finished ones
  (`prospecting::steps_per_hour`). Only search time counts, never mining
  the prize.
- The relay has no start time (`prospect_start_event` is websocket v2
  only), so the start is the earliest ping seen at 0 steps found.
- A search first seen mid-way shows "–" and isn't recorded. Abandoned
  searches and pauses aren't detected.
- Finished times are kept, last 100 per kind, only while the setting is
  on.

An **arrow overlay** (a big arrow over the character) existed and was
removed: the minimap overlay replaced it. Its old settings keys are
ignored.
