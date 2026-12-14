# Relay data sources

> Part of the project docs; the rules in `AGENTS.md` (keep current and compact, decided = user decisions, unverified flags) apply here too.

## SpacetimeDB relay (`src/net/relay/`, hub in `src/net/hub.rs`)

Community read-only mirror (`ekscrypto/spacetimedb-bitcraft-mirror`,
MIT). No account or game token. It's unofficial, with no published
limits. Read-only: `OneOffQuery` / `CallReducer` are rejected.
Connecting to Clockwork's own SpacetimeDB with the player's token was
rejected as an account risk. It replaced BitJita's relay, which was
often down.

**Connection**:
- URL: `wss://relay.bitcraftsync.app:<3000 + region>/v1/database/idc-<region>/subscribe?compression=None`,
  subprotocol `v1.json.spacetimedb`.
- **Each region is its own instance**, on port 3000 + region; live ones
  are listed at `/health`.
- A port with no region behind it answers **nginx 502**. That's treated
  as a lasting refusal, or it would retry forever.
- Schema: `GET https://relay.bitcraftsync.app:3014/v1/database/idc-14/schema?version=9`.

**Rows live in the region of the thing**:
- Placeables and crafting stations stay in their region. The player's
  rows (buffs, stats, position, `player_state`, prospecting, inventory)
  move with the player. (Bug once: following only the player's region
  showed 0 crafts after they traveled.)
- So the hub runs **one feed per mirrored region** (`idc-<N>` in
  `/health`, re-read every 5 min, regions only ever added).
- Each kind of data has a **merge rule** (next to its reader in
  `relay/<feature>.rs`, listed in `hub::MERGE_RULES`). Most are sorted
  and deduped by id (`Regions::merge_by`); market orders are per
  region; slayer homes and food buff types are unions.
- Player rows come from the region that has `player_state`, preferring a
  live one: a reconnecting old region can hold a stale copy.

**Delivery**:
- Lists and player rows are sent once **every region has delivered** at
  least once. Regions refusing for good are skipped and retried every 5
  min. This way a loading region never looks like missing crafts.
- **Every event is sent only when its value changes** (`hub::Latch`, one per event kind):
  every region update re-sends all its rows, ~1/s while playing.
- A reconnecting region keeps its last rows.
- "module is still loading its initial state from upstream" (seen for
  8+ minutes) is retried with backoff and counts as connecting.

**Subscriptions**, two kinds per region connection:
- **Fixed set** (`Feed::stable_queries`): everything filtered by the
  character, including joins that follow the gather target. One
  `SubscribeMulti` (query_id 1), sent once and never changed. If refused,
  the connection fails.
- **Lookups** (`Feed::wanted_lookups` / `sync_lookups`): rows a join
  can't reach (catalog names, claims, gather target recipes, slayer, DPS
  …). One `SubscribeSingle` each.
  - After every update the wanted set is recomputed: new ones are
    subscribed and unreferenced ones `Unsubscribe`d. Nothing is re-sent
    and the set never grows.
  - A refused lookup is dropped and logged.
- A region holds its data until the fixed set and every pending lookup
  are applied, so names never show half-resolved.
- **3-table joins are refused**, hence the lookup chains.
- **Protocol**: `SubscribeMulti` → `SubscribeMultiApplied`;
  `SubscribeSingle` → `SubscribeApplied`; `Unsubscribe` →
  `UnsubscribeApplied` (the rows as deletes); then `TransactionUpdate`s.
  The legacy `Subscribe` isn't used.

**Layout**:
- Each feature file in `relay/` holds its part of the fixed set
  (`queries`), its lookups (`Feed::<feature>_lookups`) and its row
  readers, plus tests.
- Rows are read through typed rows (`tables.rs`, `Store::all` / `by_id` /
  `by_num`). Parsing never fails (missing columns are None).
- A new table = a struct in `tables.rs`. A new relay-backed list:
  - in its feature file: `queries`, lookups, the reader, and a merge
    rule (`merge_<thing>(&Regions) -> Option<NetEvent>`);
  - in `relay/mod.rs`: its queries and lookups in `Feed::stable_queries`
    / `wanted_lookups`, a `RegionData` field and its line in
    `region_data`;
  - in `hub.rs`: the rule in `MERGE_RULES` (that order is the send
    order);
  - a `NetEvent` variant and its `Model::handle` arm.

**Wire format gotchas**:
- Rows are JSON **objects in schema order** in subscribe replies and
  **arrays** in `TransactionUpdate`s. `store::rows` turns both into
  arrays, which needs serde_json's **`preserve_order`** feature.
- Nested products stay as they are (an object or an array, by message).
- Sums are `[tag, payload]`. Timestamps are
  `{"__timestamp_micros_since_unix_epoch__": µs}` or `[µs]` (`store::date`
  takes both).
- Joins can repeat a row once per match, so the row store
  (`relay::store::Store`, fresh per connection) is ref-counted.
- Not available: `LIMIT`, `LIKE`, HTTP `/sql`, event tables (websocket
  v2 only: `craft_event`, `attack_event`, `prospect_start_event` …).
- **Filtering on a sum column** in a subscription is refused.
- Joins need indexes on their join columns.
- **Lookups that add other entities' rows** (other players, enemies,
  nests) mean readers of the player's own row must read it by id
  (`Feed::position`, `health`, `buffs`, `username`, `signed_in`).

**Facts per area** (checked live unless marked):
- **Units**:
  - Positions are in **thousandths of a small hex tile** in
    `mobile_entity_state`, and small tiles in `location_state` /
    `dungeon_state`. Dimension 1 = overworld (`types::OVERWORLD`).
  - Buff start is **Unix seconds**; `dimension_network_state`'s respawn
    timestamp is **Unix ms**; `ability_state` is Unix ms + seconds;
    `player_action_state.start_time` was ms lately (µs in older rows;
    both handled).
