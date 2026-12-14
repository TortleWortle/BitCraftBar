# BitCraft Tracker

Tracks the user's BitCraft characters from the community relay's region
databases, and turns their rows into status, alerts and overlays.

## Relay data

**Region**:
One BitCraft server database (`idc-<N>`), mirrored by the relay as its own instance. Rows live in the region of the thing they describe.
_Avoid_: server, shard, instance

**Region feed**:
One character's live subscription to one region: the rows that region holds for that character.
_Avoid_: connection, socket, session (for the whole feed)

**Fixed set**:
The subscriptions filtered by the character, sent once per region feed and never changed.
_Avoid_: stable queries, base subscription

**Lookup**:
A subscription for rows the fixed set can't reach (catalog names, claims, other entities), added and dropped as the rows referencing it come and go.
_Avoid_: join, extra query

**Hub**:
Per character, what combines every region feed into one picture and tells the character's model what changed.
_Avoid_: manager, aggregator, merger

**Merge rule**:
How one kind of data combines across regions: deduped by id, taken from the player region, unioned, or listed per region.
_Avoid_: combine strategy, reducer

**Player region**:
The region that currently holds the character's own rows (the one with `player_state`), preferring a live feed over one that is reconnecting.
_Avoid_: home region, current region, main region

## Alerts

**Alert**:
Something worth telling the user right now, as a desktop notification, a sound, or both; raised by a character or by the app itself (dungeon runs).
_Avoid_: notification (for the whole thing), event, message

**Mute**:
A character's switch that silences its alerts' sounds; its notifications still show.
_Avoid_: do not disturb, silence (as a setting)
