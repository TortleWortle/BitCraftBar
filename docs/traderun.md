# Traderunning

> Part of the project docs; the rules in `AGENTS.md` (keep current and compact, decided = user decisions, unverified flags) apply here too.

BitCraft 1.1 "Midwinter" (2026-12-10), Merchanting part 1.
`src/core/traderun.rs`, `src/net/relay/traderun.rs`,
`src/traderun_window.rs`.

**How it works** (from the live catalog; there are no new tables):
- Every biome has invisible "Rumbagh's <biome> Storehouse" buildings
  (`building_desc` 1874551001–012, ~9 per region). Each spawns two
  resources:
  - A **Collect** node: gives that biome's **shipment** (cargo
    1874511001–012) plus a 3h **contract buff** (1874541001–012) that
    runs while offline too.
  - A **Dropoff** node: takes one biome's shipment if the player has its
    contract buff, and pays Hex Coins + Merchanting XP (skill 19).
- A biome's shipment always goes to one fixed biome. The routes form
  closed loops (`traderun::ROUTES`, with level, coins and XP). Some loops
  cross regions.
- Shipments can't go in buildings or deployables.

**Data**:
- **Carried shipments**: cargo (item_type 1) in the character's
  `inventory_state`, from the player's region
  (`RelayPlayer::shipments`).
- **Contract end**: the buff's start + duration (`active_buff_state`).
- **Drop-off nodes**: `resource_state WHERE resource_id = … OR …` plus
  **one `location_state` join per node type**: an `OR` inside the join
  took the relay 5s, one join each takes under 1ms. All regions are
  merged (`NetEvent::Dropoffs`).
- **Unverified**: a shipment in a real run; whether delivering removes
  the buff (the tracker follows the carried shipment, so it doesn't
  matter).

**Contract tracker** (`traderun_window`, per character, 230px overlay):
- **Opens by itself while a shipment is carried** (online; on by
  default) and closes once it's delivered. ✕ hides it for that contract
  (`AppState::traderun_dismissed`).
- **Contents**:
  - The route ("Swamp → Autumn Forest").
  - A **north-up** amber arrow (`TRADERUN_RGB`), with the distance +
    direction to the **nearest drop-off taking the shipment, in any
    region**, its region and its coordinates.
  - The contract's time left as a bar: green, orange in the last 10 min,
    red "Contract expired".
  - The payout, "+N more shipments", and a button opening the minimap
    calibration window.
- **Minimap layer** (on by default; outside only): an amber square with
  "Drop-off" when the drop-off is on the minimap; else an amber rim arc
  (one lane in from the slayer arcs) with its rough distance and the
  destination biome. No range limit. Not seen on screen yet.

**Route to the drop-off** (`src/core/route.rs`, `src/net/terrain.rs`,
`src/terrain_cache.rs`, `src/route_planner.rs`). The user wanted the
fastest path, with roads fast, water slow, river platforms usable, and a
warning when the mount can't cross water. Optimize for: fastest /
balanced / fewest clicks.
- **Rules** come from the game server (BitCraftPublic `player_move.rs`,
  `deployable_move.rs`, `terrain_cell.rs`):
  - **Terrain** is per **large tile** (3 small tiles), from
    `terrain_chunk_state`: 32 × 32 cells per chunk; chunk index = z ×
    1000 + x + 1 in large offset coordinates.
  - **Depth** = water level − elevation. At depth **5** a player swims
    and a mount moves at its water speed.
  - A mount may only be where the depth is within its `pathfinding_desc`
    min / max, and climbs at most its step limits. On foot the limit is
    6.
  - Live catalog: **Equous I–III, Bird, Goat (I), Ox can't enter deep
    water**; Cervus I–II and Goat II–IV are amphibious (half speed in
    water).
  - Paving = +35%, mounted too. River platforms (8 building types,
    `net::terrain::PLATFORMS`) make their large tile walkable at the
    water's surface.
- **Speeds**:
  - Mounts: `deployable_desc.speed` ÷ 5.77 per small tile (Equous ≈ 4.7
    tiles/s, matching live).
  - On foot the speeds are private: **3 tiles/s** on ground (live
    median), **1.5 swimming (a guess)**.
- **Mount**: `mounting_state WHERE entity_id = <player>` (fixed), then
  lookups `deployable_state_v2` → `deployable_desc` → `pathfinding_desc`
  (`Feed::mount`, `RelayPlayer::mount`). Slot 0 (the driver) only.
- **Planning** (`route::plan`):
  - A* by time over large tiles within 48 (`CORRIDOR`) of the straight
    line, up to 2,000 small tiles ahead (`PLAN_RANGE`; planned again 400
    tiles before the end).
  - The path is cut into straight **legs**, one click each, at most the
    calibrated minimap radius (else 90 tiles). It minimizes time + click
    cost × legs; click cost is 0.5s (Fastest), 6s (Balanced) or 600s
    (Fewest clicks).
  - When the mount can't get through, it plans again allowing the water
    at a high cost, and warns with the tiles it can't avoid.
  - Re-planned when the player is 25 tiles off the route, or when the
    drop-off, mount, mode or click reach changes (`route_planner::sync`,
    background thread).
- **Not modeled**: obstacles (`footprint_tile_state`, ~350 KB per chunk;
  the game's click-to-move walks around them), the game's own pathing,
  sprinting, wind.
- **Terrain download** (`net::terrain::fetch`, `Command::FetchTerrain`):
  a short, separate connection per region (the player's first): terrain
  by an OR of 40 chunk ids, paved tiles (OR of 20 chunks), platforms
  (one join per type). Not a subscription.
- **Cache** (`terrain_cache::TerrainCache`,
  `<config dir>/bitcraft-tracker/terrain_cache.json`): kept **24h**
  (`MAX_AGE`), shared with the minimap's roads layer
  (`docs/minimap.md`). Chunks no region had are asked again after an
  hour. *Clear terrain cache* is on the Traderun and Minimap pages.
- **Shown in the tracker**: "On Equous (I)" / "On foot", the mode
  toggle, "≈ 4m 55s · 13 clicks · 20% road", "Next click: 85 NE", then
  "Swims ~36 tiles" / "No swimming" / "⚠ can't cross: ~15 tiles of deep
  water". On the minimap: an amber line through the click points and a
  ring at the next click.
- Live check: `cargo test --release live_route -- --ignored
  --nocapture`. Not seen on screen yet.

**Alerts and sounds**:
- **Contract ending / expired** (`traderun::ContractCue`; on by default):
  a notification at 10 min left (`WARN_BEFORE`) and when it runs out,
  once each per contract, while carried. A contract first seen already
  inside 10 min doesn't warn. No sound.
- **Near the drop-off** sound (`traderun::NearCue`; off by default):
  within 30 small tiles (`NEAR_DROPOFF`), once per approach, re-armed
  past 60. Not at first sight.
- **Stopped walking** sound (`traderun::StopCue`; off by default): no
  position change for 3s (`STOPPED_AFTER`) after walking with a shipment;
  **1.5s while the game isn't in front** (`STOPPED_AFTER_AWAY`, i.e. one
  missing ~1/s position update; any lower and a late update would sound
  mid-walk). This app in front counts as "not the game" (`Model::game_away`,
  `main::watch_game_focus`). Silent within 15 tiles of the drop-off
  (`AT_DROPOFF`).