- **Food**:
  - `active_buff_state` has ~370 entries per player; inactive ones have
    start 0.
  - `buff_desc` is subscribed only for the two food buff types (Food
    Regen 1790361536, Food Buffs 861783812); expiry = start + duration.
  - `food_desc` isn't used: 369 foods share 223 buff sets.
  - Unverified: whether food buffs pause while signed out.
- **Player**:
  - `player_state` pk is **column 1** (column 0 is the teleport
    location), hence `pk_column`.
  - `character_stats_state`: 0 = max health, 1 = max stamina, 19 = max
    satiation.
  - The first `experience_state` list is a **snapshot**: the baseline,
    not a gain.
- **Dungeons**: `dungeon_state` (6–8 per region) joined with
  `dimension_network_state`, `building_state` and
  `interior_player_count_state`; a lookup `interior_network_desc` per
  type.
  - **Tier** = `building_desc.functions[0].level`: 1 Giant Skitch, 2
    Abandoned Immortal Outpost, 3 Starseeker Armory, 7 Araknir Den.
    Inferred from ordering; `interior_instance_desc.tier` is always 1.
  - **Cycle**: open (timestamp 0) → boss beaten (timestamp = collapse
    time, +60s) → collapsed (timestamp = respawn time, +3–5 min) → open
    exactly then.
  - Ancient ruins aren't in `dungeon_state` and aren't tracked.
- **Gather target**:
  - `extract_outcome_state` (updated per hit) is joined on its target:
    `resource_state`, `resource_health_state`, `resource_growth_timer`.
  - Lookups for the current target only: `resource_desc`,
    `extraction_recipe_desc` (skill), `resource_growth_recipe_desc`.
  - A used-up resource's rows disappear; `resource_depleted_event` isn't
    replicated.
  - **Prospecting prize**: a target with a
    `crumb_trail_contribution_lock_state` row is a prize. Its health
    never drops. Attempts left = `prospecting_state.contribution` for
    that trail: earned per step found, one less per hit, and the **row is
    deleted at 0** (`Feed::prize_attempts`; no row = 0 left). Verified on
    the user's Argent Ore: 12 steps → 36 attempts.
- **Crafts** (`progressive_action_state`, by owner):
  - Total = recipe `actions_required` × craft_count. Crafts whose recipe
    hasn't arrived are skipped (total 0 would look finished).
  - A finished craft's row **stays until collected**, shown as "Done".
    One finished at first sight doesn't notify.
- **Crafts you help with** (`Feed::update_helped`): the fixed set only
  has the character's own crafts, and the table doesn't say who works on
  it.
  - `player_action_state WHERE entity_id = <player>` keeps the last
    action's target (the building) and recipe, even after it ends.
  - For actions in the last 30 min (`HELPED_KEEP`), a lookup lists every
    craft at that building. One with that recipe owned by someone else is
    **helped**, unless the player has a craft of that recipe there.
  - It's followed by id until 30 min after the player's last action on
    it, and is then a normal craft (list, bar, finished alert).
  - **Except** the floating windows' and cards' Crafts badges, which list
    only own crafts (`CraftInfo::own`).
- **Passive crafts**: `passive_craft_timer` is **private**, so end =
  start + recipe `time_requirement` (ignores speed bonuses). Processing
  crafts run in parallel slots; Queued has no end time. Unverified:
  whether crafts in one building queue.
- **Claims** (hover): `building_state.claim_entity_id` → `claim_state`
  (lookup); building positions via `location_state` joins.
- **Owned placeables, one pass** (`Feed::owned` → one
  `NetEvent::Placeables`):
  - Every owned `placeable_state` row is sorted by tag in one place
    (`placeables::Owned::from_tag`): escaped fish, drop, section, else
    crop.
  - Growth ends come from `placeable_growth_timer` (exact; scheduled_at
    sum tag 1 = Time).
  - Fallback: seen-start + `placeable_growth_desc` max duration, marked
    `~`.
- **Escaped fish**: an action on a **frenzied** ocean school can spawn a
  placeable owned by the player (tag `Ocean Fishing Fish`,
  `placeables::ESCAPED_FISH_TAG`).
  - Its timer is the despawn time (30s, then 120s). Catching it may spawn
    the next one in the same transaction.
  - The chain per tier awards uncommon → mythic. The placeable's own
    rarity isn't the reward's, so the reward comes from
    `placeable_interaction_desc` → `item_desc` rarity.
- **Trade offers**: `trade_session_state WHERE acceptor_entity_id =
  <player>`; status 0 = offered. The initiator's name is a lookup.
- **Market**: `closed_listing_state WHERE owner_entity_id = <player>`,
  rows in the **market's region** until collected. Coins = item 1. The
  open orders' `stored_coins` was always 0.
- **DPS / combat**: see `docs/dps-meter.md`. `combat_dimension_state` (fixed) lists
  dungeon rooms.

## Relay HTTP API (`src/net/api.rs`)

`https://relay.bitcraftsync.app` (described in `/llms.txt`,
`/openapi.json`). The relay asks clients to cache for a minute and not to
poll in a loop.
- `GET /player?name=` (search): case-insensitive substring match, **no
  limit** (400+ results for "to"). Re-ranked here (exact, prefix, rest)
  and cut to `api::SEARCH_LIMIT` = 50; at least 2 characters.
- `GET /health`: the `sources` map, i.e. the region list. Polled every 5
  min (15s until the first answer).
