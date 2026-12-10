# BitCraft Tracker

> **Keep this file up to date.** Any agent (or human) changing behavior, data
> sources, status rules, UI layout, or project settings must update the
> relevant section here in the same change. If a decision below is reversed,
> edit it rather than appending a contradiction. Record the *why*, not just the
> *what*.

## What it is

A tray / menu bar app (macOS, Windows, Linux) that shows, at a glance, the
status of the user's characters in the game **BitCraft** (several can be
tracked at once; see Multiple characters). Written in Rust with
[GPUI](https://gpui.rs) (Zed's UI framework). **All game data comes from
one place**, the community read-only SpacetimeDB relay
[relay.bitcraftsync.app](https://relay.bitcraftsync.app): its websocket
mirrors for everything about the character, its HTTP API for player
search and the region list (user request: "one source of truth, a half
functioning app is unpredictable"; see Data sources). The
status lives in the tray icon and its popup panel, the configuration in a
small **main window** (see Main window), and an optional always-on-top
**floating window** shows an overview while playing.

The goal is a quick "is my character still doing something useful?" check
while the user is AFK-crafting/gathering, without tabbing into the game.

**History**: this started as a native macOS SwiftUI app (`MenuBarExtra`); it
was ported to Rust/GPUI to run on Windows and Linux too, and the Swift app
was then removed. Behavior was kept identical; decisions below that mention
"user preference" came from that app's development.

## What it shows

**Multiple characters** (user request): every tracked character has its
own `Model` (trackers, status reports, notifications, sounds) in
`AppState::characters`, in the order of `settings.characters`. They're
added with the main window's *Add character* search and removed with ✕ on
their card. Where only one fits (user choice, "worst status, one popup"):
the **tray** (icon + label) follows the character with the **worst
status** (`ui::tray_index`; loading counts as warning, ties go to the
first in the list), and the label starts with its name (`Bob: No food`)
when more than one is tracked (one character: no name, saves menu bar
space). The **popup** shows one character at a time with a **switcher**
(a pill per character, status dot + name) above it; it opens on the tray
character and resets to it when closed. Desktop notifications are
titled `<name>: <event>` for every event. With no characters the tray
says "No character" and the popup points to Settings.

**Tray icon** (`src/tray.rs`, drawn with tiny-skia, 36px for HiDPI):

1. **Status indicator**: a thin ring in the overall status color, around a
   **stamina pie** in the same color (filled slice = current/max stamina,
   faint tint = empty part, solid dot when stamina is unknown). Pie starts at
   12 o'clock and fills **counter-clockwise** (user preference; clockwise
   "felt wrong").

**Label text** (`Model::label_text`, of the tray character), e.g.
`Leatherworking 22% — T2 grown; T1 needs water · Resting`. On **macOS** it's
shown next to the icon (`set_title`, plain text, one color). Windows/Linux
trays can't show text, so it's the **tooltip** there.

1. **Last skill** that received experience.
2. **Craft progress** of the actively worked-on craft, as **percent done**,
   directly after the skill name (no icon, no separator; user preference).
   Hidden when no craft progressed in the last 30s.
3. **Plant summary**, after an em dash, parts joined with `; `:
   `T1, T2 grown` (tiers where *every* plant is grown),
   `T1 needs fertilizer` / `T2 needs water` (tiers where *any* plant needs it).
   Hidden when there's nothing to report. Informational text, not a status
   report (doesn't change the indicator color).
4. **Active issues**: messages of all non-healthy status reports, worst
   first, separated by `·`.

**Offline**: when the character is signed out of BitCraft, a `Player`
report goes **alert / "Player offline"** (red ring; user asked for red, and
for "Player offline" rather than just "Offline"). The label then shows the
**plant summary + the issues** (`T2 needs fertilizer · Player offline`): no
skill or craft (stale while offline), but plants keep growing, so the user
asked to keep their status (an earlier request had hidden it). Going offline
is an error-state notification (the report is `healthy / Online` while
online, so it's a transition). Activity, Satiation and Food reports are
**cleared** while offline (idling offline isn't a problem, and clearing
means coming back online is a "first report", so it never notifies).

Detection (`Model::evaluate`): the relay's `player_state.signed_in` (the
game's own value; changes instantly). Unknown (relay has no
`player_state` row yet) counts as online. BitJita's `signedIn` used to be
a fallback; removed with the other fallbacks.

**Popup panel** (`src/ui.rs`, `Panel`), opened by clicking the tray icon,
for one character (see Multiple characters):
header (status dot, character name, connection state of the relay), the
character switcher (several characters only),
per-source status reports, stats rows (stamina bar `current / max`,
**colored by stamina** (`status::stamina_rgb`, user request): green above
30%, blending to orange at 20% and to red at 5% and below; **food bar** right below it; **satiation bar**
`current / max`, green, red at/below the alert threshold; total XP; last
skill; last gain), plants, passive crafts,
crafts (progress bar, percent, Paused/Done), an **Update available**
row when GitHub has a newer release (see Releases), and a bottom row with
*Settings* (brings up the main window and closes the popup) and Quit. The
character picker, floating window toggle and sound settings used to be in
the popup; they moved to the main window.

- **Plants section**: a **growth tracker listing only tiers with plants
  currently growing** (count + time until the whole tier is grown, `~` when
  estimated), then separate rows for *Needs fertilizer*, *Needs water* and
  *Ready to harvest* with per-tier counts (user asked for growing-only in the
  tracker and the needs shown separately).
- **Gathering section** (user request; above Crafts, only while
  gathering): the resource last hit (`Model::active_gather`) like a craft
  row: name, value, green bar (`ui::GATHER_RGB`), and "skill · tier ·
  health / max" below. **Forestry, foraging, mining** (and anything else
  extracted): the resource's **health left** in percent (rounded up).
  **Fishing**: the spot's **in-game timer** instead (user's choice; e.g.
  a baited lake school turns dormant after 400–500s, a frenzied ocean
  school after 900s), as time left (`duration_string`: minutes, seconds
  only under a minute), bar = time left / the timer's catalog duration;
  health if the spot has no timer. **Prospecting prizes** (Argent Ore,
  a Hexite fragment, …; user request: they use "some amount of attempts",
  not health): the **attempts left** ("12 left", details "12 / 36
  attempts"; floating windows: "12 left" next to the name, "12 / 36"
  inside the bar); see Data sources, Gather target. Shown while the resource was hit in
  the last 30s (`GATHER_WINDOW`, so it doesn't blink between hits; an
  earlier per-action bar was removed for that) and more recently than
  the last craft progressed. When the resource is used up its rows are
  deleted; the feed then keeps the last seen state with health 0
  (`Feed::gather`, `last_gather`), so the bar shows 0% until the 30s
  window ends and the "Resource depleted" notification fires. Not in the
  tray label.
- **Nearby dungeons section** (user request; last, only when any are in
  range): dungeons the filter wants (range or Global, shown tiers; see
  Main window), nearest first (`Model::nearby_dungeons`): name, green
  **Open** or orange **opens in 3m** (`Dungeon::opens_at`), an orange bar
  of the respawn while collapsed, and "T1 · 20 tiles · cleared, collapses
  in 40s · 1 inside" below (no distance when the position is unknown). Distance is from the character's last
  **overworld** position (inside a dungeon / building the position is the
  interior's, so the entrance stays "nearby"). Not in the tray label.
- **Passive crafts section**: grouped by building + item, with running count,
  time until the whole group is done, and how many are ready to collect.
  Running groups first. Not in the label (user didn't ask for it).
- **Food bar** (below stamina, user request): green bar of the food regen
  buff's time left (remaining / buff duration) with the time (`41m`), and a
  short summary of the active food buffs on the line below (`Regen 3 ·
  Deluxe Action Speed 2`; `FoodBuff::short_name` turns "Level 3 Food Regen"
  into "Regen 3"). Food *names* were shown first but dropped (user: too
  long; several foods give the same buffs, so it was often "A / B"). Orange
  under 5 minutes left (`status::food_rgb`, user request); full red bar +
  red "None" when no food regen is active (full so the red shows); "–" until the relay
  delivered buffs.
- **Badges** (`core::badges`, user request; under each section title in
  the popup and in the floating window): one pill per *type + tier* and state,
  with a count, e.g. `Grain T1 ×6`, `Ingot T2`, `Rope T5`. Colors: **red**
  = action needed (plant needs fertilizer/water, trap needs bait, animal
  needs food; see Placeables), **orange** = processing
  (growing, passive craft running, craft worked on in the last 30s),
  **gray** = idle (paused craft, queued passive craft), **green** =
  finished (grown, ready to collect, craft complete). Most urgent first.
  Dungeons (`badges::dungeons`): the dungeon's name + tier, green = open,
  orange = cleared / collapsed with the time until it's open again
  (pulses near the end; chips' tiny bar = respawn progress).
  Crafts and passive crafts use the crafted item's **tag** + tier (relay
  `item_desc` columns 10 / 9), falling back to the item name. Plants use the crop from the placeable name
  (`<stage> <quality> <crop>`; quality = tier): Embergrain → Grain,
  Starbulb → Bulbs, Wispweave → Fiber (the only three crops in the
  catalog; the user's examples were "Grain" and "Bulbs").
  **Hover text** (`Badge::tooltip`, user request) by state: gray → percent
  done (`8% done`; queued passive crafts: `Queued`), red → what's needed
  (`Needs fertilizer`, `3 need fertilizer · 1 needs water`), orange → time
  left (`4m left`, `next 4m · all 14m`, `~` = estimate, only when the relay's
  growth timer row is missing), green → `Ready to
  harvest` / `Ready to collect` / `Done`. Active crafts have no time left
  (the rate-based ETA was removed), so orange crafts show percent too.
  **Claim** (user request; crafts and passive crafts, so also the compact
  chips' hover): `at CSB Port Aurora` on its **own line under the
  title** (user report: at the end of the line it was cut off at the
  floating window's edge), or `at Port Aurora ×2, Hilltop` when a badge
  spans claims, **only when it matters**
  (`badges::Claims`): the character's crafts + passive crafts are in
  more than one claim (then every one is named), or this craft's
  building is ≥ 150 small tiles (`FAR_FROM_CLAIM`; a big claim is ~60
  across) from the player's last overworld position. Unknown position →
  only the several-claims rule. Buildings outside a claim (claim id 0)
  name nothing.
  **Pulse** (user request): a plant / passive craft badge pulses
  (opacity animation) when something in it finishes within 30s
  (`Badge::ends_soon`, `ui::PULSE_WITHIN`). Only orange badges with a known
  end time; GPUI redraws every frame while one pulses.
  **Tier rows** (`badges::by_tier`, user request): when a section has
  more than one tier, its badges are split into one row per tier with a
  `T2` heading (ascending; untiered last) and the badges drop the tier
  (`Grain ×6`). With a single tier it's one row with `Grain T1 ×6`. In
  the floating window the tier headings sit (left-aligned, flush with the label) in the label column under
  "Plants"/"Passive"/"Crafts" (user request, so all badges line up); in
  the popup they're a narrow column left of the badges, under the section
  title.
- **Timers** (plants, passive crafts, food, last gain; `core::types::duration_string`):
  `1h 05m`, `4m` (minutes rounded up, so never `0m` with time left), and
  seconds only under a minute, `42s` (user preference; was `4m 12s`).
- Light/dark colors follow the window appearance (`Theme`).

**Market orders** (user request): a green **money bag** icon
(`floating::market_icon`, `assets/icons/money_bag.svg`) when the
character has filled buy / sell orders waiting to be collected at a
market; hover: "Orders to collect" and one line per region, e.g.
`Region 14: 942 coins · 2 items`. Shown in both floating window headers
and the main window card header; not in the popup or tray (not asked
for). Also while offline (orders fill without the player), not while
loading. No notification or sound. Data: relay `closed_listing_state`
(see Data sources).

**DPS meter**: see DPS meter.

**Main window** (`src/main_window.rs`, user request: replaced the
invisible keepalive window; layout from the user's canvas design "Main
window (settings) · 680 V2", which replaced one long scrolling page): a
normal titled window (680×760, resizable) with a **sidebar** (160px:
General, Accounts, Prospecting, Traderun, Dungeons, Mining, Forestry,
Fishing, Hunting, Slayer; the *Update
available* row, or **Check for updates** while none is known (user
request; see Releases, Update check), and Quit at its bottom) and the selected **page** on the
right (scrolls), with the app version (`v0.1.3`, small, gray) fixed in
its bottom-right corner on every page (user request). Opens on General. Switching pages cancels the
character search.
- **General**: *Sounds* (craft finished, out of food, idle, resource
  depleted, trade request; volume as 20 segments, *Test*) and
  **Trackers**: a grid of small cards, 3 per row, in two groups
  (user request): *General* (Crafts, Passive) and *Professions*
  (Plants, Trees, Fishing, Animals, Traps, Other). Clicking a card
  shows / hides that section (green outline when shown, grayed when
  hidden); the speaker in its top-right corner turns its notifications
  on / off (see Placeables, Settings). The design left out Sifters and
  Surveyors; the **Other** card switches them together with Other
  (they're other placeables too). Hover = what's in it. **Overlays**
  (macOS / Windows only): *Only show overlays while BitCraft is
  focused* (see Overlay windows in Key design decisions).
- **Accounts**: "Accounts" + *Add character* (search) and the
  **character cards**, one per row (see below).
- **Prospecting**: *Display*: Enabled (the prospecting window), map
  turns with the character, minimap overlay (note: set the game's
  minimap to Locked, user request), step timing (search timer); *Sounds*:
  on the spot, step found. See Prospecting.
- **Traderun**: open the contract tracker when carrying a shipment,
  point to the drop-off on the minimap overlay, contract ending /
  expired notifications (all on by default); *Route*: plan a route to
  the drop-off, optimize for (fastest / balanced / fewest clicks),
  clear terrain cache; *Sounds*: very close to
  the drop-off, stopped walking with a shipment (off by default). See
  Traderunning.
- **Dungeons**: *Nearby dungeons*: **range** (Off, 250, 500,
  **1,000** (default), 2,500, 5,000 small hex tiles, or **Global**;
  `dungeons::RANGES`, saved as `dungeon_range`, Global = `u32::MAX`;
  user asked for "a good default": 1,000 covers the dungeon you're at
  plus its nearest neighbors, region 14's entrances are ~800–3,000 tiles
  apart; Global (user request) = every dungeon in every mirrored region,
  also without a known position; Off hides the list and stops the
  alerts), **tier filter** (user request; a checkbox per tier seen so
  far, plus hidden ones so they can come back, `AppState::dungeon_tiers`;
  unchecked tiers are left out of every list and alert; saved as
  `dungeon_hidden_tiers` so new tiers show; unknown tier always shows;
  `DungeonFilter`) and the respawn **alert lead time** (When it opens,
  5s / **10s** (default) / 15s before; `dungeons::LEADS`, saved as
  `dungeon_alert_lead`; user request: "alert 5-10 seconds before the
  dungeon opens"); the respawn alert always plays its **sound**, no
  checkbox (user request: range Off = no alert and no sound, any range
  = on); *Dungeon runs* (see Dungeon runs); *DPS meter*: show the
  meter, show the cast bar (note: only the defenseless phase in the T7
  dungeon, user request), show threat in the cast bar, the **threat
  alert** percent with its *Sound* checkbox (user request: the cast bar
  between the meter and the threat alert; see DPS meter, Threat alert);
  *Araknir Den (T7)* (user request: everything T7 together): the
  boss defenseless sound, the **boss room alert** player count
  with its *Sound* checkbox on the same line (user request). The DPS meter's acknowledgement note (the user's wording) was
  dropped in the design. See DPS meter, Notifications.
- **Mining**, **Forestry**, **Hunting**: drop alerts (see Drops).
- **Fishing**: the **escaped fish** alert toggles (see Notifications).
- **Slayer**: the *Slayer window* switch, the minimap markers' max
  range and text size, and the monster kinds to track (see Slayer).
**Character card** (full width of the Accounts page; user request): the floating window's
content (status line with current craft / gather target, stamina /
health / food bars, a badge row per shown section) plus **total
XP** and **every craft's progress** (name, Paused/Done, percent, bar,
"building · progress / total"; `ui::craft_rows`, shared with the popup).
Header: status dot, name, the **money bag** (see Market orders), **Mute** (no sounds for this character;
notifications still show; saved as `muted`), **Floating** (opens/closes
its floating window) and ✕ (stops tracking it; closes its floating
window, sends `Command::Untrack`). Each card is a stateful element with
its own id so badge / tooltip ids don't collide between cards. Opened at launch (centered, activates the app) on every platform.
**Closing it quits the app** (user request; `on_window_should_close` →
`cx.quit()`, which GPUI defers, so it's safe from that callback). Since
it's open for the app's whole life, it also does the keepalive window's
old job (GPUI quits on Windows/Linux when the last window closes). The
popup's *Settings* button brings it to the front (`main_window::show`:
GPUI's `activate_window`, which defers the native call and restores a
minimized window on Windows). An earlier version hid the window on close
and showed it with a direct `makeKeyAndOrderFront`; calling that AppKit
method from inside a GPUI click handler re-entered GPUI and crashed. Use
GPUI's deferred window calls (or defer native ones like
`platform::set_window_frame` does). It takes focus normally
(unlike the popup), so the character search types straight into it.
Windows/Linux behavior is untested.

**Floating window** (`src/floating.rs`, user request; was called the
"info window", renamed by user request): a small (260px) always-on-top
card **per character**, toggled from its card in the main window, for
keeping an eye on the character while playing. Top-right corner of the
main display by default, one window width further left per character
(list position) so they don't stack; **movable** by
dragging (anywhere on macOS/Linux, the header on Windows). Position and
open state are saved per character in `settings.json`
(`characters[].floating_origin` / `floating_window`) and restored at
launch; a saved position on a display that's gone falls back to
the default. Never takes focus. Content:

- header: overall status dot, character name, the **XP drops** (same as
  the compact layout below; user request; hidden offline / loading), the
  **money bag** (see Market orders), the **compact toggle** (switches to the compact layout) and ✕ (closes it);
- status line: the worst issue, or the Activity message when all is well,
  with the last skill; the current craft (active, else the last worked on)
  with percent and bar, or, while gathering and more recent than the
  craft, the gather target (same rule as the popup's Gathering section):
  name + health %, and a 16px green `labeled_bar` with `health / max`
  inside (user request, like stamina/health/food; a fishing timer shows
  its time left inside instead); or, while **prospecting** (see
  Prospecting) and pinged after the last gather hit / craft progress:
  "Argent Ore · 1/11" with "21 SW" on the right and a purple bar (steps
  done) with the estimated next step inside ("N 8190 E 5951"); hidden
  offline;
- bars (16px, value centered **inside** the bar, user request;
  `info::labeled_bar`): stamina (`current / max`, popup colors),
  **health** (relay `health_state`, max = stats value 0; pink, orange at
  ≤ 50%, red at ≤ 15%, `status::health_rgb`), food (time left, popup colors; **hover** lists the
  active food buffs, one per line with time left, e.g. `Regen 3 · 41m`;
  user request, instead of a summary line under the bar); hidden
  while offline (user request; stale, and the status line says "Player
  offline");
- one row per shown section (see Placeables): plants, passive crafts,
  crafts, then trees, animals, traps, fishing, sifters, surveyors, other
  (those only while the character has any): **badges** (see below),
  with "next grown in 5m" / "next done in 4m" / "next mature in 6h 22m"
  / "next ready in 2h 31m" underneath; plus a
  **Dungeons** row (nearby dungeons' badges, "next opens in 3m") only
  while any are in range (also on the main window card). The compact
  layout has its own Dungeons section (see below).

**Compact layout** (user request, from their sketch; per character,
saved as `floating_compact`; 300px wide, the window resizes and keeps
its top-left corner):

- header: status dot and name (hover on either, user request: every
  issue, or the Activity message), then **XP drops** like the game
  shows them (user request; replaced a skill icon with "+18" above it):
  the skill's **icon** (BitCraft's own glyph, see
  `assets/icons/README.md`) + `32 EXP`, rising through a fixed 84×32px
  area and fading out over 2.4s (`XP_DROP_SECONDS`), **at most 2 at
  once** (`XP_DROPS_SHOWN`; the game shows 3, user's choice for compact).
  One drop per XP update, for the skill with the largest gain
  (`ExperienceTracker::drops`, last 3 kept; the animation runs once per
  drop id, and the drop leaves the list once its time is up). Then a
  **heart** (red under 20% health, orange under 70%, else green;
  `status::compact_health_status`, user's thresholds, stricter than the
  health bar's) and a **fork and knife** (red without a food regen buff,
  orange in its last **15 seconds**, else green;
  `status::compact_food_status`; the user wrote "15sec", unlike the food
  bar's 5 min; hover: the food buff list). Gray
  while unknown. Icons hidden while offline or loading. The **money
  bag** (see Market orders) sits between the XP drops and the heart and
  stays visible offline.
- stamina bar (left) and the current work (right) side by side, each with
  a small label line above a 16px `labeled_bar`: the craft (name,
  percent, blue bar), the gather target or prospecting (same rules as the
  normal layout; prospecting: name + "21 SW", the estimate inside, no
  step count, too narrow); the status message when there's none. Offline: just the
  status message ("Player offline").
- one **column per shown section** (see Placeables), **3 per row**
  (user request, `COMPACT_COLUMNS`; vertical dividers inside a row, a
  horizontal one between rows, a short last row keeps the column widths):
  Plants | Crafts | Passive, then Trees | Animals | Traps, … Columns of tiny
  **tier chips** (`badges::tier_chips`): one `T1` chip per tier *and*
  state in the badge colors (so a tier with growing and grown plants
  shows an orange and a green `T1`), kinds merged; hover lists them one
  per line (`Grain T1 ×6 · 4m left`); pulses like the badges. `–` when
  empty, `…` while passive crafts load. A **tiny progress bar** (2px,
  state color) along each chip's bottom edge (user request;
  `TierChip::progress`): crafts' progress, plants' and passive crafts'
  time elapsed (`Badge::progress`); the *least* done item, so it's full
  when the whole chip is (like "all grown in"). Plants: seen start →
  timer end, else timer end − catalog duration (the max of a random
  range, so it may start partly filled), else seen start + duration.
  No bar when nothing has a known progress (done, needs action, queued).
  Plants' (and every placeable section's) label line also shows the
  **time until the next one is grown / ready** (user request), compact: `15s`, `5m`, `1h 15m`, `2h`
  (`types::short_duration_string`: minutes rounded up, no leading zero;
  `~` = estimate; `badges::next_end`).
- **Dungeons** (user request): under the section
  columns, only while any dungeon is in range (`compact_dungeons`). A
  "Dungeons" heading (with "2 open" in green, "+N closed" past the cap),
  then one row per **closed** dungeon, soonest respawn first, at most 3
  (`COMPACT_DUNGEONS_SHOWN`): name (110px, ellipsis) and a 16px orange
  `labeled_bar` filled with the respawn progress, time left inside
  (`short_duration_string`; "cleared · 6m" while it's still collapsing,
  bar empty since the respawn hasn't started). Hover: name · distance ·
  players inside.
- **Buttons**: expand and ✕ appear in the header only while the mouse is
  over the card (the user wasn't sure where they'd go; this keeps the
  card clean). Hover is tracked with window-level mouse move / exit
  listeners (`hover_tracker`), not `on_hover`: GPUI clears `on_hover`
  only on a mouse move, and leaving the window sends an exit event.
  The main window's *Floating* button still closes it either way.

Same data and timer format as the popup; it re-renders on every model
change and the 1s tick, and is sized to its content like the popup.
Staying on top: macOS uses GPUI's `PopUp` kind (popup window level, all
Spaces, next to fullscreen apps; `Floating` is normal level there).
Windows: `HWND_TOPMOST` + `WS_EX_NOACTIVATE` (`platform::make_overlay`).
Dragging: macOS `performWindowDragWithEvent` from the mouse-down (GPUI's
`start_window_move` is a no-op there), Linux `start_window_move`, Windows
`WindowControlArea::Drag`. Linux/Windows behavior is untested (on X11 a
PopUp is a "notification" window; the WM may not let it move).
**Wayland**: windows are opened at origin 0,0 (`platform::open_bounds`,
all three windows). GPUI 0.2.2 keeps the requested origin as the window's
bounds origin on Wayland and its `resize` sends it as the xdg
window-geometry offset, so after every fit-to-content the compositor
showed the card shifted up-left by the requested position (100,100: GPUI
has no primary display there), clipped, in an oversized frame, until a
configure (e.g. clicking it) reset it (user report, KDE, after switching
to a game and back). Its `resize` also sends the geometry size in device
pixels, so with a scale above 1 the frame may still be too big until the
next configure; that one needs a GPUI fix.

## Placeables

User request: track more than crops: "cages (lobster cages), sifters,
trees, animals etc.", each category switchable in the floating windows,
notify when ready, trees only once mature. `src/core/placeables.rs`.

**Sections** (`placeables::Category`, display order; its key, titles,
description, "next … in" verb and switches are one row each in
`placeables::INFO`): Plants, Crafts,
Passive (as before), then the placeable categories, by `placeable_desc`
tag (`Category::from_tag`; found by listing region 14's catalog, 631
placeables, and its `placeable_group_desc` placement groups):

| Section | Tags | Cycle (from the catalog) |
|---|---|---|
| Plants | `Farmed Crop` (crops, `PlantTracker`, unchanged), `Rice Farming` | Rice: young seedling → (timer) healthy or sick → plant (harvest); sick withers unless treated |
| Trees | `Plantable Tree`, `Planted Tree` (coconut) | Sapling (20 min) → tree (8h) → **mature** (chop). A growing tree can be chopped too, but only mature is "ready" (user request). Coconut: sprouted → sproutling / young tree, which can dry out (water) or get infested (clear out bugs) |
| Animals | `Tameable Animal` (Sagi Bird, Nubi Goat) | Growing → content (timer) or domesticated (collect); content → hungry / thirsty / sick (feed, water, medicine) |
| Traps | `Traps`, `Snap Trap` | Unset (bait) → baited (timer) → trapped (collect) |
| Fishing | `Fishing Trap` (lobster traps), `Fishing Net` | Empty (bait) → baited (24h) → full (collect); nets fill on a 20 min timer |
| Sifters | `Sift` | Collector (8h) → full (collect) |
| Surveyors | `Scholar's Surveyor` | Empty (charge) → charged (30 min) → full (collect) |
| Other | `Leather`, `Bricks`, `Uncharted Tailoring`, `Uncharted Carpentry` | Wet boots → dried; unfinished bricks → smoldering (douse) → finished (chisel); cocoons; shipwreck planks |

Not tracked as sections: things that spawn and despawn by themselves
(tree stashes and seeds, coconuts, shells, geodes, magnetic rocks,
trophy fish, wild equous, animal lures). Escaped fish and some drops
have their own alerts (see Drops).

**Unused catalog entries** (checked live across all 9 mirrored regions,
2026-12-07): no Rice, coconut trees (`Planted Tree`), or **Other**
(boots, bricks, cocoons, shipwreck planks) placeable exists anywhere,
so those sections are empty for now (unreleased or seasonal, likely).

**Stage** (`placeables::classify`, from the catalog, not names; checked
against every stage of the tracked tags, and live): an interaction that
turns it into another placeable **without giving items** (Bait, Feed,
Water, Charge, Treat, Douse, Clear Out Bugs; `on_destroy_outcomes`, no
`output_item_stacks`) = **needs action** (red), unless its timer leads
there anyway (a young rice seedling's optional Treat); else a growth
timer (`placeable_growth_desc`) = **growing** (orange, time left from
`placeable_growth_timer` like crops); else an interaction that **gives
items** (Collect, Chop, Harvest) = **ready** (green); else idle (gray).
Badge name (`placeables::kind`): species for trees ("Oak", "Coconut"),
animals and animal traps ("Sagi Bird"), else the thing ("Lobster Trap",
"Fishing Net", "Sifter", "Surveyor", "Rice", "Boots"); tier from
`placeable_desc` (≤ 0: none). Hover: "2 need bait", "next 4m · all 12m",
"Ready to chop".

**Shown**: the floating windows (both layouts) and the main window
cards show every section switched on in *Trackers*; Plants, Crafts and
Passive always (empty: "None" / "–"), the placeable ones only while the
character has any. Not in the popup or the tray label (not asked for).
Surveyors are titled **"Schol"** there (`Category::short_label`; user:
the compact columns are narrow, "it's scholar"); the settings table says
"Surveyors".

**Ready notification**: when a placeable becomes ready (not in the first
list), one notification per section, e.g. "Trees mature — Oak T1 ×3,
Birch T2 ready to chop", "Fishing traps ready — Lobster Trap T1 ×2 ready
to collect" (`placeables::ready_notifications`). Debounced like passive
crafts: a section's ready ones wait while another of that section ends
within 20s (`PASSIVE_BATCH_GAP`), so a bulk is one notification. Once per
time it becomes ready (collected and ready again alerts again). No sound.

**Needs-action notification** (user request; **animals only**,
`Category::alerts_needs`): an animal turns hungry, thirsty or sick
(content animals do after 9–11 min): "Animals need care — Nubi Goat T2 ×2
need food\nSagi Bird T1 needs medicine". Same rules: not on the first
list, debounced per section, once per (animal, stage), so hungry →
thirsty alerts again. Switched with the Animals *Notify* checkbox. Other
needs (empty trap, uncharged surveyor, sick rice) don't notify; add a
category to `alerts_needs` to change that.

**Settings** (main window *General*, *Trackers* cards): per section
*Show* (click the card; floating windows + cards) and *Notify* (its
speaker; its finished / ready notifications:
craft finished, passive craft finished, plants grown, the placeable
ones, animals needing care, **and their sounds**: the craft finished
sound too, which used to play with the speaker off; `AlertKind::Section`,
filtered in `AppState::flush`). Saved
as lists of what's off (`hidden_sections`, `silent_sections`, by
`Category::key`) so new sections start on.

## Drops

User request, after listing the catalog for placeables worth tracking:
everything that isn't a section is a short-lived **drop**, owned by the
player (invisible to others) and despawning on a timer
(`placeable_growth_timer`), so the fixed placeable queries already carry
them. `src/core/drops.rs` (tested), `Feed::owned`, `NetEvent::Placeables`.

| Kind (tag) | From | Lasts | Alert |
|---|---|---|---|
| Gem geode (`Geode`) | mining | 2 min | when it drops: "Gem geode — Sturdy Gem Geode · 2m to mine it" |
| Magnetic rock chunk (`Magnetic Rock`) | mining | 2 min | when it drops |
| Fertile tree seed (`Tree Seed`) | chopping | 30s | when it drops |
| Tree stash (`Tree Stash`) | chopping | 30s | when it drops; gathering a food stash may (33%) spawn a goods stash, that a treasure stash: new entities, each alerts |
| Animal lure (`Animal Lure`) | placed by the player | 2 min | when it **expires** (timer end, or its row going; it has no interaction, so nothing else removes it) |

Not alerted (user picked these five): sparkstone ore chunks, trophy
fish, summer shells, sea glass / seaweed / uncharted treasure, fallen
coconuts, wild equous (live counts were low or zero).

Drops out at the first list (app start, character added) are silent;
lures out then still alert when they expire. Settings: main window
*Mining* ("Gem geodes", "Magnetic rocks"), *Forestry* ("Tree seeds",
"Tree stashes") and *Hunting* ("Lure expired"; card labels renamed by
user request) pages, one **card** per kind like the
General page's tracker cards (user request; shared
`MainWindow::toggle_card` / `card_grid`): click = alert on / off, the
speaker = its sound (`AlertKind::Drop`, filtered in
`AppState::flush`; also muted per character). Saved as `drops` (on /
off per kind, **all off by default**: stashes and seeds come every few
minutes while chopping) and `drops.muted` (kinds without sound, by
`DropKind::key`; a list of what's off, so sound starts on). A version
with a separate bell (notification) next to the speaker, the card on
while either was on, was tried and reverted (user didn't like it).
Not shown in any window (not asked for). Not seen live yet in the app.

## Prospecting

User request: "show the estimated location" of the next prospecting step.
`src/core/prospecting.rs`, shown as the current work (see Floating window).

- **What the relay has**: `prospecting_state` (public, the player's row,
  moves with the player like buffs) is updated on **every ping**:
  steps completed / total, `next_crumb_angle` (the pointer: an angle
  range in radians, `atan2(z, x)`, 0 = east, π/2 = north; one angle for
  searches without a range, e.g. magnetic ones, unverified) and
  `to_next_node` (distance in small tiles). Both are measured **from
  where the player stood when pinging**, not from the last step. The step
  locations themselves (`crumb_trail_state`, also the prize) are
  **private**; `crumb_trail_exposed_state` only has steps already found.
- **Estimate** (`prospecting::estimate`): ping position + distance along
  the middle of the angle range. Checked live against 11 steps other
  players uncovered (5 kinds of search, several regions): 1.4–5.2 small
  tiles off; a step is found within 10–12 tiles. The given distance is a
  little noisy (±4), the angle range always contained the step. Not
  verified for single-angle searches.
- **Ping position** (`Feed::prospect`): the feed keeps the last 64
  overworld positions with `mobile_entity_state.timestamp` (when the
  player last moved) and takes the last one not after the ping. At app
  start only the current position is known: valid if the player hasn't
  moved since the ping, else unknown. The history is per region feed,
  so a reconnect or a region change also loses it.
- **Earlier pings fill in** (user request: keep showing the scan area
  instead of "Ping to locate"; `prospecting::keep_located`, kept by the
  model): every ping of the same step still bounds where that step is
  (it doesn't move), so when the last ping can't be placed, the last one
  that could (same trail, same step) is shown, marked "earlier ping" on
  the map. Only "Ping to locate" when no ping of the current step was
  placed since the app started (app started mid-step after moving).
- **Shown** (`Model::active_prospect`): steps left, pinged in the last
  15 min (`STALE_AFTER`; whether the row is deleted when a search is
  abandoned or finished is unverified), more recent than the last gather
  hit and craft progress, online. Distance / direction ("21 SW", "here"
  within 6 tiles) from the live position, so it updates while walking.
- **Coordinates** like the game shows them: **N = z / 3, E = x / 3**
  (small tiles; matched to the game's "N 8199 E 5969" at x 17,907.5,
  z 24,598.1), also the unit of the shown distance.
- Name shortened (`Prospect::short_name`): "Argent Ore Prospecting" →
  "Argent Ore", "Search for the Ancient Cargo Hold" → "Ancient Cargo
  Hold", "Magnetic Search for Umbracite" → "Umbracite".
- No notification (not asked for).
- **Sound cues** (user request; main window *Prospecting* page *Sounds*, off by default
  like the others, muted per character like the others;
  `prospecting::Cues`, tested): **on the spot** = the player comes
  within 6 tiles of the estimate (where the window says "here"; a ping
  there should uncover the step), once per estimate (search, step,
  ping: a new ping re-arms it), **only for searches with more than one
  step** (user: "should only trigger for multi-step prospecting");
  **found** = the relay's completed count of the same search goes up
  (every step, including reaching the total; uses the raw row, since
  `Model::prospecting` hides a finished search), never at the first
  sight of a search (app start). Not both in one update. Whether the
  relay deletes the row instead of counting up on the last step is
  unverified (then the last one would be silent).

**Prospecting window** (`src/prospect_window.rs`, user request: "show
the distance and direction in a separate new floating window", plus "a
top-down minimap with the direction [I'm facing] and area overlay where
it could be"). One per character, 220px, always on top / no focus /
movable like the floating window; position saved per character
(`prospect_origin`). **Opens by itself** while the character is
prospecting (`Model::prospecting`: steps left, pinged in the last 15
min, online; unlike the floating window's row it doesn't care about
gathering in between) and closes when that ends (`prospect_window::sync`,
on the 1s tick). ✕ hides it for the rest of that search
(`AppState::prospect_dismissed`, by trail id). Setting: main window
*Prospecting* page, *Enabled* (`prospect_window`, default **off**, user
request, like every prospecting helper). Content: search
name (character name first when several are tracked), "step 1/11", the
distance + direction big ("21 SW"), the estimate's coordinates (or "Ping
to locate"), and the map:
- **North up, centered on the player**, zoomed to fit **the estimate
  and its find radius only** (`view_radius`, 15% margin, at least 15
  tiles around), so it zooms in steadily while walking there; the band,
  the ping and the route may go past the edge. (User report: it "doesn't
  consistently zoom in when nearing the area": the band's far corners,
  the ping and the last step found were fitted too, and they stay
  behind the player.) Without an estimate: the ping and the **last step
  found** (the route so far). Scale bar in game units, "N" at the top.
- **Area** (`Prospect::area`): the band `distance ± 5` tiles from the
  ping (`DISTANCE_SLACK`, from the live check) within the pointer's angle
  range (single-angle searches ±0.1 rad), purple; the ping as a ring.
- **Green once found** (user request: "turn green when you have found
  it"): band, estimate, find radius and dashed line turn **green**
  instead of purple once the prize has been found
  (`Prospect::prize_found`: completed ≥ total − 1), not while searching
  for the last step (an earlier version did, and the user corrected
  it). The total counts the prize as a step: seen live on Argent Ore,
  finding step 12 of 13 uncovered the prize (its
  `crumb_trail_contribution_lock_state` row came in the same second)
  and it was mined at 12 / 13. Same on the minimap overlay
  (`floating::prospect_map_rgb`). The floating windows' prospecting bar
  stays purple (not asked for).
- **Estimate**: purple dot with the 11-tile find radius
  (`FIND_RADIUS`, catalog `bread_crumb_radius` 10–12) and a dashed line
  from the player.
- **Steps found** so far (relay `crumb_trail_exposed_state`): gray dots
  and trail.
- **Player arrow** = the direction **moved last**
  (`prospecting::Heading`: position changes of ≥ 0.75 tiles; kept while
  standing). The relay has **no facing or camera direction** (checked
  every table's columns: `mobile_entity_state` only has location,
  destination, `is_walking`), so this is the closest; a dot until the
  player moves. North up by default (the heading is only known after
  walking, and the game's camera can rotate).
- **Turning map** (user request: "make the map turn with your character
  with a solid arrow pointing up"; setting `prospect_map_turns`, default
  off): the world is rotated so the heading points up
  (`screen_offset`, tested), the player is a solid triangle pointing up,
  and a bold "N" sits on the map's edge where north is. North up (with
  the normal arrow / dot) until a heading is known. Switched with the
  "north up" / "turns" label in the map's top-right corner or the main
  window checkbox.

- **Search timer** (user request: "start counting from start to the
  last step. The moment, say, argent ore spawns the timer should stop",
  then "show average time, worst time and best time. also add a button
  to clear time"; setting `prospect_timer`, main window *Prospecting* page
  *Measure step timing*,
  default off): a "Time 12:34" row under the distance, running from the
  search's start, **stopped (green) when the prize is found**
  (`Prospect::prize_found`), with "avg · best · worst (count)" of that
  **kind** of search's finished times (by catalog name: Argent Ore
  searches aren't averaged with Hexite ones) and a **Clear** button that
  forgets that kind's times. **Steps per hour** (user request: "only
  track time when actively prospecting, do not track the gathering
  step"): this search's pace next to its time ("· 48 steps/h", frozen
  once stopped) and "52 steps/h over finished searches" (steps found ÷
  search time, `prospecting::steps_per_hour`); only the search's time
  counts, never mining the prize or the time between searches.
  Abandoned searches and pauses mid-search: not detected (a pause counts
  as search time; an abandoned search isn't recorded).
  `prospecting::Stopwatch` (tested): the relay
  has no start time (`prospect_start_event` is an event table, websocket
  v2 only), so the start is the earliest ping seen at 0 steps found (the
  row appears with 0 completed when a search starts); a search first seen
  later (app started mid-search) shows "–" and isn't recorded. Finished
  times are saved with their steps (`prospect_times`, last 100 per kind,
  `AppState::flush`) only while the setting is on.

**Arrow overlay: removed** (user: "now that the minimap overlay works
so well I don't think the arrow is needed anymore"). It was a
transparent, click-through big arrow placed over the character (X / Y
offset from the screen's middle, Move / Lock), pointing to the estimate
relative to the walking direction (first north-up with a "Calibrate"
button), green within the find radius, a ring when on top, the
distance under it. Its settings (`prospect_arrow`, `arrow_offset`) are
ignored if still in `settings.json`.

**Minimap overlay** (`src/minimap_window.rs`, `src/core/minimap.rs`;
user request: "render the destination area on the minimap
(clickthrough like the arrow)", the arrow overlay since removed; it
also draws the slayer window's mobs and dens, see Slayer). The game's minimap (top right) is a
circle centered on the player; it turns with the camera unless locked
**north up** in the game, which the user does, so the overlay assumes it
(the relay has no camera rotation). One transparent, click-through
window over that circle, for the first character that's prospecting
(setting `minimap_overlay`, default **off**; main window *Minimap overlay*):
the band (clipped to the circle, `minimap::clip_to_circle`), the find
radius ring and the estimate's dot, a dashed line from the player, and
a purple **pointer on the rim** when the estimate is off the minimap.
**Not the steps found** (user request: "not all inbetween steps"): it
used to draw them as gray dots. The prospecting window's map still
shows them. (The last 5 searches' **start points** were marked here for
a while, user request, then removed: "I don't think it's needed".)
- **Placement** (user: "positioning it via the prospecting menu would
  be fine"): the prospecting window's *Minimap overlay* row (label line,
  buttons wrapping under it, like the *Arrow* row: on one line they were
  clipped in the 220 px window; the arrow had a row there too): **Move** (a circle
  outline + center cross to line up with the player icon; drag it) /
  **Lock**, **− / +** (radius, 2 px). Saved as `minimap_center` (offset
  from the main display's top-right corner) and `minimap_radius`.
  Default from the user's screenshot (2000×1334: center 205 px from the
  right, 207 from the top, radius 147), scaled by screen height. Main
  display only.
- **Scale** (pixels per small tile) depends on the minimap's zoom
  (buttons **or scroll**, which the app can't see; detecting the + / −
  buttons was dropped for that, user: recalibrating after zooming is
  fine). **Calibrate** (user's flow): the overlay shows a circle on the
  minimap (55% out, a quarter turn further per try: **Other spot**,
  in case it isn't walkable; **Cancel**); the user clicks it, the click
  goes through to the game, which walks there; the app sees the press
  (`platform::pressed_mouse_location`, polled every 25 ms only while a
  marker waits, `main::watch_minimap_clicks`; within 16 px of the
  marker) and remembers where the player was; once they've stood still
  3 s (`ARRIVED_AFTER`; position updates come ~1/s while walking), scale
  = click distance (px) / distance walked (`minimap::progress` /
  `measure`, tested). Rejected (marker shown again, "Didn't match") when
  the walk went > 0.3 rad off the click's direction, was under 8 tiles,
  or didn't happen within 2 min. The relay's movement **destination is
  only the next step** (~3.3 tiles ahead, never more than 3.8 in ~100
  updates, checked live), so it can't show the clicked spot; the stop
  can. Saved as `minimap_scale`. Until calibrated the overlay only says
  "Calibrate in the prospecting window" and the row's label is orange.
- **No window shadow** (user request): macOS `setHasShadow(false)`;
  Windows 11 gives every top-level window a DWM shadow, rounded corners
  and a border, which showed as a dark square around the transparent
  overlay, so `platform::no_shadow` turns off DWM non-client rendering,
  rounding and the border color (`set_click_through` calls it, at open
  and on Move / Lock). Not seen on screen yet.
- macOS / Windows only for the click (Linux has no global mouse query,
  so calibration doesn't work there). Not seen on screen yet.
- Not seen on screen yet (only built and unit-tested). Turns green
  once the prize is found, like the prospecting window's map.

## Slayer

User request: "a feature for tracking mobs and their dens" under a
*Slayer* tab with a "Slayer window" toggle; the window shows the
picked mobs / dens (each mob its own color), they're tracked on the
minimap overlay (dots for mobs in range, triangles for dens, "the
direction on the edge of the minimap like a partial border" when out
of range), it has the minimap calibration like the prospecting window,
and it shows how far the nearest mob of each kind is and its region /
biome. Settings: a category per mob type with a toggle per variant;
dungeon variants excluded. Follow-ups: "a den is a type of resource on
the map" (res 2145270439); "show the rough distance on the minimap
semi-border, also only show the indicators if its in the same region.
Max-range should be configurable in settings"; "write in small text
what mob it is on the minimap (if its in range)"; "under the distance
number on the minimap semi-border also add the mob name, additionally
add a font size option". `src/core/slayer.rs`
(tested), `src/slayer_window.rs`, `src/net/relay/slayer.rs` (tested).

- **Kinds** (`slayer::MOBS`, hardcoded like the skills; listed from
  the relay 2026-12-10): `enemy_desc` tag "Monster" with an
  `enemy_ai_params_desc` spawn in a real biome. Jakyl (Normal, Alpha,
  King), Umbura (Normal, Alpha, King), Crab (Desert, Frost), Terratoad
  (Normal, Swamp), Hive (Drone, Soldier, Queen), Skitch, Araknir
  (Small: also a T7 dungeon add, but it spawns in Volcanic Crag too).
  Family = the name's last word, except the hive. **Dungeon variants**
  only spawn in biome 0 ("Dev", the dungeon spawn tables): Subterranean
  Jakyl / Skitch / Jakyl Protector, Enraged Alpha Jakyl, Cave Skitch,
  Giant (Hexite) Skitch, Massive Araknir, Araknir Nest, Starseeker /
  Immortal mobs, Feral Sentinel; left out. Huntable animals aren't
  listed (not asked for; they'd be more entries in `MOBS`). Each kind
  has its own color (`MobKind::color`, all different, none the
  prospecting purple).
- **Dens** are **resources on the map** (user correction: the first
  version called herd homes dens). `resource_desc` 2145270439 **Jakyl
  Den** (2,000 health, respawns after 12h; `enemy_params_id` →
  `enemy_ai_params_desc` 121645569 = Jakyl, biome 0) is the **only**
  one on the map: 9–97 per region in all 9 regions (checked
  2026-12-10). The catalog's other den-like resources have no rows
  anywhere (Enraged Drone Nest, the taming quest's puppy dens, the
  Araknir spawners) or no enemies (Lusul Burrow, one in region 18). So
  only the normal Jakyl has dens (`MobKind::den`, `slayer::JAKYL_DEN`);
  a new den resource would be another `den` in `MOBS`. Every Jakyl Den
  has a Jakyl herd on exactly its spot (region 14: 84 of 1,870 Jakyl
  herds; the rest are wild biome spawns).
- **Herds** are where mobs live (`enemy_mob_monitor_state`, below);
  a herd stands in for its mobs when their positions aren't looked up.
  Not drawn and not called dens.
- **Settings** (main window *Slayer* page): *Slayer window* (default
  **off**, `slayer_window`), **Max range** (user request: how far the
  minimap's rim arcs point; 100 / 250 / **500** (default) / 1,000 game
  units or **Region**; `slayer::RANGES`, saved as `slayer_range`,
  Region = `u32::MAX`; game units (small tiles / 3) because that's what
  the window's distances and the arcs' labels show; a region is ~1,500
  across), **Text size** (user request: the minimap labels; 8 / **9**
  (default) / 10 / 12 / 14 px for the names, the arcs' distances one
  larger; `slayer::TEXT_SIZES`, saved as `slayer_text_size`), then a
  group per family with a card per variant
  (`MainWindow::slayer_card`): **click = track its mobs**, the
  **triangle** in the corner = **track its dens** (user: "selected mob
  and/or den"; only on the Jakyl card); green outline while either is
  on. Saved as `slayer_targets` (`[{enemy_type, mobs, dens}]`; a kind
  with both off is dropped; a saved den pick of a kind without dens is
  ignored, `Settings::slayer_picks`).
- **Which character**: one window and one set of lookups, for
  `AppState::slayer_character` (the first tracked character that's
  online, unknown counting as online; else the first).
  `AppState::sync_slayer` sends `Command::Slayer { user, picked }`
  (`slayer::Picked`: the kinds whose mobs / dens are picked) when that
  or the picks change; the manager hands each character's hub its picks
  (empty for the others) through a `watch`, and the hub passes them on
  to its region feeds with the player's position (`Interest`, rounded
  to 25 tiles so walking doesn't re-send it constantly; the last
  overworld spot while inside). The hub adds the player's region
  (`SlayerData::region`: the region with their rows).
- **Data** (all **lookups**, only while the window is on with kinds
  picked, so nothing is subscribed otherwise; `Feed::slayer_lookups`):
  - **dens**: `resource_state WHERE resource_id = 2145270439` and
    `location_state` joined to it (`SELECT l.* FROM location_state l
    JOIN resource_state r ON l.entity_id = r.entity_id WHERE
    r.resource_id = …`, accepted; ~90 rows per region), when Jakyl mobs
    or dens are picked (mobs: to skip the den's own herd for the biome).
    `Feed::gather_lookups` reads the gather target's `resource_state`
    row by id since these add other rows.
  - only with **mobs** picked (dens alone skip all of this, ~1.7 MB a
    region less): `enemy_mob_monitor_state` = [entity_id (the enemy's;
    same ids as `enemy_state`), enemy_type (sum), herd_entity_id,
    herd_location {x, z, dimension} (small tiles)]: **one row per live
    enemy** with its herd's home. Mobs stay near it (region 14: 99% of
    10,811 within 57 tiles, max 97). A herd with no mob alive has no row
    (4,643 of 10,810 herds were empty). Subscribed **whole** (~10,800
    rows / 1.7 MB per region at first, then ~0.7 changes a second;
    enemies moving don't change it) in every mirrored region and
    filtered here: subscriptions can't filter on a sum column ("cannot
    be parsed as type …"), and joining it to `herd_state` (whose
    `enemy_ai_params_desc_id` could filter) is refused ("Subscriptions
    require indexes on join columns": the monitor's herd column has no
    index). (An `OR` of params ids on that join was accepted, but
    delivered far fewer updates than expected, so it isn't trusted.)
  - live positions: `mobile_entity_state WHERE entity_id = …` for the
    picked mobs whose herd is within 250 tiles (`LIVE_RADIUS`) of the
    player, nearest herds first, at most 60 per region (`LIVE_MOBS`).
    These add enemies' rows to that table; readers of the player's own
    row read it by id already, and the dungeon room lookups filter by
    the room's dimension.
  - biome: the nearest herd per kind and region (not a den's own herd:
    its spawn's biome is 0) gets `herd_state WHERE entity_id = …` (→
    `enemy_ai_params_desc_id`), with the whole `enemy_ai_params_desc`
    (141 rows; biome column a sum, 0 = "Dev") and `biome_desc` (19 rows;
    its `biome_type` key comes as a **plain number**, not a sum, checked
    live). The catalog also gives the biomes each kind spawns in ("lives
    in …").
  A feed sends (`RegionData::slayer`) every den of the kinds with dens
  picked, the herds within 400 tiles (`HERD_RADIUS`) plus the nearest
  per kind, the live mobs looked up, and the spawn biomes; the hub
  merges regions (`NetEvent::Slayer`, on change) into `Model::slayer`.
  Checked live in region 14: 84 dens with locations; (Jakyl mobs,
  before dens were resources) 35 herds, 23 live mobs, biomes named.
- **Window** (`src/slayer_window.rs`, 240px, always on top / no focus /
  movable like the other overlays; position `slayer_origin`, default top
  right under the game's minimap): title ("Slayer · <name>" with several
  characters), ✕ = setting off. A row per picked kind (catalog order):
  its marks (dot = mobs, triangle = dens, in its color), name, and the
  **nearest** one's distance + direction in the game's units like the
  prospecting window ("120 NE", "here";
  `prospecting::distance_and_direction`), "~" when it's a herd standing
  in for mobs not looked up. Nearest = the nearest **mob** while mobs are
  tracked (user: "how far the nearest mob of that type is"; live
  position, else its herd), the nearest den when only dens are
  (`SlayerData::nearest`), in **any** region (not limited like the
  minimap). Under it: "Region 14 · Pine Woods · 3 on minimap" (the
  region's looked-up biome when the mob's own herd has none; a den
  shows no biome), or "None alive · lives in Desert Wasteland", "None
  found yet", "Position unknown (inside, or offline)". Then the
  **minimap overlay controls** (Move / Lock, − / +, Calibrate), the
  prospecting window's (`prospect_window::minimap_controls`), once
  something is picked.
- **Minimap overlay** (see Prospecting, Minimap overlay): opens for the
  prospecting character (its setting on) or else the slayer character
  (window on, kinds picked), and draws the slayer layer when it's the
  slayer character's and they're outside (inside a building / dungeon
  the game's minimap shows the interior), **only what's in the
  player's region** (unknown region: all): **dens as triangles** and
  **live mobs as dots** in the kind's color (dark edge), each with the
  **kind's name** in small text under it (the text size setting,
  kind's color on a dark pill; one name per kind within 30 px, so a
  herd isn't a pile of names), and for a kind with nothing on the minimap a **piece of the
  rim** (~22°, 4 px) in its color toward its nearest within the **max
  range** (`SlayerData::overlay`, `minimap::rim_arc`), each further arc
  one lane further in so arcs in the same direction don't hide each
  other, with its **rough distance** and the **kind's name** under it
  just inside it (game units: tens under 100, fifties under 1,000, then
  "1.2k"; `slayer::rough_distance`; one pill, pulled in from the rim by
  its estimated size along the arc's direction,
  `minimap::label_center`, so it doesn't cover the arc at any angle). Herds standing in for mobs that aren't
  looked up aren't drawn (only pointed to). The texts are elements over
  the canvas, not painted.
- No notification or sound (not asked for). Not seen on screen yet
  (built, unit-tested, the relay part checked live).

## Traderunning

User request ("the game has updated and they added a new thing called
traderunning for merchanting"; BitCraft 1.1 "Midwinter", Merchanting
part 1, 2026-12-10), then "contract tracker + arrow + minimap direction
indicator (like slayer)", "activate automatically when there is a
shipment in the player's inventory, make this optional".
`src/core/traderun.rs` (tested), `src/net/relay/traderun.rs` (tested),
`src/traderun_window.rs`.

- **How it works** (found in the live catalog; the public server repo,
  last pushed 2026-12-04, predates it; no new tables, it reuses
  resources, cargo and buffs): every biome has "Rumbagh's <biome>
  Storehouse" buildings (`building_desc` 1874551001–012, invisible,
  ~9 per region: 4 Safe Meadows, one each of Calm Forest, Breezy,
  Rocky Garden, Pine Woods and one higher biome; region 13 has 3). Each
  spawns two **resources** (`building_spawn_desc`): a **Collect** node
  ("<biome> Storehouse": extract → that biome's **shipment**, cargo
  1874511001–012, plus a **contract buff** 1874541001–012, 3h,
  `online_timestamp` false so it runs offline) and a **Dropoff** node
  ("<X> Dropoff", taking X's shipment; its "Deliver" recipe needs X's
  contract buff and pays Hex Coins + Merchanting XP (skill 19), 1% a
  runner's medallion). A biome's shipment always goes to one fixed
  biome; the routes are closed loops (`traderun::ROUTES`, with level,
  coins, XP): Safe Meadows ↔ Calm Forest (lvl 1, 44 coins), Breezy →
  Rocky Garden → Pine Woods → Breezy (20), Swamp ↔ Autumn Forest (30),
  Misty Tundra ↔ Sapwoods (40), Desert → Snowy Peaks → Jungle → Desert
  (60, ~7k coins). The high loops cross regions. Shipments can't go in
  buildings or deployables. The catalog also has nodes for Ocean,
  Uncharted Ocean, Volcanic Crag, Tropical Canopy, Cave, Deserted Beach
  with no buildings yet (part 2 is planned for 1.3).
- **Data**: the carried shipment = cargo in the character's
  `inventory_state` (fixed query `WHERE owner_entity_id`; pockets' item
  stacks with item_type 1 = cargo; the rows are in the player's region,
  the hub takes that region's, `RelayPlayer::shipments`); the contract's
  end = its buff's start + duration (`active_buff_state`, already read
  for food); every Dropoff node (fixed: `resource_state WHERE
  resource_id = … OR …` plus one `location_state` join per node type: an
  OR inside the join took the relay 5s, one each < 1 ms;
  `NetEvent::Dropoffs`, all regions merged). Checked live: accepted in a
  `SubscribeMulti`, 9 nodes with locations in region 14. **Unverified**:
  a shipment seen in a real run; whether delivering removes the
  contract buff (the tracker follows the carried shipment, so it
  doesn't matter).
- **Contract tracker** (`traderun_window`, per character, 230px, always
  on top / no focus / movable like the other overlays, position
  `traderun_origin`): **opens by itself while the character carries a
  shipment** (online; setting `traderun_window`, default **on**), closes
  once it's delivered; ✕ hides it for the rest of that contract
  (`AppState::traderun_dismissed`, by contract buff + end). Shows the
  route ("Swamp → Autumn Forest"), a **north-up arrow** (amber,
  `TRADERUN_RGB`; north up like the game's locked minimap) and the
  distance + direction to the **nearest drop-off that takes the
  shipment, in any region** ("1240 NE", "Here"; from the last overworld
  position), its region and coordinates, the **contract's time left** as
  a bar (green, orange in the last 10 min, red "Contract expired"), what
  delivering pays, "+N more shipments", and the minimap overlay
  controls.
- **Minimap overlay** (see Prospecting, Minimap overlay): opens for the
  prospecting character, else the first carrying a shipment (setting
  `traderun_minimap`, default **on**), else the slayer character. Draws
  the drop-off as an **amber square** with "Drop-off" under it when it's
  on the minimap, else an **amber rim arc** toward it (one lane in from
  the slayer arcs) with its rough distance and the destination biome. No
  max range or region limit (it's where the shipment goes). Outside
  only. Not seen on screen yet.
- **Route to the drop-off** (user request: "detect the terrain and
  create an optimal path … you walk much faster on roads, you are much
  slower in water but there are river platforms … only the goat and
  cervus can go through water, the horse/bird cannot … warn you if you
  cannot avoid crossing the river … otherwise tell you if it requires
  swimming … a toggle between the fastest route or the route with the
  least clicks, or a balanced mode"; then "the terrain can likely be
  cached for a day or so, make a 'clear terrain cache'").
  `src/core/route.rs` (tested), `src/net/terrain.rs`,
  `src/terrain_cache.rs` (tested), `src/route_planner.rs`.
  - **Rules** are the game server's (BitCraftPublic `player_move.rs`,
    `deployable_move.rs`, `terrain_cell.rs`): terrain is per **large
    tile** (3 small tiles; `terrain_chunk_state`, 32 × 32 cells per
    chunk, chunk index = z × 1000 + x + 1 in large offset coordinates,
    checked live): elevation, water level, water body type. Depth =
    water − elevation; at **depth 5** (`PLAYER_MIN_SWIM_DEPTH`) a player
    swims and a mount moves at its water speed, below that it's ground.
    A mount may only be where the depth is within its
    `pathfinding_desc` min / max and steps at most its climb limits
    (both tiles wet: `max_swim_height_delta`); on foot at most 6. Live
    catalog: **Equous I–III, Bird, Goat (I), Ox: max depth 4** (no deep
    water); **Cervus I–II, Goat II–IV: amphibious**, half speed in
    water. (The user said "the goat": Goat (I) can't swim in the
    catalog, so it warns too.) Paving = +35% (every road type), mounted
    too. River platforms (8 building types, `net::terrain::PLATFORMS`)
    make their large tile walkable at the water's surface.
  - **Speeds**: mounts from `deployable_desc.speed` per surface (world
    units / s ÷ 5.77 per small tile; checked: Equous 27 → 4.7 tiles/s,
    live mounted median 4.5). On foot the speeds are private:
    **3 tiles/s** ground (live walking median 3.1, roads mixed in),
    **1.5 swimming (a guess)**.
  - **Mount**: `mounting_state WHERE entity_id = <player>` (fixed), then
    lookups `deployable_state_v2` → `deployable_desc` →
    `pathfinding_desc` (all checked accepted live;
    `Feed::mount`, `RelayPlayer::mount`). Slot 0 only (the driver).
  - **Planning** (`route::plan`): A* by time over large tiles within
    48 large tiles (`CORRIDOR`) of the straight line, up to 2,000 small
    tiles ahead (`PLAN_RANGE`; further: planned part way, "first part",
    again when 400 tiles from its end). Then cut into straight **legs**
    (one click each, at most the calibrated minimap's radius, else 90
    small tiles): fewest `time + click cost × legs`, the mode's click
    cost **Fastest 0.5s, Balanced 6s, Fewest clicks 600s**. A mount that
    can't get through: planned again allowing the water at a high cost
    → the warning with the tiles it can't avoid (a leg may not cross
    more of it than the path does, +2). Re-planned when the player is
    25 tiles off the route, or the drop-off, mount, mode or click reach
    changes (`route_planner::sync`, 1s tick, background thread). Live
    (region 14, 700 tiles): 51 chunks in 10s, plans in 0.03s; a horse
    there hit a river it couldn't avoid (15 tiles).
  - **Not modeled**: obstacles (`footprint_tile_state`: trees, rocks,
    buildings, ~350 KB a chunk; the game's click-to-move walks around
    them), the game's own pathing between clicks, sprinting, wind.
  - **Terrain download** (`net::terrain::fetch`, `Command::FetchTerrain`):
    its own short connection per region (player's region first, then
    every mirrored one until each chunk is found): terrain by an OR of
    40 chunk ids, paved tiles (`location_state` joined to
    `paved_tile_state`, OR of 20 chunks), the region's platforms (one
    location join per type). Not a subscription.
  - **Cache** (`terrain_cache::TerrainCache`,
    `<config dir>/bitcraft-tracker/terrain_cache.json`): chunks and
    platforms for **24 hours** (`MAX_AGE`), written on a thread; chunks
    no region had are asked again after an hour. **Clear terrain
    cache** on the *Traderun* page (with the cached chunk count) drops
    it and the routes.
  - **Shown**: in the contract tracker (outside, drop-off known): "On
    Equous (I)" / "On foot", the mode toggle (Fastest / Balanced / Fewest
    clicks), "≈ 4m 55s · 13 clicks · 20% road", "Next click: 85 NE",
    then "Swims ~36 tiles of water" (blue) / "No swimming" / "⚠ Equous
    (I) can't cross: ~15 tiles of deep water, no way around nearby"
    (red); "Loading terrain…", "Planning the route…", "No route found".
    On the minimap overlay: the route as an amber line from the player
    through the click points (dots), a ring at the next click.
  - Settings (*Traderun* page, *Route*): *Plan a route to the drop-off*
    (`traderun_route`, default on), *Optimize for* (`traderun_route_mode`:
    `fastest` / `balanced` (default) / `fewest_clicks`, also switched in
    the tracker). Live check: `cargo test --release live_route --
    --ignored --nocapture`. Not seen on screen yet.
- **Alerts** (`traderun::ContractCue`, tested; setting
  `traderun_alerts`, default on, `AlertKind::Traderun`): "Contract
  ending — Swamp shipment: 10m left to deliver it at Autumn Forest" at
  10 minutes left (`WARN_BEFORE`), "Contract expired" when it runs out,
  once each per contract, while the shipment is carried. A contract
  first seen already inside the 10 minutes doesn't warn. No sound.
- **Sounds** (user requests, main window *Traderun* page, both off by
  default, muted per character like the others):
  **very close to the drop-off** ("an optional alert when you are very
  close to the drop-off"; `traderun::NearCue`, tested): within 30 small
  tiles (10 in the game's units, `NEAR_DROPOFF`) of the nearest drop-off
  taking the carried shipment, once per approach; re-armed past 60
  tiles or with a new shipment; not at the first sight (app start next
  to it). **Stopped walking** ("an optional sound alert when you stop
  walking when doing a delivery"; `traderun::StopCue`, tested): no
  position change for 3s (`STOPPED_AFTER`) after walking with a
  shipment, **1.5s while the game isn't in front** (user request: "can
  stopped walking be instant if the game is not focused";
  `STOPPED_AFTER_AWAY`: the next ~1/s position update missing; any
  lower and a late update would sound mid-walk; this app in front
  counts as not the game; `Model::game_away`, set by
  `main::watch_game_focus` from `platform::front_app`), once per stop; not within 15 tiles of the drop-off
  (`AT_DROPOFF`: that's delivering). Sounds: a bright bell up to the
  octave (near), a soft two-note "hey?" up, twice (stopped).

## Dungeon runs

User request: "a type of dungeon tracker with a separate toggle that
tracks when dungeons are being done and how big the group is", tiers
selectable; "get alerted when a big group is doing a T3 or T7 dungeon
… so I can join". `core::dungeons::{runs, DungeonRuns}` (tested),
`AppState::alert_dungeon_runs` / `dungeon_runs`.

- **A run** = a dungeon that's open (not cleared, not collapsed) with
  players inside (`Dungeon::run_players`, from
  `interior_player_count_state`, already in the nearby dungeons data).
  Every mirrored region, no range: joining means traveling anyway.
- **Settings** (main window *Dungeons* page, *Dungeon runs* group, its
  own switch, default **off**): **tiers** to track (checkboxes: every
  tier seen plus the tracked ones; default **T3, T7**, the user's
  example; unknown tier never tracked), the **group size** that alerts
  ("Alert when − 10 + or more players are inside", default **10**,
  1–99) and its **Sound** on the same line (default off, like the
  others). Independent of the nearby dungeons range and tier filter.
- **List** (same group, while on): the runs in the tracked tiers,
  biggest group first: name, "42 players" (green once at the alert
  size), "T7 · Region 17 · 3,200 tiles" (distance from the first
  loaded character's last overworld position). Not in the popup or
  floating windows (not asked for).
- **Alert**: notification "Dungeon run — 42 players in Araknir Den
  (T7) · Region 17 · 3,200 tiles away" + the rally sound, **once per
  run** when its group reaches the size. The run ends when the dungeon
  empties, is cleared or collapses; the next run alerts again. Dipping
  under the size and back isn't a new run. A group already that big
  when first seen (app start, switch turned on) alerts too: the point
  is joining it. Run by `AppState`, not per character: every
  character follows every region, so the data is the same; it reads
  the first character that's done loading, has no character name in
  the title and plays the sound unless **every** character is muted.
  Also while the characters are offline (it's about logging in to
  join).
- **Unverified**: how `interior_player_count_state` counts (offline
  players? spectators at the entrance?). Probed 2026-12-08 ~11:40 CET
  in regions 9, 14 and 17: every dungeon at 0, and no offline
  player's position was in any dungeon room, so no run could be
  compared. Its rows are per dungeon network, updated live.

## DPS meter

User request ("a dps meter window like WoW addons often have", for the
Starseeker Armory (T3) boss, whose loot is weighted by contribution).
`src/core/combat.rs` (tested), `src/dps_window.rs`.

- **What the relay has**: `contribution_state` (public) = [entity_id,
  player_entity_id, enemy_entity_id, contribution f32], one row per
  player per enemy, a **running total in ‰ of the enemy's max health**
  (checked live: every killed enemy's rows added up to exactly 1000.0;
  e.g. 546.15 + 453.85), updated on every hit, **deleted when the enemy
  dies**. So damage = contribution × `enemy_desc.max_health` / 1000
  (`enemy_scaling_desc` only adds armor etc. per player count, not
  health). No per-hit timestamps or damage per hit for other players
  (`attack_outcome_state` = the entity's own last hit; `attack_event` /
  `attack_impact_event` are event tables, websocket v2 only), so DPS uses
  the time updates arrive.
- **Other contribution data** (not used): `contribution_loot_desc` =
  [id, enemy_type_id, item_list_id, minimum_contribution, weighted]:
  loot thresholds in the same ‰ (Feral Sentinel: 0 / 90 / 130 / 170;
  Araknir Nest: 0 / 20 / 30 / 40; Giant Skitch: 25 / 100 / 250 / 400;
  distracted animals 30 / 200) or `weighted` (dungeon bosses: Starseeker
  Captain 61, Skirmisher 60, Subterranean Jakyl / Skitch / Protector 33–35:
  minimum 0, loot weighted by contribution). `threat_state` = [entity_id,
  owner (enemy), target (player), threat] (aggro). `enemy_state` status
  (idle / fighting / retreating …), `health_state` for the enemy's health.
- **Groups** (`DpsMeter`, user request: "all damage done to a starseeker
  skirmisher would count as a sum for that room instead of individual
  entity"): inside a dungeon room, enemies of the same type
  (`enemy_desc.enemy_type`) are one group, keyed room (dimension) + type
  (`combat::group_key`); outside a room every enemy is its own (else the
  overworld would sum every deer ever hit). A group keeps its dead
  enemies' damage; a new enemy of the type in the room joins it again.
  Room groups are forgotten once the player is in another room and they
  aren't shown. Damage per player = Σ over the group's enemies of
  contribution × that enemy's max health / 1000; share = of everyone's
  damage to the group.
- **Which group shows**: the player's own fight (hit a live enemy of it)
  over others', then the biggest max health (the boss over its adds); a
  running group is only replaced by a higher one. When its last live
  enemy goes, it's "Defeated" ("All 3 defeated"); kept until a fight of
  the player's starts, or 30s for others' fights (`ENDED_HOLD`).
- **Time**: only stretches with a live enemy count (gaps between pulls
  of a group don't lower its DPS); a stretch ends at its last hit, a
  fresh one starts one hit before the first row. DPS = damage / that time
  (WoW's "effective" DPS: everyone over the same time, so DPS order =
  damage order). An enemy first seen with > 30‰ done = **joined late**:
  only its contribution after first sight counts (shown as a note).
- **Pulled by / first hit** (user request: "I want to know who aggroed
  it"): `threat_state` = [entity_id, owner_entity_id (the enemy),
  target_entity_id (the player), threat] is the enemy's aggro list (rows
  owned by players, target = enemy, threat 0, also exist; not used; the
  threat values feed the cast bar's threat bar). Row
  ids of `threat_state` and `contribution_state` **only go up** (checked
  live: 245 and 88 new rows, none out of order), so the enemy's lowest
  threat row = who it aggroed on first, its lowest contribution row = who
  damaged it first, also when the meter joins mid-fight. Seen live: an
  enemy aggroed a player with threat 0 (walked into range), attacked them
  twice (`attack_timer` = queued attacks, attacker → defender; gone once
  fired; shown as Windups), and another player hit it first 5.7s later.
  Lookup per enemy `threat_state WHERE owner_entity_id = …` (+ names of
  those players). Kept per enemy as the lowest ids seen
  (`Segment::pull`), so a puller who dies and leaves the list stays;
  the oldest row still there may be wrong if the meter only saw it after
  the puller's row was gone (unverified whether death removes it). A
  group shows its first enemy's (lowest enemy id). Window line: "Pulled
  by A · first hit B" / "Pulled and first hit by A" / "First pull by …".
- **Final room signal** (user request: "whether everyone in the dungeon
  is present in the last room (and percent of people there)"): a line
  under the header, "Boss room 12 / 15 · 80%" (orange) or "Everyone's in
  the boss room (15)" (green), "(not you)" when the player isn't; shown
  in multi-room dungeons, also before a fight. `Feed::presence` (part of
  `Feed::dungeon_room`, computed once per update), lookups
  while in a combat dimension: `dimension_description_state` = [entity_id,
  dimension_network_entity_id, collapse_timestamp, interior_instance_id,
  4 size / position columns, dimension_id (8), dimension_type (9;
  4 = dungeon)] by the room's dimension id → its dungeon (network id =
  `dungeon_state.entity_id`), then by network → its rooms (the Armory in
  region 9: 7 rooms, 379 = entrance, 385 = boss). **Final room** = where
  the dungeon's `interior_collapse_trigger_state` = [entity_id,
  dimension_network_entity_id] entities are (`location_state` join;
  checked live: the Armory's 174 all in 385, the Feral Sentinel's room;
  a 2-room dungeon's 118 all in its second room). **Players** per room:
  `mobile_entity_state JOIN player_state … WHERE dimension = <room> AND
  player_state.signed_in = true` (online only; offline players' rows stay
  where they logged out). Total = online players in all the dungeon's
  rooms, entrance included. `interior_player_count_state` (per dungeon)
  isn't used: unclear whether it counts offline players. `Feed::position`
  / `record_position` / `signed_in` read the player's own row by id
  since these lookups add other players' rows.
- **Mobs alive in the room** (user request: "percent of mobs still alive
  in current room"): labeled **Room**, "7 / 19 alive · 63% cleared"
  with a bar of the cleared part, green "Cleared (19)" at 0 alive. The
  percent counts **up to 100% cleared** (user request; it first counted
  down from 100% alive; `RoomMobs::percent_cleared`). `Feed::room_mobs`,
  any dungeon room.
  Alive = enemies in the player's room now (`enemy_state` and
  `mobile_entity_state` joined on each other, WHERE dimension = room; dead
  enemies' rows are deleted). Total = the room type's spawn catalog:
  `dimension_description_state.interior_instance_id` (column 3) →
  `interior_spawn_desc WHERE interior_instance_id = …` (enemy spawns =
  spawn_type 5, one per herd; column 13 = the herd's
  `enemy_ai_params_desc` id: the relay labels that column
  `traveler_ruin_entity_id`, its schema is a version off) →
  `enemy_ai_params_desc.avg_herd_size` (column 3; var_herd_size is 0 in
  dungeons), summed. Checked live: Armory room 382 = 2 × 5 Skitch + 3 × 3
  Jakyl = 19 = the live count; the boss room = 1 Feral Sentinel; room 380
  = 5 + 4 × 3 + 1 mini boss. Enemy positions are told apart from
  players' by their `enemy_state` row (the final room count skips them).
- **Boss door** (user request: "for t7 when the entire first room is
  cleared show an indication if all (allow 5 players to be missing when
  in a group > 80) players are near the dungeon exit to the boss room"):
  a **Boss door** line under Room, only in the T7 dungeon (Araknir Den),
  in the room with the door to the boss room, once its mobs are all
  dead (Room = Cleared). "Everyone's at the door" / "Ready · 3 missing"
  (green) or "12 missing" (orange), gathered / total on the right, bar
  = gathered part (`dungeon_run::ExitGathering`, tested; only in dungeons whose
  `DungeonProfile::boss_door` is set). Gathered =
  online players within 12 small tiles (`EXIT_RADIUS`, a guess) of the
  exit portal, plus those already in the boss room; total = online
  players in the dungeon (same as the final room line). Ready when at
  most 0 are missing, or 5 when more than 80 are in the dungeon. The
  door: `portal_state` = [entity_id, target_building_entity_id,
  destination_x, destination_z, destination_dimension, enabled, …]
  leading to the final room (lookup), at its `location_state` (lookup,
  joined); checked live in region 17: room 436's door at 37, 1 leads to
  437 (the room's entrance is at 46, 69). Portal locations don't count
  as collapse triggers (`Feed::final_room`). Not seen in a real run
  yet; no sound or notification (not asked for).
- **Claim filter** (user request: "a toggle on the dps window itself to
  filter showing only people that are part of your own claim"): "All" /
  "Claim" in the meter's header, saved as `dps_claim_only`. Claim = any
  claim the character is a member of (fixed query, a self-join:
  `claim_member_state m2 JOIN claim_member_state m ON claim_entity_id
  WHERE m.player_entity_id = <player>`; rows live in the claim's region,
  merged by the hub, `NetEvent::ClaimMates`; the user's 2 claims in
  region 14: 92 members). Filtered rows are ranked among themselves (the
  character's row always shows); DPS and share stay of the whole fight;
  footer "Claim 1,234 DPS (40%) · group 3,000", "6 of 18".
- **Threat view** (user request: "a toggle on the dps meter to show
  threat instead"): "DPS" / "Threat" in the meter's header, saved as
  `dps_show_threat`. Threat replaces the player rows and footer with the
  aggro list of the same enemy as the cast bar's threat bar (the main
  live enemy the player is on, else the main one with any threat;
  `Segment::threat_rows`, tested): rank, name, threat, % of the top
  threat, bar = that share; the character's row in the threat bar
  colors, others blue. Same 15 rows / scroll / pinned own row; the claim
  filter applies (ranks among themselves). Footer "Threat", "N players".
  Everything above the rows (room lines, In Combat, windups, pull)
  stays.
- **Window**: header (enemy name, "×3" when the group has seen several,
  timer, DPS / Threat, All / Claim, ✕), the final room line, the **Room** line (mobs), the **Boss door**
  line (T7),
  the **In Combat** line (health bar of the fight's live enemies
  together, "2 alive" / "1 alive" on the right; labels user request,
  `dps_window::labeled`), the **Windup** rows (see below), the pull
  line, one bar
  row per player (rank, name, DPS, share of the damage %; bar = DPS / top
  DPS; own row green), **15 rows visible, the rest scrolls**, and the
  player's row pinned below when ranked past 15 (user request). Hover:
  damage + share. Footer: group DPS, player count.
  Always on top, no focus, movable, position saved per character
  (`dps_origin`).
- **Windups** (user request: "show boss attack windups in the dps
  window"): attacks the shown group's live enemies are winding up, under
  *In Combat*: "Web Throw → you" / "→ <player>" (nothing for self-casts
  like Defenseless), a purple bar filling over the windup and the time
  until it lands ("0.6s", "now"), soonest first, at most 3
  (`WINDUPS_SHOWN`). One empty row stays while the fight is on so the
  window (sized to its content) doesn't jump with every attack. Redrawn
  every frame while one shows (`request_animation_frame`). Data:
  `attack_timer` = [scheduled_id, scheduled_at (sum, 1 = Time; when it
  lands), attacker_entity_id, defender_entity_id, combat_action_id, …],
  inserted at the cast and deleted when it lands (seen live for Bite,
  0.7s windup: rows arrived 0.5–0.7s before landing, so the bar starts
  partly filled by the relay's delay). Lookup per enemy with contribution
  rows (`attack_timer WHERE attacker_entity_id = …`), per action
  `combat_action_desc WHERE id = …` (name 0, lead_in_time 7; pk is the
  name, so found by id), and the target's `player_username_state`. Mobs'
  basic attacks show too when their group is shown (not filtered, a
  boss's "auto" attacks like Captain's Cleave matter). Not seen in a
  real fight yet.
- **Cast bar** (`src/cast_window.rs`, user request: "make this combat
  bar a separate thin window I can pop under the boss name (toggle in
  settings)"): the windup bar alone in a thin (280×22) always-on-top,
  no-focus window the user drags under the boss's name in the game. The
  soonest windup of the meter's shown enemy ("Web Throw → you", "0.6s",
  purple fill over the windup; `dps_window::windup_text`, shared with the
  meter's rows); else the T7 boss's Defenseless countdown (see T7 boss
  weakness); idle: an empty bar with the enemy's name (or "Boss
  windups") so it can be found and moved. **In the T7 dungeon only
  Defenseless** (user request: "only care about the Defenceless active,
  ready status etc. Not the other abilities"): no windups there, the
  boss's or the adds', just the countdown / cast / active phases; idle
  "Defenseless" (e.g. in the first room). One window, for the first
  tracked character in a dungeon room; open while one is (`sync`, 1s
  tick), closed otherwise; works without the meter window open. Setting
  `cast_bar` (main window, *Dungeons* page, *DPS meter* group; default **on**, user request);
  position `cast_bar_origin` (default: top middle of the main display).
  Not seen on screen yet.
  **Threat bar** (user request: "add a small threat bar on the cast
  bar"): a 3px strip along the bar's bottom edge, the player's threat on
  the shown group's main live enemy (biggest max health, then first
  spawned) / the top threat on its aggro list (`Segment::threat`,
  `ThreatStanding`, tested), full while the player is on top. **Green**
  below 60%, then **yellow** at 60% fading to **red** at 100% (on top;
  `status::threat_rgb`, user request). Switch: *Show threat in cast
  bar* (`cast_bar_threat`, default on), under *Show cast bar*. Only while the player is on that
  enemy's `threat_state` list (the meter's lookup per enemy); also in
  the T7 dungeon. **Unverified**: how threat builds up (damage, decay,
  reset on death) and whether the enemy really attacks the top threat
  (target choice is the outside AI service's); no fight seen with it.
- **Threat alert** (user request: "an optional sound alert for when
  threat reaches a configurable percent (default to 90)"): a sound
  (no notification) when the player's threat reaches the set percent
  of the top threat on the same enemy as the threat bar
  (`combat::ThreatCue`, tested). Once per crossing; re-armed when it
  drops 10 points under the line (`THREAT_REARM`, so hovering around
  it doesn't repeat) or the standing goes (fight over, off the list).
  Alone on the list (nobody else has threat) never sounds (every solo
  mob would be 100%). **Only for enemies over 1,000 max health**
  (`THREAT_ALERT_MIN_HEALTH`, user request; unknown max health doesn't
  sound). Dungeon rooms only, like the bar; works without
  the meter or cast bar open. Settings: main window *Dungeons* page,
  *DPS meter* group, "Threat alert at − 90% + of the top threat"
  (5% steps, 10–100%; `threat_alert_percent`) and *Sound*
  (`sounds.threat`, default off); muted per character like the others.
  Sound: a quick high-low warble, twice.
- **When**: setting `dps_meter` (main window *DPS meter*, default
  **off**, user request; the note under the checkbox is the user's own
  wording). Opens by itself when the character enters a **dungeon room**
  (= its dimension is in `combat_dimension_state`, ~12 per region; the
  Armory's are 380–385, **not** its entrance room 379) and **stays open
  until ✕** (user request: also after the boss dies and the collapse
  moves everyone out, or they walk out, so the result can be read;
  `dps_window::sync`, 1s tick). Outside, the room lines (final room,
  mobs) hide and the last fight stays "Defeated". ✕ in a dungeon keeps
  it closed for the rest of that dungeon (`AppState::dps_dismissed`,
  cleared when the character is out); setting off or removing the
  character also closes it.

## T7 boss weakness

User request: "detect the weakness buff for the final boss of the T7
dungeon … a sound alert for when it activates (if possible to detect
earlier do a sound alert 1 second before)". The T7 dungeon (Araknir Den)
boss is the **Araknir Nest** (`enemy_desc` type 40; 25,000 health, armor
50,000, regen 1,000). Its combat action **Defenseless** (1996470085:
lead-in 1.0s, cooldown 30s, self-targeted, "the nest lowers it's
defenses") gives it the buff **Defenseless** (1887542232: 15s, stat 7
(armor) -100%). (The "Exposed Weakness" buffs in `buff_desc` are a
player dagger ability's and the Immortal / Captain cleaves', not this.)

**Where it's set** (`src/core/dungeon_run.rs`): these ids are the
`BossMechanic` of the `ARAKNIR_DEN` `DungeonProfile`, which also
switches on the boss room alert and the boss door. Everything the T7
dungeon does differently is read from its profile (found by the
dungeon's tier), not from `tier == 7` checks; another dungeon's
specials would be a new entry in `PROFILES`. The relay looks up every
profile's mechanic (`dungeon_run::mechanics`), the cast bar shows only
the mechanic in a dungeon that has one (`DungeonRun::mechanic`), and its
texts use the mechanic's name, lead-in, buff length and cooldown.

- **Activation**: the nest's `active_buff_state` row (public, lookup
  per nest in the player's room) holds the buff with its start (Unix s);
  seen live in region 17 (room 437). `Feed::buffs` reads the player's
  own row by id since this adds the nest's.
- **1s early**: `attack_timer` (public) gets a row when an attack is
  cast, `scheduled_at` = when it lands (cast + lead-in), deleted then.
  Seen for Bite (0.7s lead-in): rows arrived 0.5–0.7s before landing. So
  a Defenseless row (lookup `attack_timer WHERE attacker_entity_id =
  <nest>`) should arrive ~1s early. **Unverified for Defenseless** (no
  fight seen; whether self-targeted casts get a timer row is unknown); if
  it doesn't, the buff start still alerts, right as it activates. The
  user confirmed the alert works in a fight (whether it came early or at
  activation wasn't reported).
  Predicting from the 30s cooldown was left out: the AI needn't cast it
  the moment it's ready.
- **Code check** (BitCraftPublic, `BitCraftServer/packages/game/src`,
  user's pointer): an enemy's `attack_start` inserts the `attack_timer`
  row at the cast, `scheduled_at` = now + lead-in, with no exception
  for self-targeted actions, so the 1s-early row should come. Which
  action an enemy uses, and when, is decided by an outside AI service
  that calls `attack_start` as admin; that service isn't in the repo,
  so the exact cast moment can't be predicted.
- **Countdown** (user request, "Defenseless ready … would be nice"):
  `ability_state` (public) = [entity_id, owner_entity_id, ability (sum,
  2 = combatAction(id)), cooldown {timestamp (Unix ms), cooldown (s)}],
  one row per enemy ability (lookup per nest). The server stamps it
  when the cast **lands** with cooldown − lead-in (Defenseless: 29s;
  `set_combat_action_cooldown`; seen live: 29.0 at the buff's start,
  Web Throw 7.65, Poisonous Barbs 14.65). So `BossWeakness::ready_at` =
  timestamp + cooldown = the earliest next cast; the buff can't come
  before that + 1s. Enemies get no shared (global) cooldown.
  `BossWeakness::phase` (tested): casting (purple, "0.6s") → active
  (green, "12s left") → cooldown (orange "Defenseless ready in 12s",
  bar fills over the 29s) → "Defenseless ready · any moment" (full
  orange; when it really casts is the AI's call, likely within its 1–5s
  awareness tick, unverified). Shown as a **Weakness** row in the DPS
  meter (under Room) and on the **cast bar** while no windup shows
  (`dps_window::weakness_text`, shared). Not seen in a real fight yet.
- **Cue** (`dungeon_run::WeaknessCue`, tested): one sound per window, at the
  cast when seen, else at the buff's start; the same window is matched
  within 20s (cast landing vs buff start), a buff started > 10s ago
  (entering mid-window, clock skew margin) or expired doesn't sound.
  Only while in a dungeon room with a nest. Sound setting
  `boss_weakness` (main window *Dungeons* page, *Araknir Den (T7)* group, default off), muted per
  character like the others. No notification, nothing on screen.

## Status rules

Colors: green = healthy, orange = warning, red = alert. Overall = worst report.
**Red is reserved for real problems** (no food, low satiation, offline,
disconnected); being idle is orange (user request). Idle still notifies (see
Notifications).
Implemented in `src/core/trackers.rs` (`ActivityCheck::evaluate`,
`SatiationTracker::report_current`) and `src/model.rs` (`Model::evaluate`:
Player, Connection).

| Source | Condition | Status | Message |
|---|---|---|---|
| Activity | character moved in the last 10s (relay position changed), unless counting XP gained after the last move | healthy | Active |
| Activity | last action was a craft and it completed | warning | Craft finished |
| Activity | counting XP | healthy | Gaining experience |
| Activity | stamina "ready" (API max known) | warning | Idle: stamina full / Idle: stamina above N% (or Craft idle (N%) if the last action was an unfinished craft) |
| Activity | stamina regenerating | warning | Resting |
| Activity | last action was an unfinished craft, no XP, no regen | warning | Craft idle (N%) |
| Activity | no XP, no regen in 10s | warning | Idle: no XP, no regen |
| Activity | nothing received yet | warning | No XP or regen yet |
| Satiation | satiation ≤ 15 | alert | Low satiation (N) |
| Food | food regen buff active / none | healthy / alert | Nm Ss left / No food |
| Player | signed out / signed in | alert / healthy | Player offline / Online |
| Connection | relay: every region live / connecting (incl. "still loading") / a region disconnected / every region refused | healthy / warning / alert / alert | Connected / Connecting… / Disconnected / Relay unavailable |

Activity rows are checked top to bottom.

- **Active** (user request): moving around means the player is at the
  keyboard, so it overrides every other Activity rule. Movement = the
  `mobile_entity_state` location changed (`Model::update_position` →
  `moved_at`, window `ActivityCheck::move_window` = 10s). Source: the
  relay (BitJita's live channel was a second source; removed with the
  fallbacks). **Idle right after Active is quiet** (user request: the
  player stopped the action by walking away, not worth an alert): when
  Activity goes from "Active" to an idle message, neither the went-idle
  notification nor the idle sound fires, until Activity is something other
  than idle again (`Model::idle_after_moving`).

- **Counting XP** = XP gained in the last 20s *and* stamina hasn't
  regenerated since: XP while regenerating is improbable (user's rule), so
  once regen starts, earlier XP no longer means "active". "Regenerated" =
  **2+ stamina increases after the XP without spending in between**
  (`ActivityCheck::rest_ticks`, `StaminaTracker::regen_ticks_since`). A
  single tick isn't enough: stamina ticks up between craft actions
  (passive / food regen), which showed "Craft idle" while crafting (full
  stamina topped back up, or the next action's spend arriving before its
  XP). Costs ~1s before "Resting" shows. The 20s window (was 5s) bridges gaps
  between XP ticks; regeneration overrides it. It's checked **before**
  Resting (user request: switch to "Gaining experience" as soon as XP
  arrives, not when the stamina spend follows), and XP after the last move
  overrides "Active" too.
- **Regenerating** = stamina went up in the last 10s and hasn't gone down since
  (`StaminaTracker::is_regenerating`); spending stamina ends it immediately,
  so resuming work flips straight back to green.
- **"Ready"** depends on the last skill that gained XP
  (`ActivityCheck::ready_fraction`): full stamina by default, **20% for
  Fishing**, because fishing rarely needs full stamina to continue. Add other
  skills there if they need a different threshold. Use `Skill` variants, not
  raw ids.
- **Craft rules** (user request: yellow when a craft just finished, red when
  the last craft still needs progress but you're idle). "Last action was a
  craft" = `CraftTracker::last_worked` (last craft with the player's own
  progress, see "Own progress" below; kept after completion in case its
  row disappears) progressed no more than
  5s before the last XP gain. XP later than that means you moved on (e.g. a
  craft that isn't tracked), and the normal rules apply. "Craft
  finished" stays until then; resting during an unfinished craft is still
  "Resting".
- There is **no low-stamina warning** (removed): you run out of stamina
  exactly when you stop to regenerate, so it only duplicated "Resting".
- **Food** (user request, re-added once reliable data existed): reported
  only once the relay delivered buffs and the food buff types; cleared
  while offline.
  Only the "Food Regen" buff counts (every food gives one); extra "Food
  Buffs" alone (e.g. action speed) don't. "No food" is a normal alert, so it
  notifies when food runs out (5 min cooldown).
- **Connection** is the relay's state (the only data source; an outage
  means stale data). Worst region wins (`net::overall_state`), ignoring
  regions that refuse for good; transient refusals ("still loading")
  count as connecting.
- Messages are kept short because they're shown in the label.

## Notifications

Desktop notifications via `notify-rust` (`src/notifier.rs`; macOS
Notification Center, Windows toasts, freedesktop on Linux), sent from a
thread. Produced by each character's `Model` (`collect_notifications`,
`collect_alert_notifications`, the handlers), titled `<name>: <event>`.

**One pipeline for notifications and sounds** (`model::Alert`): the
model emits an `Alert` = an optional notification, an optional sound
and an `AlertKind` saying which setting switches it (`Always`,
`EscapedFish(rarity)`, `Drop(kind)`, `DungeonRespawned(key)`,
`Section(category)`). `Model::emit` drops every alert **while the
character is loading** (one gate instead of a check in each handler;
state that has to be updated while loading still is, e.g. "already
alerted" sets). `AppState::flush` takes them (`Model::take_alerts`) and
asks `AlertKind::allowed(settings, sound)` → (show the notification,
play the sound): a kind's setting switches both (a sound goes with its
notification), a drop's sound also has the card's speaker, any other
sound its checkbox (`SoundSettings::enabled`); then the character's
**Mute** and the dungeon dedupe (one alert per dungeon however many
characters see it). Before, notifications and sounds were two lists
with their own loading checks and filters, and the Crafts speaker
didn't silence the craft finished sound. Tested in `model.rs`. Sent for:

| Event | Rule |
|---|---|
| Error state | A status source changes **to alert from a known non-alert status**. A source's *first* report doesn't count. **5 min cooldown per source** (e.g. flapping connection). Alert → alert (message change) is silent. |
| Went idle | Not when it comes straight from "Active" (moving; see Status rules). Activity changes to an idle message (`ActivityCheck::is_idle`: "Idle…", "Craft idle…") from a known non-idle one (e.g. Gaining experience / Resting → Idle: stamina full). Idle → idle (message change) is silent. Same 5 min cooldown. Idle used to be red and notified as an error state; it became orange, and this keeps the notification. |
| Craft finished | Once per craft, when its relay progress reaches the total. |
| Passive craft finished | When a passive craft's computed end time passes (1s tick) or it's reported complete, once per craft. **Batched**: everything finishing in the same check is one notification. **Bulk debounce** (user request: bulk starts finish 5–10s apart): a finished craft waits while another craft of the **same item** (name) finishes within 20s (`PASSIVE_BATCH_GAP`; running with a known end; queued ones don't hold it), so a bulk is one "3× Cloth at Loom" when its last craft is done. Crafts already finished in the first list are silent. |
| Resource depleted | User request. The gather target (see Gathering section) dies: **health reaches 0**, or a **fishing spot's timer reaches 0** (`Gather::is_dead`, checked on every update and the 1s tick). Once per resource (`gather_dead_handled`), only while it's still worked on (hit in the last 30s), and **only with stamina above 20%** (`GATHER_ALERT_STAMINA`; below that the player rests anyway and the idle / regen alerts cover it, user request). The went-idle alert in the next 60s is skipped (same news). Sound: see Sounds. |
| Trade request | User request. Another player starts a trade with the character: a new `trade_session_state` row with the character as acceptor and status `sessionOffered`. "Trade request — <name> wants to trade" (initiator's `player_username_state`, "A player" until known). Once per session; sessions already open in the first list (app start, character added) are silent. Sound: see Sounds. **Unverified live** (no trade happened while building it; the query is accepted). |
| Escaped fish | User request. Ocean fishing: a fish escapes from a frenzied ocean school (see Data sources, Escaped fish), i.e. a new placeable of tag "Ocean Fishing Fish" owned by the character. "Escaped fish — Azure Fleeing Fish · Uncommon · 30s to catch it". One per fish: each catch in the chase spawns the next one (50%), which alerts again. Fish already out in the first list are silent. **Optional per rarity it awards** (user request; main window *Fishing* page: Uncommon … Mythic, all on by default, saved as `escaped_fish`): the checkbox switches the notification **and** its sound (`AlertKind::EscapedFish`, filtered in `AppState::flush`, which plays the sound unless the character is muted; reward unknown → alerts while any is on). |
| Drop / lure expired | User request. A gem geode, magnetic rock chunk, fertile tree seed or tree stash dropped for the character, or an animal lure it placed expired (see Drops). Per kind, off by default. |
| Dungeon respawning / respawned | User request. A dungeon within the range setting (see Main window) is about to reopen. **Lead time** (setting, default 10s): when a collapsed dungeon's respawn time is that close (`DungeonTracker::due`, checked on every update and the 1s tick): "Dungeon respawning — Abandoned Immortal Outpost opens in 10s · 20 tiles away", once per collapse. Which dungeons: the same filter as the lists (range or Global, shown tiers). **When it opens** (lead 0, or when the early window was missed, e.g. the app started too late): it goes from collapsed to open (`DungeonTracker::update`; relay `is_collapsed` true → false, seen live right at its respawn time): "Dungeon respawned — … is open again · 20 tiles away"; skipped when it was already alerted early. Distance at that moment, from the last overworld position; only while online (an offline character's position is where it logged out) and not on the first list. Shown **once** when several characters are near it (`AppState::dungeon_alerts`, 60s). Sound: see Sounds. |
| Plants grown | Per tier, between two updates: growing count drops to 0 **and** grown count increased. Not on the first list. **Debounced** like passive crafts (user request): a finished tier waits while any growing plant (any tier) ends within 20s (`PASSIVE_BATCH_GAP`; an end more than 20s past doesn't hold it, in case the relay never flips it), checked on updates and the 1s tick (`PlantTracker::tick`). Tiers released together are one notification: "All T1, T2 plants have finished growing (12 ready to harvest)". |
| Placeable ready | User request. A tree turns mature, a trap / lobster trap / net / sifter / surveyor fills, an animal is domesticated, rice is grown, … (see Placeables). One per section, debounced like passive crafts. |
| Animals need care | User request. An animal turns hungry, thirsty or sick (see Placeables). |
| Boss room (T7) | User request: "for t7 dungeon specifically can you alert when 5+% of people enter the boss room". In the **Araknir Den** (tier 7; its `DungeonProfile::boss_room_alert`), when at least **N other online players** are in the final room, **not counting the character** (going in yourself isn't news): "Boss room — 8 players are in the boss room (20% of 40)" (`dungeon_run::BossRoomAlert`, run by `DungeonRun::update`, tested). N is a setting (user request: "a configurable number of players … default to 8"; it first was 5% of the dungeon's players): `boss_room_players`, default **8** (`DEFAULT_BOSS_ROOM_PLAYERS`), main window *Dungeons* page, *Araknir Den (T7)* group, "Boss room alert when − 8 + other players are in it" (1–99). Once, until the boss room is empty again (wipe, collapse) or the character leaves the dungeon; already past 5% when first seen (entering, app start) alerts too. Counts from the DPS meter's final room signal (`DungeonPresence`, now with the dungeon's tier: its network id = the `dungeon_state` entity, tier from `Feed::dungeons`), so only while the character is in one of the dungeon's rooms (both T7 rooms are combat rooms: region 17's are 436 and 437 = boss, checked live). Works without the DPS meter on. Sound: see Sounds. Not seen in a real run yet. |
| Contract ending / expired | User request. A carried traderun shipment's contract has 10 minutes left / ran out (see Traderunning). Once each per contract; setting `traderun_alerts`. No sound. |
| Dungeon run | User request. A dungeon of a tracked tier is being run by a group of at least N players (see Dungeon runs): "Dungeon run — 42 players in Araknir Den (T7) · Region 17 · 3,200 tiles away". Once per run, for every character together (no name in the title). Sound: see Sounds. |

Craft finished, passive craft finished, plants grown, placeable ready and
animals need care can be switched off per section (main window *Trackers*, the card's speaker).

Connection reports `healthy` when connected (instead of clearing) so a later
disconnect is a transition and notifies.

**macOS**: notifications must be sent "as" an app bundle.
`notifier::init()` sets it at startup: our bundle id when packaged as a
`.app`, else Terminal's (`cargo run` has none). Unset,
`mac-notification-sys` looks up an app named "use_default" via AppleScript,
which pops up a "Where is use_default?" dialog that also steals focus (and
closes the popup).

## Sounds

In the main window (was a Settings section in the popup; user
request; the checkboxes sit on the page they belong to: General for the
general ones and the volume, Prospecting, Dungeons): play a sound when an active **craft finishes**, when the
character **runs out of food** (Food report turns red, same 5 min
cooldown as the notification), and when **idle with stamina above 90%**
(Activity idle message + stamina > `model::IDLE_SOUND_STAMINA`; once each
time it becomes true), and when the **gathered resource is depleted**
(user request; with the "Resource depleted" notification, same rules),
when **another player starts a trade** (user request; with the
"Trade request" notification), and two **prospecting** cues (user request, "optionally"; no
notification, see Prospecting): **on the next step's spot** and **step
found**, the **T7 boss turning defenseless** (user request; see T7
boss weakness), and **5%+ of the T7 dungeon's players in its boss
room** (user request; with its notification; the player count is a
setting), and a **big group doing a tracked dungeon** (user request;
with its notification, see Dungeon runs), and **threat reaching the
set percent** of the top threat (user request; see DPS meter, Threat
alert). The **escaped fish** sound (four quick
rising notes) has no checkbox here: it plays with its notification,
which is switched per rarity (see Notifications). Likewise the **drop**
sound (a bright sparkle: two quick high notes, then higher) and the
**lure expired** sound (a soft two-note fall), switched per kind with
their notifications, muted per kind with the card's speaker (see
Drops). The **nearby dungeon respawned** sound has no checkbox either
(user request): it plays with every respawn alert (once per dungeon
however many characters are near it), so the dungeon range setting
switches it (Off = neither); the old `sounds.dungeon_respawned` key is
ignored.
Each is a checkbox (all off by default) and applies to every character;
a character's **Mute** button (its card) silences just that one
(`CharacterSettings::muted`, checked in `AppState::flush`). Plus a
**volume slider** (20 segments of 5%, click or drag; default 50%) and a
*Test* button. Stored in `settings.json` (`sounds`).

Sounds are synthesized chimes (`src/sound.rs`, sine notes with decay; no
sound files): two low knocks + a higher note = resource depleted,
three quick rising notes = trade request, a bell up, down, then up an
octave = dungeon respawned, a soft high double ping = on the prospecting
spot, two quick high notes and a higher one = T7 boss defenseless,
a low call up a fifth, twice = T7 boss room filling,
a rally call (three notes up, then again a step higher) = dungeon run,
a quick high-low warble, twice = threat alert,
a bright bell up to the octave = near the traderun drop-off,
a soft two-note "hey?" up, twice = stopped walking with a shipment,
a major arpeggio up to a bright high note = prospecting step found
("more cheerful", user request),
rising two notes = craft finished, falling twice = out of
food, three pulses = idle. Played with **rodio** (no default features, so
no decoders) on a short-lived thread. The model emits them as `Alert`s,
alone or with their notification (see Notifications, one pipeline);
`AppState::flush` plays the enabled ones.

## Architecture

```
src/main.rs        GPUI app; tray click → popup placement; opens the main window
src/ui.rs          AppState (characters + settings + tray + popup + search)
                   and the Panel view (popup)
src/main_window.rs Main window: sidebar pages (settings, character cards,
                   character search, floating toggle)
src/overlay.rs     What the always-on-top windows share: open (on top, no
                   focus), saved position or default, debounced position
                   save, open / close one per character, the card,
                   window sized to the card, the ✕ button
src/floating.rs    Floating window (toggle, drag, saved position)
src/prospect_window.rs  Prospecting window (auto open/close, minimap,
                   arrow controls)
src/minimap_window.rs  Search area over the game's minimap (click-through,
                   calibration)
src/dps_window.rs  DPS meter (auto open/close in dungeons)
src/cast_window.rs Boss cast bar (the meter's windups in a thin window)
src/slayer_window.rs  Slayer window (picked monster kinds' nearest,
                   minimap controls)
src/traderun_window.rs  Traderun contract tracker (auto open while a
                   shipment is carried; arrow, time left, route)
src/route_planner.rs  Traderun routes: when to download terrain and
                   plan (background), per character
src/terrain_cache.rs  Downloaded terrain on disk (a day)
src/model.rs       One character: routes its network events into trackers;
                   loading/offline;
                   status evaluation; alerts (notifications + sounds,
                   `Alert` / `AlertKind`); label text
src/platform.rs    Native bits GPUI lacks: tray DPI scale,
                   set window frame, global mouse state, no-activate /
                   topmost, window drag, click-through (macOS AppKit /
                   Win32)
src/core/          No GPUI, no I/O (unit-tested):
  combat.rs        DPS meter: fight segment, per-player damage / DPS
  dungeon_run.rs   Inside a dungeon: DungeonProfile (what's special per
                   dungeon: T7 boss mechanic, boss room alert, boss
                   door), presence, room mobs, boss weakness + its cue,
                   DungeonRun (the model's in-dungeon state + alerts)
  placeables.rs    Section categories (one INFO row each), Owned (tag →
                   crop / section / drop / escaped fish), placeable stage
                   (catalog rules), PlaceableTracker (ready / needs-care
                   notifications)
  minimap.rs       Minimap overlay: scale calibration, clip to circle,
                   rim arcs, label placement inside the rim
  traderun.rs      Traderunning: routes (shipment → drop-off), carried
                   contracts, nearest drop-off, minimap layer, alerts
  route.rs         Route planning: hex terrain, mounts, A*, click legs
  slayer.rs        Slayer: monster kinds (families, variants, colors,
                   den resource), dens / herds / live mobs, nearest,
                   the overlay's layer, max range, rough distances
  prospecting.rs   Next prospecting step estimate, search area,
                   movement heading, game coordinates
  drops.rs         Drops (geodes, tree stashes, …) + animal lure expiry
  dungeons.rs      Dungeon entrances seen from outside: Dungeon,
                   DungeonTracker (respawn detection), DungeonFilter
                   (range / global, hidden tiers), NearbyDungeons (the
                   model's bundle of the three), runs + DungeonRuns
                   (dungeon runs, big group alerts)
  status.rs        HealthStatus (healthy < warning < alert) + StatusMonitor
  trackers.rs      Experience/Stamina/Satiation/Craft/Plant/PassiveCraft
                   trackers + ActivityCheck
  skill.rs         `enum Skill` (value = skill id) + display names
  types.rs         Data passed from net → model (CraftInfo, PassiveCraft,
                   Plant, PlayerSummary); times are Unix seconds (f64)
  version.rs       Release tag vs current version (update check)
src/net/           Background Tokio runtime ("network" thread):
  mod.rs           Command/Outgoing channels; per-character tracking
                   (relay hub over every mirrored region)
  api.rs           HTTP: relay player search + /health (regions),
                   GitHub update check
  relay/           SpacetimeDB relay, one feed per region:
    mod.rs         connection, subscriptions (fixed set + lookups),
                   RegionData
    store.rs       row store, JSON value helpers
    tables.rs      typed rows: every table's columns (the only place
                   column numbers appear)
    player.rs      buffs / food, stats, health, position, online, XP,
                   stamina, satiation, names
    crafts.rs      crafts (own + helped), passive crafts, claims
    placeables.rs  owned placeables (crops, sections, drops, escaped
                   fish)
    gather.rs      gather target, prize attempts
    prospecting.rs current search, ping position
    dungeons.rs    entrances, the room (presence, mobs, boss door,
                   boss mechanic)
    combat.rs      DPS meter fights, claim mates
    market.rs      trade offers, market orders to collect
    slayer.rs      picked monster kinds: dens (resources), herds, live
                   positions, biomes
    traderun.rs    carried shipments (inventory cargo), drop-off nodes,
                   the ridden mount
  terrain.rs       one-off terrain / paving / platform downloads
src/tray.rs        Tray icon rendering/updates
src/notifier.rs    Desktop notifications
src/sound.rs       Alert sounds (synthesized chimes, rodio)
src/assets.rs      Embedded SVG icons for GPUI's `svg()` (assets/icons:
                   skill glyphs, heart, food, compact/expand)
src/settings.rs    settings.json (characters + their floating window /
                   mute, sounds; migrates the single-character format)
```

**Data flow is one way**: the network thread sends `net::Outgoing` messages
(per-character events tagged with the user id, search results) over an
`async_channel`; a GPUI foreground task hands each event to its
character's `Model::handle`. The models produce `net::Command`s (track
character) and notifications / sounds, which `AppState::flush` forwards,
then updates the tray; `AppState` itself sends `Search` and `Untrack`.
A 1s tick (`Model::tick`, every character) re-evaluates time-based rules.
Events for a character that's no longer tracked are dropped.

### Key design decisions

- **Status is decoupled from data.** `StatusMonitor` knows nothing about XP or
  stamina. Any source calls `monitor.report(source, status, message)`; the
  indicator shows the worst. Trackers collect data; rules that combine sources
  live in their own check (`ActivityCheck`). Add new warnings by adding a
  report source, not by touching existing ones.
- **Core logic has no GPUI/I/O** (`src/core`), so rules are unit-testable
  (`cargo test`). Add a test when changing a status rule.
- **No gray text in the menu bar** (macOS user feedback: hard to read). The
  tray title is plain text anyway. Loading uses the warning color (orange
  ring, empty pie) and the text "Loading…".
- **Reconnect** (per region feed, `relay::run`) with exponential backoff
  1s → 30s. **Keepalive**: ping every 15s; a ping still unanswered at the
  next tick (> 10s) fails the connection (silent dead sockets after sleep
  / Wi-Fi switch). No explicit reconnect-on-wake or network-change
  handling (the Swift app had both); the ping detects it within ~30s.
  (A BitJita-specific "stale feed" reconnect existed for its websocket,
  which could stop delivering on a healthy connection; gone with it.)
- **Loading state** (`Model::is_loading`, per character): at launch and
  after adding a character, until every relay region delivered its rows
  (`NetEvent::RelayLoaded`), capped at 20s. Tray shows the
  orange ring + "Loading…", the panel "Loading <name>…" instead of the data
  sections, and no notifications fire. Typically 1–2s.
- **HTTP polling**: only the relay's `/health`, every 5 min (15s retry
  until the first answer), for the region list. The panel shows a
  "Passive crafts — Loading…" placeholder until the first relay list
  arrives.
- **Adding characters** is by username search in the main window: *Add
  character* opens a search field (typed via key events; GPUI has no text
  input widget), debounced 300ms, results clickable (already tracked ones
  bold; picking one again does nothing), Enter picks the first, Escape
  cancels. `settings.json` stores per character `user_id` (entity ID,
  what all queries use) and `username` (display only; refreshed from the
  relay's `player_username_state` and saved by `AppState::flush`). A new
  settings file starts with the original user's character; removing every
  character leaves the list empty.
- **Network per character**: `net::manager` runs one `track` task per
  character (`Command::Track` / `Untrack`), each with its own relay hub,
  i.e. **one websocket per mirrored region per character** (9 regions →
  9 connections each; seen: 18 subscriptions for two characters). Simple
  and isolated; sharing connections (queries filtering on several ids)
  would cut that if the relay minds.
- **Popup window**: a borderless `WindowKind::PopUp` window under the tray
  icon (above it when the tray is in the bottom half of the screen, e.g. the
  Windows taskbar). **It doesn't take focus** on macOS/Windows (user
  request: the game keeps keyboard focus): macOS PopUp windows are
  non-activating panels (opened with `focus: false`, no app activation);
  on Windows GPUI activates on show, so `WS_EX_NOACTIVATE` is set
  (`platform::set_no_activate`). Without focus there's no focus-loss
  event, so `main::watch_outside_clicks` polls the global mouse buttons
  every 25ms (`platform::pressed_mouse_location`: `NSEvent
  pressedMouseButtons` / `GetAsyncKeyState`) and closes it on a press
  outside it. Focus-loss closing is off there (AppKit briefly made the
  panel key and then resigned it, which closed it right after opening).
  Escape closes it while it has focus. (The character search used to be
  here and had to take focus for typing; it's in the main window now.) Linux has no global mouse query: there it
  takes focus and closes on focus loss, as before. A press that just
  closed it (e.g. on the tray icon) doesn't reopen it with the click that
  follows (400ms).
  **Sized to content**: GPUI has no size-to-content or move API, so the panel
  is measured after layout (`on_children_prepainted` → `fit_window`) and the
  native window frame is set (`platform::set_window_frame`: AppKit `setFrame`
  on macOS, `SetWindowPos` on Windows, GPUI `resize` on Linux), keeping the
  edge next to the tray fixed (GPUI's own `resize` on macOS keeps the bottom
  edge, so the popup would slide under the menu bar). Taller than the screen
  → scrolls. On Wayland the compositor positions windows.
  **Windows**: GPUI's bounds are the *client* area, inset (no title bar)
  by the invisible resize frame (~8 px left / right / bottom at 100%, 1
  px top on Windows 11), while `SetWindowPos` places the outer window;
  `set_window_frame` converts with the live offsets (`GetWindowInfo`).
  It used to pass GPUI's origin straight through, so every resize moved
  the window ~8 px right and shrank it: the floating window crept right
  (user report). The overlay windows (floating, prospecting, DPS meter)
  resize with `platform::resize_keeping_top_left` (`overlay::Fit`), which reads the corner from the
  native window (macOS `frame`, Windows `SWP_NOMOVE`) instead of
  round-tripping GPUI's bounds (on macOS those are relative to the
  window's own screen, so a window on a second display would have
  jumped).
- **Overlay windows share `src/overlay.rs`** (floating, prospecting,
  DPS meter, cast bar, minimap overlay, slayer, traderun): `open` (the window options:
  PopUp, no focus, transparent, `make_overlay`), `origin` (saved
  position unless its display is gone, else the window's default),
  `remember_origin` (saves moves to a settings field after 500ms),
  `sync_per_character` (open / close one per character from a `wanted`
  rule; removed characters close), `card`, `sized_to_card` + `Fit`
  (resize to the card; the size last asked for is kept per window view)
  and `close_button`. **Only while the game is in front** (user
  request; setting `overlays_with_game`, default on): the prospecting,
  minimap, slayer, traderun, DPS meter and cast bar windows (`overlay::Shown::WithGame`)
  hide while another app is in front; the floating windows
  (`Shown::Always`) always show (user's choice). This app counts as in
  front (user request: the main window's settings, placing overlays and
  calibrating need them). `main::watch_game_focus` polls every 200 ms
  (`platform::front_app`: macOS the frontmost app's bundle id
  `com.ClockworkLabs.BitCraft`, the Steam build; Windows the foreground
  window's process, `BitCraft.exe`, **unverified name**; Linux can't
  tell, so nothing hides and the setting isn't shown) and
  `overlay::set_hidden` hides / shows them natively
  (`platform::set_window_visible`: `orderOut` / `orderFrontRegardless`,
  `SW_HIDE` / `SW_SHOWNOACTIVATE`, deferred like `set_window_frame`),
  so they keep their view, size and position; one opened while hidden
  opens with `show: false`. The overlays never take focus, so clicking
  them keeps the game in front. Not seen on Windows yet.
  Each window keeps only what's its own (default
  spot, content, what ✕ does). They were five copies of the same
  ~60 lines; a fix in one (e.g. a saved position off screen) had to be
  repeated in each. A new overlay window should use these.
- **No keepalive window**: GPUI quits on Linux/Windows when the last window
  closes. An invisible 1×1 window used to stay open for that; the main
  window does it now (it's open until the app quits, see Main window).
- **No tray available** (e.g. GNOME without the AppIndicator extension): the
  panel opens as a window at startup instead. `--open` opens it at launch
  regardless.
- **macOS**: a regular app with a **Dock icon** (user request: "stop
  hiding in the dock"; it used to set the Accessory activation policy at
  startup and `LSUIElement` in the bundle's `Info.plist`). It has a
  minimal app menu with *Quit BitCraft Tracker* / ⌘Q (`main.rs`, a GPUI
  `Quit` action); without it the menu bar was empty. App icon: see
  Project settings, App icon.

## Data sources

**One source, no fallbacks** (user request: "I would like one source of
truth, a half functioning app is unpredictable", then: replace every
BitJita REST call and websocket with the relay). Everything comes from
`relay.bitcraftsync.app`. There used to be BitJita fallbacks for most data
(REST crafts, passive crafts, placeables, stats, `signedIn`; live craft
progress, position, stats and buffs), rules for mixing them (newest wins,
source-switch baselines, cached stats and food types in `settings.json`),
and BitJita as the primary source for XP / stamina / satiation (live
websocket), player search and username (REST). All removed: when the
relay is down, data is stale and the **Connection** report says so.

| Data | Source |
|---|---|
| XP, stamina, satiation, crafts, passive crafts, plants, food buffs, max stamina/satiation/health, health, position, online status, username, trade offers, market orders to collect, escaped fish, dungeons, prospecting, contribution (DPS meter), the T7 boss's buffs, casts and cooldown, monster dens, herds and positions (slayer), carried shipments and traderun drop-offs, the ridden mount |
| Terrain, paved tiles, river platforms (traderun routes) | Relay websocket, one-off downloads (cached a day) | Relay websocket (per region) |
| Player search, mirrored regions | Relay HTTP API |

### SpacetimeDB relay — `src/net/relay/`, hub in `src/net/mod.rs`

**Layout** (user request, cleanup: it was one 2,350-line file where
every table was read by column number in several places): each feature
file has its part of the fixed set (`queries`), the lookups it needs
(`Feed::<feature>_lookups`) and the code reading its rows, plus its
tests; `Feed::stable_queries` / `wanted_lookups` just collect them.
Rows are read through **typed rows** (`tables.rs`: one struct per table
with named fields, `Store::all::<T>()` / `by_id::<T>(key)` /
`by_num::<T>(catalog id)`), so a column number is written once, next to
what it means. Parsing never fails (missing columns are None), entity
references stay strings (the store's keys), catalog ids numbers. A new
table = a struct in `tables.rs`; a new feature = a file with
`queries` + lookups, added to the two lists in `mod.rs`. Checked when
split: the same 42 fixed queries, and the old and new code compared on
the tests' rows (lookups and every output).

BitCraft runs on SpacetimeDB. We use the community read-only mirror
**https://relay.bitcraftsync.app** (user request; source
`ekscrypto/spacetimedb-bitcraft-mirror`, MIT; BitJita and other tools
share it). It
replaced BitJita's relay (`relay.bitjita.com`, "BITCONNECT"), which was
often down for long periods (`/healthz` 503) and slow to deliver food
buffs. **No account or BitCraft token** (the relay issues its own
identities). Unofficial, no published terms/limits; could change without
notice. Read-only: `OneOffQuery` / `CallReducer`
are rejected. Connecting to Clockwork's own SpacetimeDB with the player's
game token was rejected: account risk, and the relay has the same data.

- `wss://relay.bitcraftsync.app:<3000 + region>/v1/database/idc-<region>/subscribe?compression=None`,
  websocket subprotocol `v1.json.spacetimedb` (the relay recommends
  `v2.bsatn`, but v1 JSON works). **Each region is its own instance on
  port 3000 + region** (global: 3000, `idc-global`); live ones are listed
  at `https://relay.bitcraftsync.app/health`. A port with no region behind
  it answers **nginx 502** on the handshake, treated as a lasting refusal
  (`relay::session`; otherwise it would retry forever and the relay would
  never count as live). **One database per region**, and rows
  live in the region of the *thing*: placeables and crafting stations stay
  in their region, while the player's buffs move with the player. (Bug
  found: following only the player's region showed 0 plants/crafts after
  the player traveled from region 14 to 13, while buffs still came through.)
  So the **relay hub** (`relay_hub`) runs one feed per region: every
  `idc-<N>` source listed by `/health` (was 7, 8, 9, 12, 13, 14, 17, 18,
  19), re-read every 5 min and **only added** (a region missing from one
  answer keeps its feed and rows). Player and claim regions aren't looked
  up anymore: rows only exist in mirrored regions, which are all
  followed. All queries filter by the character, so each is small. Crafts, passive crafts and plants are
  merged across regions; food comes from the player's region.
- **Delivery**: lists (crafts, passive crafts, plants) and the player's
  rows are sent once **every followed region delivered its rows** at
  least once (regions refusing for good, e.g. not mirrored, retried every
  5 min, are skipped), then on every change; so a region that's still
  loading never looks like missing crafts. **Every event is sent only
  when its value changes** (`net::Latch`; every region update re-sends
  everything, ~1/s while playing, and the four lists used to go out each
  time). Lists from several regions are merged, sorted and deduplicated
  by id (`net::merge_by`). A region that's reconnecting
  keeps its last rows (stale until it's back; the Connection report
  shows it). `RelayState::Live` = every region live; a dropped region is
  `Disconnected` until its retry. Errors like
  "module is still loading its initial state from upstream; retry
  shortly" (relay restarting, 8+ min seen) are retried with the normal
  backoff and count as connecting.
- **Two kinds of subscriptions per region connection** (user request:
  stop re-sending everything, and don't let lookups grow):
  - **Fixed set** (`Feed::stable_queries`): everything filtered by the
    character (incl. the joins that follow the gather target), one
    `SubscribeMulti` with `query_id` 1, sent once per connection and
    never changed.
  - **Lookups** (`Feed::wanted_lookups` / `sync_lookups`): rows a join
    can't reach: `item_desc` / `building_desc` for the current crafts'
    recipes and buildings, `claim_state WHERE entity_id = …` for the
    crafting buildings' claims (3-table joins are refused: "Invalid
    number of tables in subscription: 3"), and for the **current gather target only**
    `resource_desc`, `extraction_recipe_desc WHERE resource_id = …` and
    `resource_growth_recipe_desc`. One `SubscribeSingle` per query, each
    with its own `query_id`; after every update the wanted set is
    recomputed from the current rows: new ones subscribed, unreferenced
    ones `Unsubscribe`d. So nothing is re-sent and the set never grows
    (another tree of the same type changes nothing; a new type swaps 2–3
    queries). Seen live: 9 `SubscribeMulti` (one per region) + 8 lookups
    in the player's region at startup.
  A region holds its data until the fixed set and every pending lookup
  are applied (updates can come in between), so names never show
  half-resolved ("Forge" instead of "Ingot T2"). A refused lookup is
  dropped (logged); a refused fixed set fails the connection (retry /
  "not mirrored" rules above). The legacy `Subscribe` (replaces the whole
  set, answered with `InitialSubscription`) isn't used anymore.
- Protocol: client → `SubscribeMulti {query_strings, request_id,
  query_id: {id}}` → `SubscribeMultiApplied {query_id, update: {tables}}`;
  `SubscribeSingle {query, request_id, query_id}` → `SubscribeApplied
  {query_id, rows: {table_rows: <one table update>}}`; `Unsubscribe
  {request_id, query_id}` → `UnsubscribeApplied` (the query's rows as
  deletes); then `TransactionUpdate`s (`deletes` + `inserts` per table).
  All verified on the relay. The row store (`relay::store::Store`) is fresh per
  connection and ref-counted (one row can come from several queries).
  Rows are JSON strings: **objects with the columns in schema order** in
  subscribe replies, **arrays** in `TransactionUpdate`s (seen on
  bitcraftsync). `store::rows` turns both into column arrays, so the
  column indices below apply; object order needs serde_json's
  **`preserve_order`** feature (set in `Cargo.toml`). Nested product types
  inside a row stay as they are (e.g. `active_buffs` entries are arrays).
  Sums `[tag, payload]`; timestamps
  `{"__timestamp_micros_since_unix_epoch__": micros}` in objects,
  `[micros]` in arrays (`store::date` takes both). Joins (`SELECT a.* FROM a JOIN b ON … WHERE …`)
  work and can repeat a row once per match → the row store is ref-counted.
  `LIMIT`, `LIKE` and HTTP `/sql` aren't available (hence the HTTP API
  for search). Schema (column order/types):
  `GET https://relay.bitcraftsync.app:3014/v1/database/idc-14/schema?version=9`.
- **Food buffs** (`Feed::buffs`, `Feed::food_descs`): `active_buff_state` (pk entity_id) =
  `[entity_id, [[buff_id, [start], duration, values], …]]`, ~370 entries
  per player; inactive ones have start `[0]`. **start is Unix seconds**,
  duration seconds (food: 900/1800/3600). `buff_desc` is subscribed only for
  the two food buff types (`buff_type_id` 1790361536 "Food Regen", 11 rows;
  861783812 "Food Buffs", 96 rows): a match = food buff; column 2 = name.
  Expiry is computed from start + duration on each tick. The hub sends
  the started buffs (`NetEvent::RelayBuffs`) **only when they change**
  (every region update re-sends data). Which buffs are food comes from
  `buff_desc` (`NetEvent::FoodBuffDescs`); until both arrived there's no
  Food report (it would say "No food"). Not subscribed
  anymore: `food_desc` (413 rows; column 8 = `[[buff_id, duration option],
  …]` maps food items → buffs). It was used to name the food, but 369 foods
  share 223 buff sets (often ambiguous) and the names were too long. `buff_desc.online_timestamp` is true for food buffs; whether
  that pauses the timer while signed out is unverified (it doesn't matter
  while playing).
- **Player rows** (`Feed::signed_in`, `Feed::stats`): `player_state` (pk is
  **column 1**, entity_id; column 0 is the teleport location, hence
  `pk_column`) column 6 = `signed_in` (`sign_in_timestamp` resets to 0 on
  sign-out); `character_stats_state` = [entity_id, values] (1 = max
  stamina 262, 19 = max satiation 100, 0 = max health; index order as in
  BitJita's stat list, verified against its REST stats).
  Like buffs, these rows **move with the player** (present in region 13 and
  absent in 14 after traveling), so the hub takes the player's rows (food,
  stats, online status) from the region that has `player_state`
  (preferring a live one: a reconnecting old region can still hold a
  stale copy) and sends `NetEvent::RelayPlayer` (None when no region has
  it: unknown). Subscribed the same way: `health_state` = [entity_id,
  last_health_decrease_timestamp, health, died_timestamp] (floating window),
  `player_username_state` = [entity_id, username] (display name).
- **XP, stamina, satiation** (player region): `experience_state` =
  [entity_id, [[skill_id, quantity], …]], `stamina_state` = [entity_id,
  last_stamina_decrease_timestamp, stamina], `satiation_state` =
  [entity_id, satiation]. Each updates ~1/s while it changes (verified
  while mining). The hub sends `NetEvent::Experience` / `Stamina` /
  `Satiation` **only when the value changes** (every region update
  re-sends the player's rows). Unlike BitJita's live channel, the first
  XP list is a **snapshot**, so `ExperienceTracker::handle` takes it as
  the baseline (no gain; skill unknown until the first gain).
- **Position** (`Feed::position`): `mobile_entity_state` = [entity_id,
  chunk_index, timestamp, location_x, location_z, destination_x,
  destination_z, dimension, is_walking, …]; location changes → "Active"
  (see Status rules). Player region, like the other player rows.
  Location is in **thousandths of a small hex tile** (player 25,677,778
  next to a dungeon at 25,685); dimension 1 = overworld
  (`types::OVERWORLD`), anything else an interior.
- **Dungeons** (`Feed::dungeons`, fixed queries, all regions merged by
  id; user request; verified live): `dungeon_state` = [entity_id,
  location {x, z, dimension}] (small hex tiles; object in subscribe
  replies, array in updates), every dungeon in the region (6–8 per
  region), joined on its id: `dimension_network_state` = [entity_id,
  building_id, collapse_respawn_timestamp (**Unix ms**),
  rent_entity_id, claim_entity_id, entrance_dimension_id, is_collapsed],
  `building_state` (→ `building_desc` name lookup) and
  `interior_player_count_state` = [entity_id,
  dimension_network_entity_id, player_count] (players inside). Lookup
  per dungeon type: `interior_network_desc WHERE building_id = …` =
  [building_id, dimension_type, trigger_collapse_time, respawn_time, …].
  **Tier** = `building_desc.functions[0].level` (dungeons have one
  function, type 999): 1 Giant Skitch Dungeon (28 in 7 regions), 2
  Abandoned Immortal Outpost (7), 3 Starseeker Armory (7), 7 Araknir Den
  (3). Inferred from the ordering (not checked against the game's own
  display); `interior_instance_desc.tier` is 1 for every dungeon room,
  so it isn't used.
  **Cycle seen live** (Giant Skitch Dungeon): open (timestamp 0) →
  boss beaten: timestamp = collapse time (+60s = trigger_collapse_time),
  still not collapsed → collapsed: timestamp = respawn time (+180s =
  respawn_time) → open again exactly then (timestamp 0). So a respawn
  takes minutes (3–5 min after the collapse for the dungeons seen), not
  hours. `dungeon_state` doesn't list the "ancient ruin" interiors
  (dimension type `ancientRuin`, 1–4h respawns); not tracked.
  Each dungeon carries its feed's region (`Dungeon::region`, shown in
  the dungeon runs list). The hub sends `NetEvent::Dungeons` on change.
- **Gather target** (`Feed::gather`, player region): `extract_outcome_state`
  = [entity_id, target_entity_id, last_timestamp, damage, is_crit]
  (updated per hit; verified while chopping: −30 health per hit every
  ~1.3s). Joined on the target: `resource_state` = [entity_id,
  resource_id, direction], `resource_health_state` = [entity_id, health],
  `resource_growth_timer` = [scheduled_id, scheduled_at (1 = Time),
  entity_id, growth_recipe_id] (public; the in-game timer some resources
  show, `resource_desc.show_time_left`). Lookups (current target only) by resource
  id: `resource_desc` (name 1, max_health 4, tier 13, tag 14) and
  `extraction_recipe_desc WHERE resource_id = …` (column 15
  `experience_per_progress` = [[skill_id, xp]]: the skill; fish schools →
  12 Fishing, Young Beech Tree → 2 Forestry); by growth recipe id:
  `resource_growth_recipe_desc` = [id, resource_id, time [min, max],
  grown_resource_id, …]. **Prospecting prize** (user request): a
  resource with a `crumb_trail_contribution_lock_state` = [entity_id
  (the resource), crumb_trail_entity_id] row (fixed join on the target,
  like the others) is a search's prize. Its health never drops (250,000,
  `resource_desc.ignore_damage`); what the player can still take is
  `prospecting_state.contribution` (column 8) for that trail: earned per
  step found (`prospecting_desc.contribution_per_visited_bread_crumb`,
  column 21: Argent / Auric Ore 3, Hexite fragments 1), one less per hit,
  and the row is **deleted at 0** (seen live: another player's Hexite
  prize went 5 → 1 → row gone, then a new search). So no row for the
  prize's trail = 0 left (`Feed::prize_attempts`; also after a new
  search starts), which is when "Resource depleted" fires. Earned =
  steps found × per step (at least the most seen). The player also gets
  a `crumb_trail_contribution_spent_state` row per trail they took from
  (not used). Verified on the user's own Argent Ore: 12 steps → 36,
  36 hits at one each, row deleted at 0. A used-up resource's rows disappear
  (`resource_depleted_event` isn't replicated). `player_action_state`
  isn't used for the gather bar (see Known limitations), only to find
  crafts you help with (below).
- **Active crafts** (`Feed::crafts`): `progressive_action_state` (owner
  filter) = [entity_id, building_entity_id, function_type, progress,
  recipe_id, craft_count, last_crit_outcome, owner, lock_expiration,
  preparation]; total = recipe `actions_required` (column 14) × craft_count
  (= BitJita's `totalActionsRequired`, verified 130 × 552 = 71,760); name via
  recipe → `item_desc`, building via `building_state` → `building_desc`.
  Crafts whose recipe hasn't arrived yet are skipped (total 0 would look
  finished). Progress changes arrive live and count as "last progressed".
- **Crafts you help with** (`Feed::update_helped`, user request: "in
  this game you can help other people with their crafts", and the finish
  alert and progress bar should work for those too). The fixed set only
  has the character's **own** crafts (`owner_entity_id`), and
  `progressive_action_state` doesn't say who works on it; craft events
  (`craft_event`, `craft_completed_event`) would, but subscribing to
  event tables needs websocket **v2** (refused on v1 JSON). So:
  `player_action_state WHERE entity_id = <player>` (fixed; one row per
  layer) keeps the **last action's target and recipe even after it
  ends** (seen live); for crafting, **target = the building**. For each
  action in the last 30 min (`HELPED_KEEP`) a lookup
  `progressive_action_state WHERE building_entity_id = <target>` lists
  every craft there; one with the action's recipe owned by someone else
  is **helped** (unless the player has a craft of that recipe there:
  then the action was on theirs; the relay can't tell them apart), and
  followed by id (`progressive_action_state WHERE entity_id = …`, plus
  its recipe, `building_state` and `location_state` lookups) until 30
  min after the player's last action on it. From then on it's a normal
  craft (list, progress bar, own-progress rule, "Craft finished"
  alert), including when the owner finishes it while you're away,
  **except the floating windows' and main window cards' Crafts badges /
  chips**: those only list the character's **own** crafts (user request;
  `CraftInfo::own` = owner is the character, filtered in
  `floating::section_badges`). The popup's craft list still has both. It
  shows up with the player's first action on it, so an action that
  finishes a craft not seen before isn't an alert (already finished when
  first seen). A restart only finds it again from an action in the last
  30 min. `start_time` was ms in every row seen lately (µs in some
  earlier ones; both handled).
- Tables used (columns in `relay/tables.rs`): `passive_craft_state`
  (entity, owner, recipe_id, building_entity_id, timestamp, status
  Queued/Processing/Complete, slot), `crafting_recipe_desc` (name,
  time_requirement = duration, crafted_item_stacks), `item_desc`,
  `building_state` → `building_desc` (names; second lookup round),
  crafting buildings' `building_state.claim_entity_id` (column 1) →
  `claim_state` (name, column 3; lookup) and `location_state` =
  [entity_id, chunk_index, x, z, dimension] (small tiles; fixed joins on
  both craft tables) for the claim hover text,
  `placeable_state` (owner, placeable_id) → `placeable_desc` (name, tag,
  tier), and for owned placeable types `placeable_growth_desc` and
  `placeable_interaction_desc` (fixed joins).
- **Owned placeables, one pass** (`Feed::owned`, all regions merged,
  one `NetEvent::Placeables` with crops, placeables, drops and escaped
  fish): every owned `placeable_state` row is sorted by its tag in one
  place (`placeables::Owned::from_tag`: escaped fish, drop kind,
  section, else crop), with the timer ends (`Feed::growth_ends`) and
  catalog read once. Earlier there were four extractors and four events,
  and the crops one had to rule the other three out by hand.
- **Placeables** (see Placeables): owned `placeable_state`
  rows whose tag has a category; stage from `placeable_growth_desc`
  (`outcomes_v_2`, column 5: option of [[probability, placeable_id,
  radius_min, radius_max]]; placeable 0 = despawn) and
  `placeable_interaction_desc` (fixed join on owned types: verb 1,
  output_item_stacks 6, on_destroy_outcomes 19, same shape); timer end
  `placeable_growth_timer`. A stage's start is recorded when an entity is
  seen with a new placeable id live (estimate when its timer row is
  missing). Verified live (region 14): every growing stage had a timer
  row; owners are set. Crops skip tagged placeables:
  before, a "Growing Sagi Bird" or "Growing Tropical Coconut Tree" would
  have counted as a growing crop.
- **Prospecting** (`Feed::prospect`, player region, see Prospecting):
  `prospecting_state WHERE entity_id = <player>` = [entity_id,
  prospecting_id, crumb_trail_entity_id, completed_steps, ongoing_step,
  total_steps, next_crumb_angle [f32], last_prospection_timestamp,
  contribution, to_next_node], joined to `prospecting_desc` (name,
  column 1; the catalog also has step count / spacing / radius ranges)
  and `crumb_trail_exposed_state` (steps found, by trail id).
  Private: `crumb_trail_state`, `staged_prospecting_desc`.
- **Trade offers** (`Feed::trade_offers`, fixed query, all regions,
  merged by id): `trade_session_state WHERE acceptor_entity_id = <player>`
  = [entity_id, status (0 sessionOffered, 1 sessionAccepted,
  2 initiatorAccepted, 3 acceptorAccepted, 4 sessionResolved),
  initiator_entity_id, acceptor_entity_id, initiator_offer,
  acceptor_offer, updated_at, resolution_message]; status 0 = offered.
  The initiator's name is a lookup (`player_username_state WHERE
  entity_id = …`), so `Feed::username` reads the character's own row by
  id. The hub sends `NetEvent::TradeOffers` on change.
- **Market orders to collect** (`Feed::market`, fixed query, all
  regions): `closed_listing_state WHERE owner_entity_id = <player>` =
  [entity_id, owner_entity_id, claim_entity_id, item_stack, timestamp];
  item_stack = {item_id, quantity, item_type (0 Item, 1 Cargo),
  durability}, an **object** in subscribe replies (nested product), an
  array in updates. A filled sell order's coins (item 1 = Hex Coin) and
  a filled buy order's items land here, in the **market's region**,
  until collected (seen: 1,896 rows in region 14, ~87% coins;
  `sell_order_state` / `buy_order_state` are the open orders, their
  `stored_coins` was 0 on every sell order). Per region: coins + other
  items summed (`MarketCollect`); the hub sends
  `NetEvent::MarketCollect` (regions ascending) on change.
- **Escaped fish** (`Feed::owned`, user request; verified live
  while ocean fishing): an action on a **frenzied** ocean school
  (`extraction_recipe_desc.spawned_placeables`, 0.1–0.26% per action)
  spawns a **placeable owned by the player** (`visible_to_others` false)
  7–9 tiles away, so the existing `placeable_state` / `placeable_desc` /
  `placeable_growth_timer` queries (plants) already carry it; tag
  `Ocean Fishing Fish` (`placeables::ESCAPED_FISH_TAG`; excluded from plants). Its
  growth timer is the **despawn time** (30s for the first, 120s after).
  Catching it ("Fish" interaction, `placeable_interaction_desc`
  `on_destroy_outcomes` 50/50) spawns the next one 10–15 tiles away, in
  the same transaction as the delete. The chain per tier (prefix =
  tier: Briny T1, Muddy, Greenhorn, Azure, Rocky, Vibrant, Mossy, Murky,
  Abyssal, Divine T10), with what each awards: Fleeing Fish → Clever
  (uncommon), Scattering Swimmers → Determined (rare), Wandering
  Waterlife → Quick (epic), Fishy Fugitives → Impressive (legendary),
  The … One That Got Away → The X That Got Away (mythic) + a knowledge
  item (rarity default). The placeable's own rarity (1, 2, 4, 5, 6)
  isn't the reward's, so the reward is looked up:
  `placeable_interaction_desc` (fixed join on owned placeable types, see
  Placeables; output_item_stacks, column 6) → lookup `item_desc WHERE id
  = …` (only for escaped fish's interactions) (rarity, column 11; enum default,
  common, uncommon, rare, epic, legendary, mythic). The hub merges all
  regions (`NetEvent::Placeables`). Other players' escaped fish are
  theirs (seen live: same region, other owners).
- **Contribution / DPS meter** (`Feed::fights`, see DPS meter): fixed
  `SELECT c2.* FROM contribution_state c2 JOIN contribution_state c ON
  c2.enemy_entity_id = c.enemy_entity_id WHERE c.player_entity_id =
  <player>` (self-join, accepted: every player's rows on enemies the
  character hit) and `combat_dimension_state` (dungeon rooms). Lookup
  while in an interior: `contribution_state JOIN mobile_entity_state ON
  enemy_entity_id = entity_id WHERE dimension = <player's>` (every fight
  in the room, so the boss is seen from the pull). Per enemy:
  `enemy_state` (column 5 = enemy_type sum; tag = `enemy_desc.enemy_type`)
  and `health_state`; per type `enemy_desc` (name 1, max_health 12); per
  player `player_username_state`. `Feed::health` / `position` read the
  player's row by id since these add other entities' rows. The hub
  merges by enemy, `NetEvent::Fights` on change.
- **Plant growth** (crops in `Feed::owned`): `placeable_growth_timer` =
  [scheduled_id, scheduled_at (sum: 0 Interval, **1 Time** = growth end),
  entity_id (the plant), growth_recipe_id] is public and gives the
  **exact** end per growing plant (verified: timer → `placeable_growth_desc`
  `[id, placeable_id, time [min, max], outcomes, …]` → outcome = the
  "Grown …" placeable). `placeable_growth_desc` (by placeable_id) is also
  subscribed for the estimate fallback while a timer row is missing.
  (`growth_state.end_timestamp` was empty for crops; no longer used.)
- **Private** (subscribe error): `passive_craft_timer`, so passive end times
  are still start + recipe duration. Processing crafts run in parallel slots
  (`slot = some(n)`); a `Queued` craft is shown without an end time until it
  turns Processing. No Queued rows were seen in region 14 (51,769 rows:
  47,933 complete, 3,836 processing).
- Crop growth start isn't stored; it's recorded when a plant is seen
  switching to `Growing …` live, for the `~` estimate (start + catalog
  duration) when there's no timer row.

### Relay HTTP API — `src/net/api.rs`

`https://relay.bitcraftsync.app` (JSON, no auth; described in its
`/llms.txt` and `/openapi.json`). The relay asks clients to cache for a
minute and not poll in a loop.

| Endpoint | Used for |
|---|---|
| `GET /player?name=<text>` | Player search: case-insensitive substring on username across all regions, **no limit** (400+ for "to"). Results: `entity_id` (string), `username`, `region`, `signed_in` (online dot), `last_active_timestamp`. Re-ranked client-side (exact, prefix, rest; alphabetical within) and cut to `api::SEARCH_LIMIT` = 50; the UI hints to type more at 50. ≥ 2 chars. |
| `GET /health` | `sources` map: `global` + `idc-<N>` per mirrored region (port, connectivity). Region list for the hub. |

Not used: `/player/<id>` (same fields as a search result; the websocket
has them live), `/player/<id>/crafts`, `/claim/*`, inventories, etc.

### Data decisions

- **Max stamina / satiation / health**: relay `character_stats_state`
  (1 = max stamina, 19 = max satiation, 0 = max health). Until it
  arrives: highest stamina seen in the last 10 minutes (current value
  always included, since updates stop at full). No cache across
  launches anymore (loading waits for the relay).
- **"Stamina full" / "ready"** is only trusted with the relay max; the fallback
  estimate equals the current value while regenerating, so any fraction of it
  would look reached. Without the API max, only the no-regen rule applies.
- **XP gain** = any skill's quantity increased vs the previous update. Last
  skill = skill with the largest increase in that update. (Observed: XP the
  user expected as Forestry arrived as skill 12 = Fishing; ids follow
  BitJita's `skillMap`, the source of the hardcoded `skill.rs`.)
- **Craft time left is a rough estimate** (user request, after an exact
  rate-based ETA had been removed as too inaccurate / flickery). Shown
  only for the current craft in the floating windows (normal: `65% ·
  12m` next to the name; compact: `12m left` inside the bar) and the
  main window card's status line. `Craft::eta_left`, two cases:
  - **Fits in the current stamina** (stamina refills = `0x`, see below;
    user request): no rest is ahead, so time left = progress left /
    **working pace** (`working_rate`: steps between the player's own
    progress samples at most 10s apart (`WORK_GAP`), last 5 min, ≥ 3
    steps; rests and the first action after one left out). User report:
    the average with rests said 2–3 min for 30s of work. Recomputed on
    every render (shown coarse, so it doesn't flicker); holds while
    paused.
  - **Otherwise** (refills needed, or stamina cost not measured yet):
    rate = the player's **own** progress (`mark_worked` samples) over
    the last 5 min (`ETA_WINDOW`; includes rests, so it's the real
    pace with refills, not the swing speed), needs ≥ 3 samples over ≥
    20s. Stored as an **end time** that counts down; a new estimate
    replaces it only when it differs by more than 20% of the time left
    (min 30s), so it doesn't jump with every action. Shown coarse, without `~` (user: being an estimate is
  implied) (`types::rough_duration_string`: `<15s`, `<30s`, `<1m`,
  minutes under 10m, 5-minute steps under an hour, 15-minute steps
  after). Hidden when not worked on for 5 min. Percent done is still
  rounded down so it never shows 100% early. Badges' hover text and the
  popup's craft rows have no time left.
- **Stamina refills** (user request): next to the craft time left (same
  places: normal `65% · 12m · 1x`, compact `12m left · 1x` in the bar,
  main window card), how many times the player has to refill stamina to
  finish the current craft: `0x` = the current stamina is enough, `1x` =
  one full bar more, etc. (`Craft::stamina_refills`: needed = progress
  left × stamina per progress; refills = ceil((needed − current) / max)).
  Stamina per progress is **measured**, not from the recipe
  (`crafting_recipe_desc.stamina_requirement` is per action, and progress
  per action depends on tool power and crits): stamina changes within 3s
  of the player's own progress samples on that craft (last 5 min), over
  the progress made (`stamina_per_progress`; rests and other work have no
  samples nearby, so they don't count; scaled n/(n−1) because the first
  sample's own action is spent but not in the measured progress). Same
  data requirement as the time estimate; hidden when not worked on for
  5 min. Assumes every refill is a full bar; regen between actions is
  netted in.
- A craft is **active** if it progressed in the last 30s; otherwise "Paused".
- **Finished crafts stay listed until collected** (user report: they
  didn't show). The relay keeps a finished craft's
  `progressive_action_state` row until it's collected; `CraftTracker::update`
  used to drop completed crafts (a leftover from BitJita's REST, which
  stopped listing them). Now they show as "Done" (green badge) until the
  row disappears. One already finished when first seen (app start) isn't
  a "Craft finished" notification.
- **Own progress** (user report: a thread craft showed as the current
  activity while they were chopping a tree; others can work on your
  craft). `progressive_action_state` has no "who" column, so progress
  counts as the player's only if they **gained XP in the recipe's skill**
  (`crafting_recipe_desc.experience_per_progress`, column 12 →
  `CraftInfo::skill`) within 5s of it (`model::OWN_PROGRESS_WINDOW`;
  `Model::attribute_crafts`, run after craft and after XP updates, since
  either can arrive first). Own progress (`Craft::worked_at`,
  `CraftTracker::mark_worked`) drives everything "current activity": the
  label's craft percent, the floating window's craft line, the Activity craft
  rules (`last_worked`) and gather-vs-craft. Any progress
  (`last_progress_at`) still shows in the crafts list and badges (it is
  progressing). Limit: someone else's progress while the player gains XP
  in the same skill elsewhere counts as the player's. Recipes without XP
  count as own. **Latest action wins** (user report: after helping
  someone's craft and starting their own, the floating window's craft
  bar flipped between the two, since the other player kept progressing
  theirs while the player gained XP in the same skill): when the
  player's latest `player_action_state` row (any layer, newest start)
  has the building + recipe of a tracked craft (`CraftInfo::targeted`),
  only that craft can get the player's progress
  (`CraftTracker::unattributed`); otherwise the XP rule decides alone.
- **Passive craft done** = reported complete **or** computed end time
  passed (start + recipe `time_requirement`; `passive_craft_timer` is
  private). Duration doesn't account for speed bonuses, so it's an
  estimate.
- **Crop lifecycle** (same for all 132 crop placeables in the catalog):
  `Planted …` → *Fertilizer* action (e.g. 3× Basic Fertilizer) →
  `Fertilized Planted …` → *Water* action (1× Water Bucket) →
  `Growing …` (timer) → `Grown …` → *Harvest*.
- **Stage detection** (`PlantTracker::stage`): name prefix: `Grown `,
  `Growing `, `Fertilized Planted ` (needs water), `Planted ` (needs
  fertilizer). Non-crops → None. Grouped by tier.
- **Time left**: relay `placeable_growth_timer` (exact). Fallback
  estimate when a plant has no timer row = seen-switching-to-growing +
  catalog growth duration (max), marked `~`.

## Project settings

- **Build/run**: `cargo run --release` (tray), `cargo run -- --open` (also
  open the panel), `BITCRAFT_DEBUG=1` (log label/status changes and
  notifications to stderr; the only way to observe the app without a
  screen), `BITCRAFT_NO_NOTIFY=1` (suppress notifications). `cargo test` for
  the core rules and date parsing.
- **Settings file**: `characters` (per character: `user_id`, `username`,
  `muted`, `floating_window`, `floating_origin`, `floating_compact`),
  `sounds` and `escaped_fish` (per reward rarity: `uncommon` … `mythic`,
  default on), `drops` (`gem_geode`, `magnetic_rock`, `tree_seed`,
  `tree_stash`, `animal_lure`; default off; `muted`: kinds without
  sound), `dungeon_range` (small hex tiles, 0 = off, default 1000),
  `dungeon_alert_lead` (seconds before a respawn, 0 = when it opens,
  default 10), `dungeon_hidden_tiers` (default none), `dungeon_runs`
  (default off), `dungeon_run_tiers` (default `[3, 7]`),
  `dungeon_run_players` (default 10), `sounds.dungeon_run` (default
  off), `hidden_sections` /
  `silent_sections` (floating window sections not shown / not notifying,
  by key: `plants`, `crafts`, `passive`, `trees`, `animals`, `traps`,
  `fishing`, `sifters`, `surveyors`, `other`; default none),
  `prospect_window` (open the prospecting window, default off),
  `prospect_map_turns` (its map turns with the character, default off),
  `prospect_timer` (search timer, default off), `prospect_times`
  (finished searches by search name: `{seconds, steps}`; a bare number,
  saved by the first version, reads as unknown steps),
  `minimap_overlay`
  (default off), `minimap_center` / `minimap_radius` (the game minimap's
  place; absent = estimated), `minimap_scale` (px per tile, calibrated),
  `dps_meter` (DPS meter in dungeons, default off), `dps_claim_only`
  (meter lists claim mates only, default off), `dps_show_threat` (meter
  shows threat instead of damage, default off), `cast_bar` (boss cast
  bar window, default on) / `cast_bar_origin`, `cast_bar_threat` (its
  threat bar, default on), `boss_room_players`
  (T7 boss room alert: other players in it, default 8),
  `threat_alert_percent` (threat alert, % of the top threat, default
  90) and `sounds.threat` (its sound, default off), `slayer_window`
  (default off), `slayer_targets` (`[{enemy_type, mobs, dens}]`),
  `slayer_origin`, `slayer_range` (rim arcs' max range, game units,
  default 500, `4294967295` = region), `slayer_text_size` (minimap
  labels, px, default 9), `traderun_window` / `traderun_minimap` /
  `traderun_alerts` (contract tracker auto-open, minimap drop-off,
  contract notifications; default on), `sounds.traderun_near` /
  `sounds.traderun_stopped` (default off), `traderun_route` (default
  on) / `traderun_route_mode` (default `balanced`), `overlays_with_game` (the game-only overlays
  hide while another app is in front, default on), per character
  `prospect_origin` / `dps_origin` / `traderun_origin` (window positions). An old `prospect_starts` key is
  ignored. The
  single-character format (`user_id`, `username`, `floating_window` /
  `info_window`, `floating_origin` / `info_origin` at the top level) is
  migrated into one character on load (`Settings::parse`, tested); old
  `cached_stats` / `food_buff_descs` keys are ignored. A field that
  doesn't read (wrong type) falls back to its own default rather than
  resetting every setting, and a file that doesn't fully read is first
  copied to `settings.json.bak` (the next save would replace it).
  `<config dir>/bitcraft-tracker/settings.json` (macOS
  `~/Library/Application Support`, Linux `~/.config`, Windows `%APPDATA%`).
- **GPUI** 0.2.2 with `runtime_shaders`: Metal shaders compile at runtime,
  so building on macOS doesn't need Xcode's Metal toolchain (it wasn't
  installed).
- **TLS**: rustls with the **`ring`** provider, installed at the top of
  `main` (reqwest uses `rustls-no-provider`). With both ring and aws-lc
  compiled in, rustls panicked on the first connection ("Could not
  automatically determine the process-level CryptoProvider"); ring also
  builds on Windows without cmake/NASM. Keep `aws-lc-rs` out of the tree
  (`cargo tree -i aws-lc-rs` should find nothing).
- **Tray**: `tray-icon` without default features; on Linux the `ksni`
  (D-Bus StatusNotifierItem) backend, so no GTK. Works on KDE, XFCE, etc.;
  GNOME needs the *AppIndicator and KStatusNotifierItem* extension. Tray
  events are forwarded through `TrayIconEvent::set_event_handler` into an
  async channel (wakes GPUI immediately). Click coordinates are physical
  pixels → divided by `platform::scale_factor()`.
- **Dev profile** has no debug info and no incremental cache to keep
  `target/` around 2 GB (the dev machine had only a few GB of free disk).
- **Platform requirements**: Windows needs the MSVC toolchain; Linux needs
  GPUI's libs (Vulkan, xkbcommon, wayland/X11, fontconfig), e.g.
  `sudo apt install libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan1 libfontconfig-dev libasound2-dev`
  (`libasound2-dev`: ALSA, for rodio's sound output).
- **Releases** (`.github/workflows/release.yml`): pushing a tag `vX.Y.Z`
  builds on GitHub runners and publishes a GitHub release. Bump
  `version` in `Cargo.toml` first; the workflow fails if the tag doesn't
  match (otherwise the update check would compare against the wrong
  version and always say "update available"). Artifacts:
  - Windows: zipped `.exe`. Release builds use the `windows` subsystem
    (`main.rs`), so there's no console window. Unsigned: SmartScreen
    warns (*More info → Run anyway*).
  - macOS: zipped **`.app` bundle**, universal (arm64 + x86_64 via
    `lipo`), `Info.plist` from `packaging/macos/` (bundle
    id `com.github.tortlewortle.bitcraft-tracker`). A bundle rather than a
    bare binary so notifications come from our app, not Terminal (see
    Notifications). Ad-hoc signed only (no Apple Developer account), so
    Gatekeeper blocks the first launch: *System Settings → Privacy &
    Security → Open Anyway*, or `xattr -dr com.apple.quarantine`.
  - Linux: `.tar.gz` with the binary, built on `ubuntu-22.04` (older
    glibc → runs on more distros). Users need the runtime libs listed
    below.
  **Nightly** (user request; same workflow): a `schedule` run at 03:00
  UTC (default branch only, GitHub's rule) or a manual *Run workflow*
  builds the default branch and replaces the single **`nightly`
  pre-release** (old release + tag deleted, new one tagged at the built
  commit). The `check` job skips scheduled runs when the `nightly` tag
  already points at HEAD (no changes since the last nightly); manual runs
  always build. Files are named `bitcraft-tracker-nightly-<yyyymmdd>-<sha7>-<platform>`
  (tag releases keep `bitcraft-tracker-<version>-<platform>`); the macOS
  `Info.plist` still gets the `Cargo.toml` version. Notes list the commits
  since the previous nightly. The update check uses `releases/latest`,
  which **excludes pre-releases**, so nightlies never show as "Update
  available".
  Repository: `TortleWortle/BitCraftBar` (`Cargo.toml` `repository`).
- **App icon** (user's logo, `packaging/logo.png`, 1024×1024, a hexagon
  on transparent): `packaging/make_icons.sh` (macOS only) generates
  `packaging/macos/AppIcon.icns` (copied into the `.app` by the release
  workflow, `CFBundleIconFile` in `Info.plist`) and
  `packaging/windows/app.ico` (16–256 px, PNG entries), both committed;
  rerun it after changing the logo. **macOS**: the logo sits on a dark
  brown rounded square (`MAC_BG`, Apple's 824 px grid): since macOS 26
  an icon that isn't a rounded square is shrunk onto a gray tile
  (checked: the bare hexagon got one, the rounded square didn't).
  **Windows**: `build.rs` embeds the `.ico` as icon resource **1**
  (`embed-resource`), the id GPUI loads for its window class, so it's
  the `.exe`'s, title bar's and taskbar's icon; not built locally (no
  `rc.exe` on macOS), first checked by the release workflow. **Linux**:
  none (the tarball has no `.desktop` file). The tray icon is separate
  (drawn status ring, see Tray icon).
- **Vendored `xattr` patch** (`vendor/xattr`, `[patch.crates-io]`): gpui
  0.2.2 → `zed-async-tar` → `xattr 0.2.3` uses `libc::ENOATTR`, which
  libc 0.2.19x no longer exports on Linux, so the Linux build failed
  (first release run). The copy uses `ENODATA` on Linux (same value),
  and `u32` instead of the deprecated `libc::uint32_t` on macOS.
  Pinning an older libc wasn't possible (tokio/mio need the new one).
  Drop the patch once gpui stops pulling xattr 0.2.
- **Future-incompat notice silenced** (`.cargo/config.toml`,
  `[future-incompat-report] frequency = "never"`): `block 0.1.6` and
  `proc-macro-error2 2.0.1` (both via gpui 0.2.2) printed it on every
  build/run; not fixable on our side. Remove once gpui drops them.
- **Update check** (`net::check_updates`, user request): at startup and
  every 12h, `GET api.github.com/repos/<repository>/releases/latest`
  (repository = `Cargo.toml` `repository`; latest skips drafts and
  prereleases). If its tag is newer than `CARGO_PKG_VERSION`
  (`core::version::is_newer`), the popup shows *Update available vX.Y.Z*
  with a *Download* button that opens the release page. **Popup only**,
  no notification (user choice). The main window's sidebar also has
  the *Update available* row, and while no update is known a **Check
  for updates** button (user request; `Command::CheckUpdates` →
  `Outgoing::UpdateChecked`, `AppState::update_check`): "Checking…",
  then "Up to date (vX.Y.Z)" or "Couldn't check, try again later"
  **above** it (user request: below it, the buttons jumped; the
  sidebar's bottom block grows upward, so above keeps them in place), or the *Update available* row replaces it. No self-update: replacing a running
  `.exe` / `.app` has edge cases, and a link covers it. Errors (offline,
  no releases yet, rate limit: 60/h unauthenticated) are silent; logged
  with `BITCRAFT_DEBUG=1`.
- **Verified on macOS only** (live data, panel, notifications). Windows and
  Linux haven't been built or run yet; cross-checking Windows from macOS
  fails in `ring`'s build script (needs an MSVC C toolchain).

## Known limitations / ideas

- **Action bar removed** (user: "flickery and not too useful"). The info
  window had a bar for the in-game action (gathering, crafting, …) from
  relay `player_action_state` = [auto_id, chunk_index, entity_id,
  start_time, duration, target, recipe_id, action_type (34-variant sum,
  schema order: None, Attack, DestroyPaving, StationaryEmote, Extract, …,
  Craft = 20, …), layer (Base / UpperBody), …]. Between actions the row
  goes idle, so it blinked on and off with every gather (an empty bar in
  between didn't help enough). start_time/duration units differ per row
  (seen: Base start in µs, UpperBody in ms). The gather bar that came
  later (see Gathering section) uses the target resource instead, held
  for 30s after the last hit, so it doesn't blink.
  rows disappear. `resource_depleted_event` isn't replicated by the relay.

- **Food via REST** (`players/<id>/buffs`) was tried in the Swift app and
  removed: BitJita doesn't keep buffs up to date.
- Skill names are hardcoded from BitJita's old `skillMap`; the relay's
  `skill_desc` (global database) could replace them. Its
  `icon_asset_name` is a code point in the game's icon font (Forestry =
  U+FFEA), not an image: the skill icons are that font's glyphs as SVGs
  (`assets/icons/skills/<id>.svg`), so a new skill needs its glyph added
  there and in `src/assets.rs`.
- Passive crafts: whether crafts in one building queue (end times would need
  chaining) is unverified; only Processing (parallel slots) and Complete were
  seen.
- Skill names are hardcoded; unknown ids show as "Skill N".
- Warning color is orange; the user has called it "yellow". Changing it
  affects every warning (Resting, Connecting…, Craft finished).
- The tray label on macOS is single-colored plain text (the Swift app colored
  issues by severity). Coloring would need rendering the text into the icon
  image.
