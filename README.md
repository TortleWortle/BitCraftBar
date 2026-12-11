# BitCraft Tracker

A tray / menu bar app for [BitCraft](https://bitcraftonline.com) that shows
whether your characters are still doing something useful while you're AFK
crafting or gathering. It also has optional always-on-top overlays for
playing: prospecting, traderunning, slayer tracking and dungeons.

Built in Rust with [GPUI](https://gpui.rs) for macOS, Windows and Linux.
It's a fan-made tool, not affiliated with Clockwork Labs.

## Features

- **Tray status**: a ring colored by overall status around a stamina pie,
  with a label such as `Leatherworking 22% — T2 grown · Resting` (the
  tooltip on Windows/Linux). Tracks several characters and follows the one
  with the worst status.
- **Popup panel**: stamina, food, satiation, XP, the resource you're
  gathering, crafts, passive crafts, plants and nearby dungeons.
- **Floating window** per character: a small always-on-top card with your
  current work, bars and badges for every tracker. It has a compact layout
  with in-game-style XP drops.
- **Trackers**: crafts (your own and ones you help with), passive crafts,
  crops, trees, animals, traps, fishing traps, sifters, surveyors and market
  orders waiting to be collected.
- **Notifications and sounds**: going idle, craft finished, out of food,
  resource depleted, trade requests, plants grown, placeables ready, escaped
  fish, drops (geodes, tree stashes, …), dungeon respawns and big dungeon
  groups. Each one can be switched off, and characters can be muted.
- **Prospecting**: estimates where the next step is, with a map window, a
  search timer and an overlay on the game's minimap.
- **Traderunning**: a contract tracker that opens while you carry a
  shipment. It shows the way to the drop-off, a planned route over terrain
  (roads, water, your mount) and the contract's time left.
- **Slayer**: the nearest monsters and Jakyl dens of the kinds you pick, in
  a window and on the minimap.
- **Dungeons**: a DPS / threat meter, a boss cast bar, room clear progress,
  boss room alerts and the T7 boss's Defenseless timing.

Everything is set up in the main window, which opens at launch. Closing it
quits the app.

## Data

All game data comes from the community read-only SpacetimeDB mirror
[relay.bitcraftsync.app](https://relay.bitcraftsync.app). You don't need an
account or a game token: characters are added by searching for their name.
The relay is unofficial, so if it's down the app shows stale data and says
so.

## Install

Download the latest build from
[Releases](https://github.com/TortleWortle/BitCraftBar/releases). The
**nightly** pre-release is built from `main` every day that has changes.
Running builds show *Update available* when a newer release is out.

The builds aren't code-signed:
- **macOS**: universal `.app`. On the first launch use *System Settings →
  Privacy & Security → Open Anyway*.
- **Windows**: `.exe`. SmartScreen warns: *More info → Run anyway*.
- **Linux**: binary in a `.tar.gz`. It needs the runtime libraries listed
  under Build.

Only macOS is regularly used. Windows and Linux builds are produced but
mostly untested; issues are welcome.

## Build

```sh
cargo run --release            # tray icon; click it for the panel
cargo run --release -- --open  # also open the panel at launch
BITCRAFT_DEBUG=1 cargo run     # log status / label changes and notifications
BITCRAFT_NO_NOTIFY=1 cargo run # no desktop notifications
cargo test                     # status rules and data parsing
```

Requirements:
- **macOS**: nothing extra. Shaders are compiled at runtime, so you don't
  need Xcode's Metal toolchain.
- **Windows**: the MSVC toolchain (Visual Studio Build Tools).
- **Linux**: GPUI's and the audio output's libraries, e.g. on Debian/Ubuntu:
  `sudo apt install libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan1 libfontconfig-dev libasound2-dev`.
  The tray uses StatusNotifierItem (no GTK). It works on KDE, XFCE and
  similar; GNOME needs the *AppIndicator and KStatusNotifierItem* extension.
  Without a tray the panel opens as a window.

Settings are stored in `<config dir>/bitcraft-tracker/settings.json`
(macOS `~/Library/Application Support`, Linux `~/.config`, Windows
`%APPDATA%`).

## Releasing

Bump `version` in `Cargo.toml`, commit, then tag and push:

```sh
git tag v0.2.0 && git push origin v0.2.0
```

GitHub Actions builds all three platforms and publishes the release. See
[`docs/releases.md`](docs/releases.md).

## Contributing

Behavior, status rules, data sources and design decisions are documented
in [`AGENTS.md`](AGENTS.md), with one file per feature in [`docs/`](docs/).
Update the relevant one in the same change as the code.
