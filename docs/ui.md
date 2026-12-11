# UI: tray, popup, main window, floating window

> Part of the project docs; the rules in `AGENTS.md` (keep current and compact, decided = user decisions, unverified flags) apply here too.

## Tray

`src/tray.rs`, drawn with tiny-skia at 36px. A ring in the overall status
color surrounds a **stamina pie** in the same color. The filled part is
current / max stamina. It starts at 12 o'clock and fills
**counter-clockwise** (clockwise "felt wrong"). Unknown stamina = solid
dot.

**Label** (`Model::label_text`, tray character): on macOS it's the text
next to the icon (`set_title`, plain, one color); on Windows/Linux it's
the tooltip. Example: `Leatherworking 22% — T2 grown; T1 needs water ·
Resting`. Parts, in order:
1. The last skill that gained XP.
2. Craft percent, appended with no separator. Hidden when no craft
   progressed in the last 30s.
3. After an em dash, the plant summary: `T1, T2 grown` (every plant of
   the tier is grown) and `T1 needs fertilizer` / `needs water` (any plant
   of the tier needs it), joined by `; `. Informational only; it doesn't
   affect the status color.
4. Every non-healthy report's message, worst first, joined by `·`.

**Offline**: only the plant summary and the issues show. Skill and craft
are stale, but plants keep growing.

**No gray text in the menu bar** (hard to read). Loading = orange ring,
empty pie, "Loading…".

## Popup panel

`src/ui.rs` `Panel`, opened by clicking the tray. Contents, top to bottom:
- Header: status dot, name, relay connection state. Then the character
  switcher and the status reports.
- Stats: a stamina bar colored by `status::stamina_rgb` (green above
  30%, blending to orange at 20% and red at 5% and below); a food bar; a
  satiation bar (red at or below the alert threshold); total XP; last
  skill; last gain.
- Sections: Plants, Gathering, Passive crafts, Crafts, Nearby dungeons.
- An *Update available* row, then *Settings* (brings up the main window,
  closes the popup) and Quit.

Sections:
- **Plants**: the growth tracker lists only tiers with plants growing
  (count + time until the whole tier is grown; `~` = estimate). Then
  separate rows for *Needs fertilizer*, *Needs water* and *Ready to
  harvest*, with per-tier counts.
- **Gathering** (`Model::active_gather`): the resource last hit. Shown
  while it was hit in the last 30s (`GATHER_WINDOW`, so it doesn't blink
  between hits) and more recently than the last craft progress.
  - Extraction: health left, as a percent rounded up.
  - Fishing spot: its in-game timer left, bar = left / catalog duration
    (health if it has no timer).
  - Prospecting prize: attempts left, "12 left" / "12 / 36 attempts".
  - A used-up resource's rows are deleted. The feed keeps its last state
    with health 0 (`Feed::gather`, `last_gather`), so the bar shows 0%
    until the window ends. A per-action bar existed and was removed
    because it blinked.
- **Passive crafts**: grouped by building + item, with the running
  count, time until the group is done and how many are ready. Running
  groups first.
- **Crafts**: `ui::craft_rows` (shared with the main window cards):
  progress bar, percent, Paused / Done.
- **Nearby dungeons** (last; only when any are in range;
  `Model::nearby_dungeons`, nearest first): name, green **Open** or
  orange **opens in 3m** with a respawn bar, and "T1 · 20 tiles ·
  cleared, collapses in 40s · 1 inside" below. Distance is from the last
  **overworld** position: inside an interior the position is the
  interior's own.
