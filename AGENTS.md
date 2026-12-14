# BitCraft Tracker

> **Keep this file and `docs/` current and compact.** A change to
> behavior, data sources, status rules, UI layout or settings updates its
> section (here or in its doc) in the same change. To reverse a decision,
> edit it; don't add a contradicting note. Record what the code can't
> tell you: the *why*, gotchas, and relay facts checked live. Column
> numbers belong in `src/net/relay/tables.rs`, setting keys and defaults
> in `src/settings.rs`, sound shapes in `src/sound.rs`. Don't copy them
> here. A new feature gets its own `docs/<feature>.md` and a line in the
> index below.

## Docs

Read the doc before working on its area; each one records the decisions,
relay facts and unverified points behind that code.
- `GLOSSARY.md`: the project's domain terms (region, region feed, hub,
  merge rule, player region …). Use them; add new ones there.
- `docs/ui.md`: tray icon and label, popup panel, badges, main window
  pages and character cards, floating window (normal / compact), market
  orders. (`tray.rs`, `ui.rs`, `main_window.rs`, `floating.rs`,
  `core/badges.rs`)
- `docs/relay.md`: anything that reads or subscribes to relay data:
  connection, regions, fixed set vs lookups, wire format gotchas,
  per-table facts, HTTP API. (`net/`)
- `docs/placeables.md`: placeable sections (trees, animals, traps …),
  their stages and alerts, drops. (`core/placeables.rs`, `core/drops.rs`)
- `docs/prospecting.md`: step estimate, prospecting window and map,
  search timer, sound cues. (`core/prospecting.rs`, `prospect_window.rs`)
- `docs/minimap.md`: the overlay over the game's minimap, placement,
  scale calibration, calibration window, roads layer.
  (`minimap_window.rs`, `minimap_controls.rs`, `core/minimap.rs`)
- `docs/slayer.md`: monster kinds, dens, slayer window, minimap layer.
- `docs/traderun.md`: shipments, contract tracker, route planner,
  terrain, traderun alerts.
- `docs/dungeons.md`: nearby dungeons and respawn alerts, dungeon runs,
  the T7 dungeon profile (boss weakness, boss room alert).
  (`core/dungeons.rs`, `core/dungeon_run.rs`)
- `docs/dps-meter.md`: DPS meter, room lines, windups, cast bar, threat
  bar and alert. (`core/combat.rs`, `dps_window.rs`, `cast_window.rs`)
- `docs/releases.md`: tagging a release, nightly builds, update check,
  app icon.

**Conventions**
- Nearly every feature, default and threshold here was the user's request
  or choice. Treat them as decided: ask before "improving" one.
- **Unverified** / **not seen on screen** = built and unit-tested only.
  Keep the flag until the user confirms it works.
- Only **macOS** has been built and run. Windows/Linux code paths are
  untested (cross-building Windows from macOS fails in `ring`'s build
  script).

## What it is

A tray / menu bar app (macOS, Windows, Linux) in Rust + [GPUI](https://gpui.rs)
0.2.2. It shows the status of the user's **BitCraft** characters (several
at once), answering "is my character still doing something useful?"
while they AFK-craft or gather. Status lives in the tray icon and its
popup; settings in the **main window**; there are optional always-on-top
**overlay windows** (floating, prospecting, minimap, DPS meter, cast bar,
slayer, traderun).

**One data source, no fallbacks**: the community read-only SpacetimeDB
relay `relay.bitcraftsync.app` (see `docs/relay.md`). The user's words: "one
source of truth, a half functioning app is unpredictable". BitJita
fallbacks existed once and were removed; don't re-add any.

It started as a macOS SwiftUI app, was ported here for Windows/Linux, and
the Swift app was deleted.

## Multiple characters

