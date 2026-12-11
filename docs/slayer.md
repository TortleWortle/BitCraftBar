# Slayer

> Part of the project docs; the rules in `AGENTS.md` (keep current and compact, decided = user decisions, unverified flags) apply here too.

`src/core/slayer.rs`, `src/slayer_window.rs`, `src/net/relay/slayer.rs`.
Tracks the monster kinds the user picks, and their dens, in a window and
on the minimap overlay.
- **Kinds** (`slayer::MOBS`, hardcoded from the relay 2026-12-10):
  `enemy_desc` tag "Monster" with a spawn in a real biome.
  - Jakyl (Normal, Alpha, King), Umbura (Normal, Alpha, King), Crab
    (Desert, Frost), Terratoad (Normal, Swamp), Hive (Drone, Soldier,
    Queen), Skitch, Araknir (Small).
  - The family is the name's last word, except Hive.
  - Dungeon variants (spawning only in biome 0, "Dev") are left out, and
    huntable animals aren't listed.
  - Each kind has its own color (`MobKind::color`; never the prospecting
    purple).
- **Dens** are **resources on the map** (the user corrected an earlier
  version that called herd homes dens). Only `resource_desc` 2145270439
  **Jakyl Den** (`slayer::JAKYL_DEN`, `MobKind::den`) exists live, 9–97
  per region. The catalog's other den-like resources have no rows or no
  enemies. A new den resource = another `den` entry in `MOBS`.
- **Herds** (`enemy_mob_monitor_state`): where mobs live. They stand in
  for mobs whose positions weren't looked up. Not drawn and not called
  dens.
- **Settings** (Slayer page):
  - *Slayer window*, off by default.
  - **Max range** of the minimap's rim arcs (`slayer::RANGES`, in game
    units = small tiles / 3, matching shown distances; or Region =
    `u32::MAX`).
  - **Text size** of the minimap labels (`slayer::TEXT_SIZES`).
  - One card per variant (`MainWindow::slayer_card`): click = track its
    mobs; the corner triangle = track its dens (Jakyl only). A den pick
    for a kind without dens is ignored (`Settings::slayer_picks`).
- **Which character**: `AppState::slayer_character`, the first that's
  online (unknown counts as online), else the first.
  `AppState::sync_slayer` sends `Command::Slayer { user, picked }`. The
  manager passes the picks to that character's hub through a `watch`
  (the others get none). The hub passes them on to the region feeds with
  the player's position (`Interest`, rounded to 25 tiles; the last
  overworld spot while inside) and region (`SlayerData::region`).
- **Data**: all **lookups**, only while the window is on with picks
  (`Feed::slayer_lookups`):
  - **Dens**: `resource_state WHERE resource_id = 2145270439` +
    `location_state` joined to it, when Jakyl mobs or dens are picked.
    These add rows, so `Feed::gather_lookups` reads the gather target's
    row by id.
  - **Mobs** (only when mobs are picked): `enemy_mob_monitor_state`, one
    row per live enemy with its herd's home. Mobs stay within ~97 tiles
    of it; empty herds have no row.
    - It's subscribed **whole** (~10,800 rows / 1.7 MB per region) and
      filtered here: subscriptions can't filter on a sum column, and the
      join to `herd_state` is refused (no index on the join column).
    - An `OR` join was accepted but delivered too few updates; not
      trusted.
  - **Live positions**: `mobile_entity_state WHERE entity_id = …` for
    picked mobs whose herd is within 250 tiles (`LIVE_RADIUS`), nearest
    first, at most 60 per region (`LIVE_MOBS`). These add other rows to
    that table, so readers of the player's own row read it by id.
  - **Biome**: for the nearest herd per kind and region (not a den's own
    herd, whose spawn biome is 0): `herd_state` → `enemy_ai_params_desc`
    (whole) + `biome_desc` (its key comes as a plain number, not a sum).
  - Each feed sends `RegionData::slayer`: dens, herds within 400 tiles
    (`HERD_RADIUS`) plus the nearest per kind, live mobs, biomes. The hub
    merges regions (`NetEvent::Slayer`) into `Model::slayer`.
- **Window** (240px overlay; default top right, under the game's
  minimap):
  - Title; ✕ turns the setting off.
  - One row per picked kind: its marks, name, and the **nearest** one's
    distance + direction (`prospecting::distance_and_direction`; "~" when
    a herd stands in).
  - Nearest = the nearest mob while mobs are tracked, else the nearest
    den (`SlayerData::nearest`), in any region.
  - Under each row: "Region 14 · Pine Woods · 3 on minimap", or "None
    alive · lives in …" / "None found yet" / "Position unknown".
  - Then a button opening the minimap calibration window.
- **Minimap layer** (`SlayerData::overlay`): drawn only when the overlay
  is the slayer character's, only outside (inside, the game's minimap
  shows the interior), and only for the player's region (all when the
  region is unknown).
  - Dens are **triangles** and live mobs **dots**, in the kind's color,
    each with the kind's name in small text (one name per kind within
    30px).
  - A kind with nothing on the minimap gets a **rim arc** (~22°, 4px,
    `minimap::rim_arc`) toward its nearest within the max range. Each
    further arc goes one lane in.
  - Each arc has a label with its rough distance
    (`slayer::rough_distance`) and the name, pulled inside the rim by its
    size (`minimap::label_center`).
  - Herds standing in for mobs are only pointed to, not drawn. The texts
    are elements over the canvas, not painted.
- No notification or sound. Not seen on screen (the relay part was
  checked live).
