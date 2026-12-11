# Placeables and drops

> Part of the project docs; the rules in `AGENTS.md` (keep current and compact, decided = user decisions, unverified flags) apply here too.

## Placeables

`src/core/placeables.rs`. Tracks crops plus "cages, sifters, trees,
animals etc.", each section switchable. Sections (`placeables::Category`,
one row each in `placeables::INFO`): Plants, Crafts, Passive, then the
categories below, by `placeable_desc` tag (`Category::from_tag`):

| Section | Tags | Cycle |
|---|---|---|
| Plants | `Farmed Crop` (`PlantTracker`), `Rice Farming` | Rice: seedling → (timer) healthy or sick → harvest |
| Trees | `Plantable Tree`, `Planted Tree` | Sapling → tree → **mature** (only mature counts as ready); coconut can dry out / get bugs |
| Animals | `Tameable Animal` | Growing → content / domesticated; content → hungry / thirsty / sick |
| Traps | `Traps`, `Snap Trap` | Unset (bait) → baited → trapped |
| Fishing | `Fishing Trap`, `Fishing Net` | Empty (bait) → baited (24h) → full; nets 20 min |
| Sifters | `Sift` | Collector (8h) → full |
| Surveyors | `Scholar's Surveyor` | Empty (charge) → charged (30 min) → full |
| Other | `Leather`, `Bricks`, `Uncharted Tailoring`, `Uncharted Carpentry` | boots, bricks, cocoons, planks |

- **Not sections**: things that spawn and despawn by themselves (stashes,
  seeds, coconuts, shells, geodes, trophy fish, wild equous, lures). Some
  of them are Drops.
- **Empty for now**: as of 2026-12-07 no Rice, coconut tree or Other
  placeable existed in any mirrored region.
- **Stage** (`placeables::classify`; from the catalog, not names):
  - **Needs action** (red): an interaction turns it into another
    placeable without giving items (Bait, Feed, Water, Charge, Treat,
    Douse, Clear Out Bugs), unless its timer leads there anyway.
  - **Growing** (orange): it has a growth timer; the end comes from
    `placeable_growth_timer`.
  - **Ready** (green): an interaction gives items (Collect, Chop,
    Harvest).
  - **Idle**: anything else.
- **Badge name** (`placeables::kind`): the species for trees, animals and
  animal traps; otherwise the thing ("Lobster Trap", "Sifter"). A tier of
  0 or less shows none.
- **Shown** in the floating windows and main window cards, per *Trackers*
  card. Plants, Crafts and Passive always show (empty: "None" / "–"); the
  others only while the character has any. Surveyors are titled
  **"Schol"** there (`Category::short_label`), because the compact
  columns are narrow.
- **Ready notification** (`placeables::notifications`): one per
  section ("Trees mature — Oak T1 ×3 …"). Not on the first list; once per
  time it becomes ready. Debounced: it waits while another item of that
  section ends within 20s (`PASSIVE_BATCH_GAP`), so a bulk gives one
  notification. No sound.
- **Needs-action notification**: animals only (`Category::alerts_needs`):
  hungry, thirsty or sick. Once per (animal, stage), debounced the same
  way.
- **Settings**: per section *Show* and *Notify*. Notify also switches
  that section's sounds (`AlertKind::Section`, so the craft finished
  sound obeys the Crafts speaker). Both are saved as lists of what's off,
  so new sections start on.

## Drops

`src/core/drops.rs`. Short-lived placeables owned by the player
(invisible to others) that despawn on a timer, so the owned-placeable
queries already carry them (`Feed::owned`, `NetEvent::Placeables`).

| Kind (tag) | From | Lasts | Alert |
|---|---|---|---|
| Gem geode (`Geode`) | mining | 2 min | when it drops |
| Magnetic rock chunk (`Magnetic Rock`) | mining | 2 min | when it drops |
| Fertile tree seed (`Tree Seed`) | chopping | 30s | when it drops |
| Tree stash (`Tree Stash`) | chopping | 30s | when it drops (each chained stash alerts) |
| Animal lure (`Animal Lure`) | placed | 2 min | when it **expires** (timer end or row gone) |

- Drops already out at the first list are silent; lures out then still
  alert when they expire.
- **Settings**: on the Mining / Forestry / Hunting pages, one card per
  kind (`MainWindow::toggle_card` / `card_grid`). Click = alert on / off;
  speaker = sound (`AlertKind::Drop`). All are **off by default**
  (stashes and seeds come every few minutes while chopping).
- A version with a separate bell next to the speaker was tried and
  reverted.
- Not shown in any window. Not seen live yet.