Each tracked character has its own `Model` in `AppState::characters`
(order of `settings.characters`). You add one with the main window's
search and remove it with ✕ on its card (`Command::Untrack`). When only
one character fits ("worst status, one popup"):
- **Tray**: follows the worst-status character (`ui::tray_index`;
  loading counts as warning; ties go to the first). The label is prefixed
  with its name (`Bob: No food`) only when more than one is tracked.
- **Popup**: shows one character, with a switcher of pills (dot + name).
  It opens on the tray's character and resets to it when closed.
- Notifications are titled `<name>: <event>`. With no characters the
  tray says "No character".

## Status rules

Green = healthy, orange = warning, red = alert; overall = worst report.
**Red is reserved for real problems** (no food, low satiation, offline,
disconnected). Idle is orange but still notifies. The rules live in
`src/core/trackers.rs` (`ActivityCheck::evaluate`,
`SatiationTracker::report_current`) and `Model::evaluate` (Player,
Connection). **Add a test when changing a rule.**

| Source | Condition | Status | Message |
|---|---|---|---|
| Activity | moved in the last 10s, unless XP was gained after the last move | healthy | Active |
| Activity | last action was a craft and it completed | warning | Craft finished |
| Activity | counting XP | healthy | Gaining experience |
| Activity | stamina "ready" (relay max known) | warning | Idle: stamina full / above N% (Craft idle (N%) for an unfinished craft) |
| Activity | stamina regenerating | warning | Resting |
| Activity | last action an unfinished craft, no XP, no regen | warning | Craft idle (N%) |
| Activity | no XP, no regen in 10s | warning | Idle: no XP, no regen |
| Activity | nothing received yet | warning | No XP or regen yet |
| Satiation | ≤ 15 | alert | Low satiation (N) |
| Food | regen buff active / none | healthy / alert | Nm Ss left / No food |
| Player | signed in / out | healthy / alert | Online / Player offline |
| Connection | all regions live / connecting or "still loading" / one disconnected / all refused | healthy / warning / alert / alert | Connected / Connecting… / Disconnected / Relay unavailable |

Activity rows are checked top to bottom. Messages are short because they
go in the label.

- **Active**: moving means the player is at the keyboard
  (`Model::update_position` → `moved_at`; `ActivityCheck::move_window`
  10s). Going idle **straight from Active** is quiet (no notification,
  no idle sound; `Model::idle_after_moving`): the player stopped by
  walking away.
- **Counting XP** = XP in the last 20s *and* stamina hasn't regenerated
  since: XP while regenerating is improbable.
  - "Regenerated" = **2+ stamina increases after the XP without spending
    in between** (`ActivityCheck::rest_ticks`,
    `StaminaTracker::regen_ticks_since`). One tick isn't enough: stamina
    ticks up between craft actions, which flashed "Craft idle" while
    crafting.
  - It's checked before Resting, so "Gaining experience" shows as soon as
    XP arrives.
- **Regenerating** = stamina went up in the last 10s and hasn't gone
  down since (`StaminaTracker::is_regenerating`). Spending ends it at
  once.
- **"Ready"** (`ActivityCheck::ready_fraction`, by last skill): full
  stamina by default, **20% for Fishing**. Use `Skill` variants, not raw
  ids. It's only trusted with the relay's max stamina, since the fallback
  max equals the current value while regenerating.