- **Food bar**: the food regen buff's time left / its duration, with the
  active food buffs on the line below (`FoodBuff::short_name`: "Level 3
  Food Regen" → "Regen 3"). Food *names* were dropped: too long, and
  often ambiguous. Orange under 5 min (`status::food_rgb`); a full red
  "None" bar when no regen is active; "–" until the relay delivers buffs.

The popup and tray don't show placeables, market orders, drops or combat
(not asked for).

**Timers** (`types::duration_string`): `1h 05m`, `4m` (minutes rounded
up, so never `0m` with time left), and seconds only under a minute
(`42s`). The compact layout uses `short_duration_string` (`15s`, `5m`,
`1h 15m`, `2h`). Light/dark colors follow the window appearance
(`Theme`).

## Badges

`core::badges`, shown under section titles in the popup, floating windows
and main window cards. There is one pill per *type + tier + state*, with
a count (`Grain T1 ×6`), most urgent first.
- **Colors**: red = action needed; orange = processing (growing, passive
  craft running, craft worked on in the last 30s); gray = idle (paused,
  queued); green = finished.
- **Names**:
  - Crafts and passive crafts: the item's tag + tier (`item_desc`), else
    the item name.
  - Plants: the crop from `<stage> <quality> <crop>` (Embergrain → Grain,
    Starbulb → Bulbs, Wispweave → Fiber).
  - Dungeons (`badges::dungeons`): name + tier; green when open, orange
    while respawning.
- **Hover** (`Badge::tooltip`) by color:
  - gray: `8% done` / `Queued`;
  - red: what's needed (`3 need fertilizer · 1 needs water`);
  - orange: time left (`next 4m · all 14m`; `~` only when the growth
    timer row is missing). Crafts have no ETA here, so they show percent;
  - green: `Ready to harvest` / `Ready to collect` / `Done`.
- **Claim line** (crafts and passive crafts): goes on its own line under
  the title; at the end of the line it was cut off. It's shown only when
  it matters (`badges::Claims`): the character's crafts span more than
  one claim, or this building is at least 150 small tiles
  (`FAR_FROM_CLAIM`) from the last overworld position. Claim id 0 names
  nothing.
- **Pulse** (opacity animation): when something in an orange badge with a
  known end finishes within 30s (`Badge::ends_soon`,
  `ui::PULSE_WITHIN`). GPUI redraws every frame while one pulses.
- **Tier rows** (`badges::by_tier`): with more than one tier, there's one
  row per tier under a `T2` heading, and the badges drop the tier
  (`Grain ×6`); untiered go last.
  - Floating window: the headings sit in the label column, so all badges
    line up.
  - Popup: a narrow column left of the badges.

## Main window

`src/main_window.rs`, 680×760, titled and resizable, laid out after the
user's canvas design "Main window (settings) · 680 V2".
- **Sidebar** (160px): General, Accounts, Minimap, Prospecting,
  Traderun, Dungeons, Mining, Forestry, Fishing, Hunting, Slayer.
- **Sidebar bottom**: *Update available*, or **Check for updates** while
  none is known, then Quit. The check's result text goes **above** the
  button: the block grows upward, so the buttons don't jump.
- The version shows in the bottom-right corner of every page. The window
  opens on General; switching pages cancels the character search.

Pages:
- **General**:
  - Sounds: checkboxes, volume (20 segments of 5%, default 50%), *Test*.
  - **Trackers**: a grid of cards, 3 per row, in two groups: *General*
    (Crafts, Passive) and *Professions* (Plants, Trees, Fishing, Animals,
    Traps, Other). Click a card to show / hide its section; its speaker
    switches notifications. The design left out Sifters and Surveyors, so
    the Other card switches them too.
  - *Only show overlays while BitCraft is focused* (macOS / Windows).
- **Accounts**: *Add character* and one character card per row.
- The other pages are described in their feature sections.

**Character card**:
- Content: the floating window's content plus total XP and every craft's
  progress.
- Header: dot, name, money bag, **Mute** (sounds only; notifications
  still show), **Floating** (opens / closes its floating window), ✕.
- It's a stateful element with its own id, so badge and tooltip ids don't
  collide between cards.

**Lifecycle**:
- The window opens at launch on every platform. **Closing it quits**
  (`on_window_should_close` → `cx.quit()`; GPUI defers it, so calling it
  from that callback is safe).
- It also acts as the keepalive window: GPUI quits on Windows/Linux when
  the last window closes.
- The popup's *Settings* button calls `main_window::show` → GPUI
  `activate_window`.
- **Gotcha**: calling AppKit directly from a GPUI click handler (e.g.
  `makeKeyAndOrderFront`) re-enters GPUI and crashes. Use GPUI's deferred
  window calls, or defer native ones the way `platform::set_window_frame`
  does.

**Character search**:
- GPUI has no text input, so typing arrives as key events.
- Debounced 300ms. Enter picks the first result, Escape cancels; tracked
  characters show bold.
- The window takes focus normally (unlike the overlays), so typing goes
  straight into it.
- Each character is saved with `user_id` (entity id, used by every query)
  and `username` (display only; refreshed from `player_username_state`
  and saved by `AppState::flush`).

## Floating window

`src/floating.rs` (formerly the "info window"). A 260px card **per
character**, always on top, never focused, toggled from its main window
card.
- **Position**: top-right of the main display by default, shifted one
  window width left per list position. Drag it to move it. The position
  and open state are saved per character; a saved position on a display
  that's gone falls back to the default.
- It re-renders on every model change and the 1s tick, and is sized to
  its content.

**Normal layout**:
- **Header**: dot, name, XP drops (as in compact; hidden offline or while
  loading), money bag, compact toggle, ✕.
- **Status line**: the worst issue, else the Activity message, with the
  last skill. Hidden offline. Under it, the current work, by priority:
  - Prospecting, when pinged after the last gather hit and craft
    progress: "Argent Ore · 1/11", "21 SW", and a purple bar (steps done)
    with the estimate inside.
  - The gather target, by the popup's rule: name + health %, and a 16px
    green `labeled_bar` with `health / max` inside (a fishing spot shows
    its time left).
  - Else the current craft (active, else last worked on): percent, bar,
    ETA and refills (see Data decisions in `AGENTS.md`).
- **Bars** (16px, value inside, `info::labeled_bar`), hidden offline:
  - stamina (popup colors);
  - health (`status::health_rgb`: pink, orange at 50% or less, red at
    15% or less);
  - food: time left; hover lists the buffs with time left
    (`Regen 3 · 41m`).
- One row per **shown section** (see `docs/placeables.md`) with badges and "next
  grown in 5m" / "next done in 4m" underneath. A Dungeons row shows
  while any dungeon is in range.

**Compact layout** (saved per character, 300px; the window keeps its
top-left corner when it resizes):
- **Header**:
  - Dot and name; hovering either lists every issue.
  - **XP drops** in the game's style: the skill's glyph + `32 EXP`,
    rising and fading over 2.4s (`XP_DROP_SECONDS`), at most 2 at once
    (`XP_DROPS_SHOWN`). One drop per XP update, for the skill with the
    biggest gain (`ExperienceTracker::drops`).
  - Money bag (stays visible offline).
  - A **heart** (`status::compact_health_status`: red under 20%, orange
    under 70%).
  - A **fork and knife** (`status::compact_food_status`: red with no
    regen buff, orange in its last 15s).
  - Icons are gray while unknown and hidden offline or while loading.
- The stamina bar and the current work sit side by side. Offline, only
  the status message shows.
- **Sections**: one column each, 3 per row (`COMPACT_COLUMNS`), filled
  with **tier chips** (`badges::tier_chips`): one `T1` chip per tier and
  state.
  - Hover lists the chip's badges; chips pulse like badges.
  - A 2px progress bar runs along the chip's bottom edge, for the least
    done item (`TierChip::progress`, `Badge::progress`).
  - Plant progress comes from the seen start → timer end; else timer
    end − catalog max duration; else seen start + duration.
  - The label line shows the time until the next one is done
    (`badges::next_end`).
- **Dungeons** (`compact_dungeons`), only while any is in range:
  "Dungeons · 2 open", then up to 3 closed ones, soonest first
  (`COMPACT_DUNGEONS_SHOWN`), each with an orange respawn bar ("cleared ·
  6m" while still collapsing).
- Expand and ✕ show only while the mouse is over the card. Hover is
  tracked with window-level mouse move / exit listeners
  (`hover_tracker`): GPUI clears `on_hover` only on a mouse move.

**Platform notes**:
- **On top**: macOS uses GPUI's `PopUp` kind (popup level, all Spaces;
  `Floating` is normal level there). Windows uses `HWND_TOPMOST` +
  `WS_EX_NOACTIVATE` (`platform::make_overlay`).
- **Drag**: macOS calls `performWindowDragWithEvent` (GPUI's
  `start_window_move` is a no-op there). Linux uses `start_window_move`;
  Windows uses `WindowControlArea::Drag` on the header.
- **Wayland**: every window opens at origin 0,0 (`platform::open_bounds`).
  GPUI 0.2.2 sends the requested origin as the xdg window-geometry offset
  on each resize, which shifted and clipped the card (user report, KDE).
  Its resize also sends device pixels, so at scale above 1 the frame can
  be too big until the next configure. That part needs a GPUI fix.

## Market orders

A green **money bag** (`floating::market_icon`) shows when filled buy /
sell orders are waiting at a market. Hover lists one line per region
(`Region 14: 942 coins · 2 items`). It appears in both floating headers
and the main window card header. It shows while offline (orders fill
without the player), but not while loading. No notification. Data:
`closed_listing_state`.
