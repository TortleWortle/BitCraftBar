# Minimap overlay

> Part of the project docs; the rules in `AGENTS.md` (keep current and compact, decided = user decisions, unverified flags) apply here too.

`src/minimap_window.rs`, `src/core/minimap.rs`. One transparent,
click-through window over the game's minimap circle (top right). It
assumes the minimap is locked **north up** in the game (the user does
this; the relay has no camera rotation). Off by default.
- **Whose**: the first prospecting character; else the first carrying a
  shipment (Traderun); else the slayer character; else, with roads on or
  the calibration window open, the first character online.
- **Minimap page** (main window sidebar; user request): *Calibration
  window* (off by default) and *Show roads on minimap* (off by default),
  plus the shared terrain cache's *Clear terrain cache*.
- **Prospecting layer**: the band clipped to the circle
  (`minimap::clip_to_circle`), the find radius ring, the estimate dot, a
  dashed line, and a purple pointer on the rim when the estimate is off
  the minimap. Found steps and past search starts were drawn once and
  removed at the user's request.
- **Placement**: the controls live only in the small **calibration
  window** (`src/minimap_controls.rs`, 240px, ✕ turns the setting off,
  position saved). The prospecting, slayer and traderun windows have one
  button that opens / closes it (`minimap_controls::open_row`; user
  request: it replaced their copies of the controls). The label goes on
  its own line with the buttons wrapping under it; on one line they were
  clipped.
  - **Move** (circle + center cross; drag it) / **Lock**; **− / +**
    change the radius by 2px.
  - The position is saved as an offset from the main display's top-right
    corner, plus the radius. The default comes from the user's screenshot
    (2000×1334: center 205px from the right, 207 from the top, radius
    147), scaled by screen height. Main display only.
- **Scale** (px per small tile) depends on the minimap's zoom, which the
  app can't see (buttons or scroll), so the user recalibrates.
- **Calibrate**:
  - The overlay shows a marker 55% out. *Other spot* moves it a quarter
    turn, in case it isn't walkable; *Cancel* stops.
  - The user clicks the marker; the click goes through to the game, and
    the character walks there.
  - The app sees the press (`platform::pressed_mouse_location`, polled
    every 25ms only while a marker waits, `main::watch_minimap_clicks`,
    within 16px) and records the start.
  - Once the player has stood still for 3s (`ARRIVED_AFTER`), scale =
    click distance / distance walked (`minimap::progress` / `measure`).
  - Rejected when the walk was more than 0.3 rad off, under 8 tiles, or
    didn't happen within 2 min.
  - The stop is used because the relay's movement destination is only
    the next step (~3.3 tiles).
  - Until calibrated, the overlay says so and the windows' "Minimap
    overlay" label is orange.
- **Roads layer** (`minimap_window::paint_roads`, under every other
  layer; outside and calibrated only):
  - Paved small tiles as light stone squares on a dark edge (at least
    2px, so roads show at any zoom); river platforms as a **blue
    hexagon** over their large tile with a white edge, so they stand
    apart from roads. Only the platform's center tile is known (as for
    routes), so a big platform shows as one hexagon.
  - Terrain comes from the cache shared with traderun routes
    (`terrain_cache`, kept 24h). `route_planner::roads_fetch` downloads
    the chunks within the minimap's reach + 96 tiles (`ROADS_AHEAD`)
    around the overlay's character, after any route download (one at a
    time). Its downloads don't make routes plan again.
  - Not seen on screen yet.
- **No window shadow**: macOS `setHasShadow(false)`. Windows 11's DWM
  shadow, rounding and border showed as a dark square around the
  transparent window, so `platform::no_shadow` disables them
  (`set_click_through` calls it).
- Calibration works on macOS / Windows only: Linux has no global mouse
  query. Not seen on screen yet.