- **Craft rules**: "last action was a craft" = `CraftTracker::last_worked`
  (the player's own progress, see Data decisions) progressed at most 5s
  before the last XP gain. Later XP means they moved on.
- **No low-stamina warning**: running out is exactly when you rest, so it
  only duplicated "Resting".
- **Food**: only the "Food Regen" buff counts (every food gives one).
  Reported only once the relay delivered buffs and the food buff types.
- **Offline** (`player_state.signed_in`; no row yet = online): Player
  goes red "Player offline" and notifies.
  - Activity, Satiation and Food are **cleared** while offline (idling
    offline isn't a problem). Coming back is then a "first report", so it
    never notifies.
- **Connection**: the worst region wins (`net::overall_state`); regions
  refusing for good are ignored. It reports healthy (rather than
  clearing) so a later disconnect is a transition and notifies.

## Notifications and sounds

**Notifications**: `notify-rust` from a thread (`src/notifier.rs`),
titled `<name>: <event>`.
- **macOS**: notifications must be sent "as" an app bundle;
  `notifier::init()` sets ours, or Terminal's under `cargo run`. Unset,
  `mac-notification-sys` looks for an app called "use_default" and pops
  up a "Where is use_default?" dialog that steals focus.

**Sounds**: synthesized chimes (`src/sound.rs`, no sound files), played
with rodio (no default features) on a short-lived thread.
- Volume: 20 segments, Test button.
- Each sound checkbox is off by default and applies to every character.
  A character's **Mute** silences just that one.

**One pipeline** (`alerts::Alert`): the model emits an `Alert`, which has
an optional notification, an optional sound and an `AlertKind` naming
the setting that switches it (`Always`, `EscapedFish`, `Drop`,
`DungeonRespawned`, `Section`, `Traderun`).
- `Model::emit` drops every alert **while the character is loading**.
  That's one gate; state like "already alerted" sets still updates.
- `AppState::flush` hands each character's alerts, and the app's own
  (dungeon runs), to `alerts::Dispatcher`, then plays and shows the
  `Effect`s it returns. No other code calls `sound::play` /
  `notifier::notify` for an alert.
- The dispatcher asks `AlertKind::allowed(settings, sound)`. A kind's
  setting switches the notification and its sound together. Other sounds
  use their checkbox (`SoundSettings::enabled`).
- Then Mute: a character's silences its sounds only (notifications still
  show); the app's alerts are silent only when every character is muted.
- And the dungeon dedupe: one respawn alert per dungeon however many
  characters see it, within 60s of its last alert (repeats restart the
  window; switched-off alerts count too). Tested in `alerts.rs`.

| Event | Rule | Sound |
|---|---|---|
| Error state | a source turns alert from a known non-alert status; not on its first report; **5 min cooldown per source**; alert → alert is silent | out of food (Food only) |
| Went idle | Activity turns idle (`ActivityCheck::is_idle`) from a known non-idle message, not straight from Active; 5 min cooldown | idle sound only with stamina > 90% (`model::IDLE_SOUND_STAMINA`), once each time it becomes true |
| Craft finished | once per craft, when progress reaches the total | checkbox |
| Passive craft finished | its computed end passes or it's reported complete; one notification per check; **debounced**: waits while another craft of the same item ends within 20s (`PASSIVE_BATCH_GAP`; bulk starts finish 5–10s apart); finished-on-first-list is silent | – |
| Plants grown | per tier: growing drops to 0 and grown rose; debounced like passive crafts (`PlantTracker::tick`; an end more than 20s past doesn't hold it); not on first list | – |
| Placeable ready / animals need care | `docs/placeables.md` | – |
| Resource depleted | gather target's health reaches 0 or a fishing timer runs out (`Gather::is_dead`); once per resource, only while still worked on, and **only with stamina above 20%** (`GATHER_ALERT_STAMINA`; below it the player rests anyway). Suppresses the idle alert for 60s. | checkbox |
| Trade request | a new `trade_session_state` row with the character as acceptor, status offered; once per session; not on first list. **Unverified live.** | checkbox |
| Escaped fish | a new owned "Ocean Fishing Fish" placeable (`docs/relay.md`); each fish in the chase alerts; switched **per reward rarity** (Fishing page, all on) | always with it |
| Drop / lure expired | `docs/placeables.md` | per card |
| Dungeon respawning / respawned | a dungeon passing the filter (range, tiers) is within the lead time of its respawn (`DungeonTracker::due`), else when it goes collapsed → open (`DungeonTracker::update`); once per collapse; only while online; not on first list | always with it |
| Boss room (T7) | `docs/dungeons.md` | checkbox |
| Contract ending / expired | `docs/traderun.md` | – |
| Dungeon run | `docs/dungeons.md` | checkbox |

Sound-only cues with their own checkboxes: prospecting on the spot /
step found, T7 boss defenseless, threat alert, traderun near / stopped.

## Architecture

```
src/main.rs          GPUI app, tray click → popup, watchers (outside clicks,
                     game focus, minimap clicks)
src/ui.rs            AppState (characters, settings, tray, popup, search,
                     flush) + popup Panel
src/main_window.rs   main window pages, character cards, search
src/overlay.rs       shared overlay window code (see below)
src/floating.rs, prospect_window.rs, minimap_window.rs, minimap_controls.rs,
dps_window.rs, cast_window.rs, slayer_window.rs, traderun_window.rs
                     overlay windows
src/route_planner.rs traderun routes: terrain fetch + planning (background);
                     also the minimap roads' terrain fetch
src/terrain_cache.rs terrain on disk (24h), shared by routes and roads
src/model.rs         one character: events → trackers, loading/offline,
                     status, alerts, label text
src/alerts.rs        Alert, AlertKind, Dispatcher: which alerts sound and
                     show (settings, Mute, dungeon dedupe; tested)
src/platform.rs      native bits GPUI lacks (AppKit / Win32)
src/core/            no GPUI, no I/O, unit-tested: status, trackers,
                     badges, placeables, drops, prospecting, minimap,
                     slayer, traderun, route, dungeons, dungeon_run,
                     combat, skill, types, version
src/net/mod.rs       network thread: Command / Outgoing, the loop running
                     each character's region feeds
src/net/hub.rs       the hub: region feeds → NetEvents (merge, delivery
                     gate, player region; no I/O, tested)
src/net/api.rs       relay HTTP (search, /health), GitHub update check
src/net/relay/       one feed per region (docs/relay.md)
src/net/terrain.rs   one-off terrain downloads
src/tray.rs, notifier.rs, sound.rs, settings.rs, assets.rs (embedded SVGs)
```

**Data flow is one way**:
- The network thread sends `net::Outgoing` (per-character events tagged
  with the user id) over an `async_channel`. A GPUI task hands each event
  to its character's `Model::handle`.
- Models produce `net::Command`s and alerts; `AppState::flush` forwards
  them and updates the tray.
- A 1s tick (`Model::tick`) re-evaluates time-based rules. Events for
  untracked characters are dropped.

### Key design decisions

- **Status is decoupled from data**: `StatusMonitor` knows nothing about
  XP or stamina. Sources call `monitor.report(source, status, message)`.
  Rules combining sources get their own check (`ActivityCheck`). Add a
  warning by adding a source.
- **Core has no GPUI or I/O** (`src/core`), so rules are unit-testable.
- **Reconnect** per region feed (`relay::run`): exponential backoff 1s →
  30s. A ping every 15s; one still unanswered at the next tick fails the
  connection (catches dead sockets after sleep / Wi-Fi switches). There's
  no wake or network-change handling.
- **Loading** (`Model::is_loading`): at launch and after adding a
  character, until every region has delivered (`NetEvent::RelayLoaded`),
  capped at 20s. The tray shows "Loading…", the panel "Loading <name>…",
  and no alerts fire.
- **Network per character**: `net::manager` runs one `track` task per
  character, each with its own hub: one websocket per region per
  character. Simple and isolated; sharing connections would cut that if
  the relay minds.
- **Popup window** (`WindowKind::PopUp`, under the tray icon, or above it
  when the tray is in the bottom half of the screen):
  - **It doesn't take focus** on macOS/Windows, so the game keeps the
    keyboard. macOS: a non-activating panel. Windows: `WS_EX_NOACTIVATE`
    (`platform::set_no_activate`).
  - With no focus-loss event, `main::watch_outside_clicks` polls the
    mouse buttons every 25ms (`platform::pressed_mouse_location`) and
    closes it on an outside press. Focus-loss closing is off there:
    AppKit made the panel key and resigned it right after opening.
  - Linux has no global mouse query, so there it takes focus and closes
    on focus loss.
  - A press that just closed it doesn't reopen it with the following
    click (400ms).
  - **Sized to content**: GPUI has no size-to-content or move API. The
    panel is measured after layout (`on_children_prepainted` →
    `fit_window`) and the native frame is set
    (`platform::set_window_frame`), keeping the tray-side edge fixed.
    GPUI's own resize on macOS keeps the bottom edge, which slid the
    popup under the menu bar. Taller than the screen → scrolls.
  - **Windows**: GPUI's bounds are the *client* area, inset by the
    invisible resize frame (~8px left / right / bottom, 1px top on Win
    11), while `SetWindowPos` places the outer window. `set_window_frame`
    converts with the live offsets (`GetWindowInfo`); without that every
    resize crept the window right.
  - Overlays resize with `platform::resize_keeping_top_left`
    (`overlay::Fit`), reading the corner from the native window: GPUI's
    macOS bounds are relative to the window's own screen.
- **Overlay windows share `src/overlay.rs`**: `open` (PopUp, no focus,
  transparent, `make_overlay`), `origin` (saved position unless its
  display is gone), `remember_origin` (save after 500ms),
  `sync_per_character`, `card`, `sized_to_card` + `Fit`,
  `close_button`. A new overlay should use these; the windows used to be
  copies, and fixes had to be repeated.
- **Overlays only while the game is in front** (`overlays_with_game`, on
  by default):
  - Prospecting, minimap (and its calibration window), slayer, traderun,
    DPS and cast bar (`overlay::Shown::WithGame`) hide while another app is in front.
    Floating windows always show (`Shown::Always`, the user's choice).
  - This app in front counts as the game, so settings and calibration
    still see them.
  - `main::watch_game_focus` polls every 200ms (`platform::front_app`:
    macOS bundle id `com.ClockworkLabs.BitCraft`; Windows process
    `BitCraft.exe`, **unverified name**; Linux can't tell, so the
    setting isn't shown).
  - `overlay::set_hidden` hides and shows them natively
    (`platform::set_window_visible`, deferred), keeping view, size and
    position.
- **No tray available** (e.g. GNOME without AppIndicator): the panel
  opens as a window at startup. `--open` does that regardless.
- **macOS**: a regular app with a Dock icon; it used to hide from the
  Dock, and the user asked it to stop. A minimal app menu has Quit / ⌘Q
  (a GPUI `Quit` action).

## Data sources

Everything comes from `relay.bitcraftsync.app`: websockets per region
for all character data, HTTP for player search and the region list.
Terrain comes from the same websockets as one-off downloads. When the
relay is down, data is stale and the Connection report says so. Details:
`docs/relay.md`.

### Data decisions

- **Max stamina / satiation / health**: from the relay's stats. Until
  they arrive, the highest stamina seen in the last 10 min.
- **XP gain** = any skill's quantity rose; last skill = the biggest
  increase. Skill ids are hardcoded in `skill.rs` (from BitJita's old
  `skillMap`); unknown ids show as "Skill N". Skill icons are the game's
  icon-font glyphs as SVGs (`assets/icons/skills/<id>.svg`); a new skill
  needs its glyph there and in `src/assets.rs`.
- **Active craft** = progressed in the last 30s, else "Paused". Percent
  rounds down, so it never shows 100% early.
- **Own progress** (others can work on your craft): progress counts as
  the player's only with XP in the recipe's skill within 5s
  (`model::OWN_PROGRESS_WINDOW`, `Model::attribute_crafts`, run after
  both craft and XP updates).
  - **Latest action wins**: when the player's newest
    `player_action_state` row targets a tracked craft
    (`CraftInfo::targeted`), only that craft gets their progress
    (`CraftTracker::unattributed`). Otherwise the bar flipped between a
    helped craft and their own.
  - Own progress (`Craft::worked_at`) drives everything "current
    activity". Any progress still shows in lists and badges.
- **Craft time left** (rough; current craft only, in the floating
  windows and cards; `Craft::eta_left`):
  - **When the current stamina covers it** (0 refills), time left =
    progress left / **working pace** (`working_rate`: samples at most 10s
    apart, `WORK_GAP`; the last 5 min, at least 3 steps). The average
    including rests said 2–3 min for 30s of work.
  - **Otherwise**, the rate is own progress over the last 5 min
    (`ETA_WINDOW`, rests included), stored as an end time. It's replaced
    only when it differs by more than 20% (min 30s), so it doesn't jump.
  - Shown coarse, without `~` (`types::rough_duration_string`). Hidden
    after 5 min without work.
- **Stamina refills** (`Craft::stamina_refills`, `1x` next to the ETA):
  ceil((stamina needed − current) / max).
  - Stamina per progress is **measured** (stamina changes within 3s of
    own progress samples), not taken from the recipe, since progress per
    action depends on tool power and crits.
  - Scaled n/(n−1) for the first sample. Same data rule as the ETA.
- **Passive craft done** = reported complete, or computed end passed.
- **Crop lifecycle** (all 132 crops): `Planted` → Fertilizer →
  `Fertilized Planted` → Water → `Growing` (timer) → `Grown` → Harvest.
  `PlantTracker::stage` reads the name prefix.

## Project settings

- **Run**:
  - `cargo run --release` (tray); `cargo run -- --open` (also opens the
    panel).
  - `BITCRAFT_DEBUG=1` logs label/status changes and notifications to
    stderr: the only way to observe the app without a screen.
  - `BITCRAFT_NO_NOTIFY=1` suppresses notifications.
  - `cargo test` runs the core rules.
- **Settings file**: `<config dir>/bitcraft-tracker/settings.json` (keys
  and defaults in `src/settings.rs`).
  - A field that doesn't read falls back to its own default.
  - A file that doesn't fully read is first copied to
    `settings.json.bak`.
  - The old single-character format is migrated (`Settings::parse`).
  - A new file starts with the original user's character.
- **GPUI 0.2.2** with `runtime_shaders`: no Xcode Metal toolchain needed.
- **TLS**: rustls with **`ring`**, installed at the top of `main`.
  Having both ring and aws-lc made rustls panic on the first connection,
  and ring builds on Windows without cmake/NASM. `cargo tree -i
  aws-lc-rs` must find nothing.
- **Tray**: `tray-icon` without default features; Linux uses the `ksni`
  backend (no GTK; GNOME needs the AppIndicator extension).
  - Events go through `TrayIconEvent::set_event_handler` into an async
    channel.
  - Click coordinates are physical pixels → divide by
    `platform::scale_factor()`.
- **Dev profile**: no debug info and no incremental cache, which keeps
  `target/` around 2 GB (little free disk).
- **Linux deps**: `libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev
  libvulkan1 libfontconfig-dev libasound2-dev`. Windows needs MSVC.
- **Vendored `xattr`** (`vendor/xattr`, `[patch.crates-io]`): gpui →
  `zed-async-tar` → xattr 0.2.3 uses `libc::ENOATTR`, gone from libc on
  Linux. The copy uses `ENODATA` on Linux. An older libc can't be pinned
  (tokio needs the new one). Drop the patch once gpui stops pulling
  xattr 0.2.
- **Future-incompat notice silenced** (`.cargo/config.toml`): it comes
  from `block 0.1.6` / `proc-macro-error2` via gpui and can't be fixed
  here. Remove once gpui drops them.

## Known limitations

- **Action bar removed** (flickery): `player_action_state` goes idle
  between actions. The gather bar instead follows the target resource,
  held for 30s.
- The tray label on macOS is single-colored plain text. Coloring it would
  mean rendering the text into the icon image.
- The warning color is orange; the user calls it "yellow". Changing it
  changes every warning.
