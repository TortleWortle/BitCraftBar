//! The rows a connection holds, and reading SpacetimeDB's JSON values.
//! Which column means what is in [`super::tables`].

use std::collections::HashMap;

use serde_json::Value;

use super::tables::Table;

/// Rows per table keyed by primary key (`pk_column`), ref-counted because join
/// queries can deliver the same row once per match, and several queries the
/// same row. Fresh per connection; queries add rows when applied and remove
/// them when unsubscribed.
#[derive(Default)]
pub(super) struct Store {
    tables: HashMap<String, HashMap<String, (Vec<Value>, usize)>>,
}

impl Store {
    /// Every row of `T`'s table.
    pub fn all<T: Table>(&self) -> impl Iterator<Item = T> + '_ {
        self.raw(T::NAME).map(|row| T::parse(row))
    }

    /// The row of `T`'s table with this primary key.
    pub fn by_id<T: Table>(&self, id: &str) -> Option<T> {
        Some(T::parse(self.tables.get(T::NAME)?.get(id).map(|(row, _)| row)?))
    }

    /// The row of `T`'s table with this numeric primary key (catalog ids).
    pub fn by_num<T: Table>(&self, id: i64) -> Option<T> {
        self.by_id(&id.to_string())
    }

    fn raw(&self, table: &str) -> impl Iterator<Item = &Vec<Value>> {
        self.tables.get(table).into_iter().flat_map(|t| t.values().map(|(row, _)| row))
    }

    #[cfg(test)]
    pub fn has(&self, table: &str, key: &str) -> bool {
        self.tables.get(table).is_some_and(|t| t.contains_key(key))
    }

    /// Table updates (`[{table_name, updates: [{deletes, inserts}]}]`).
    pub fn apply(&mut self, changes: &[Value]) {
        for change in changes {
            let Some(name) = change["table_name"].as_str() else { continue };
            let table = self.tables.entry(name.to_string()).or_default();
            for update in change["updates"].as_array().into_iter().flatten() {
                let pk = pk_column(name);
                for row in rows(&update["deletes"]) {
                    let key = key(&row[pk]);
                    if let Some((_, count)) = table.get_mut(&key) {
                        if *count > 1 {
                            *count -= 1;
                        } else {
                            table.remove(&key);
                        }
                    }
                }
                for row in rows(&update["inserts"]) {
                    let key = key(&row[pk]);
                    let count = table.get(&key).map_or(0, |(_, c)| *c);
                    table.insert(key, (row, count + 1));
                }
            }
        }
    }
}

/// Primary key column per table (from the schema; 0 for all used tables
/// except `player_state`, whose column 0 is the teleport location).
fn pk_column(table: &str) -> usize {
    if table == "player_state" { 1 } else { 0 }
}

/// Rows are JSON strings of objects with the columns in schema order
/// (subscribe replies) or of arrays (`TransactionUpdate`); both become
/// column arrays.
/// Object order relies on serde_json's `preserve_order`.
pub(super) fn rows(value: &Value) -> Vec<Vec<Value>> {
    fn columns(v: Value) -> Option<Vec<Value>> {
        match v {
            Value::Array(a) => Some(a),
            Value::Object(o) => Some(o.into_iter().map(|(_, v)| v).collect()),
            _ => None,
        }
    }
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| match v {
            Value::String(s) => serde_json::from_str::<Value>(s).ok().and_then(columns),
            other => columns(other.clone()),
        })
        .collect()
}

/// An entity id as the store keys it.
pub(super) fn key(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

pub(super) fn int(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_u64().map(|u| u as i64))
}

/// Sum type `[tag, payload]` → tag.
pub(super) fn tag(v: &Value) -> Option<i64> {
    v.as_array()?.first().and_then(int)
}

/// Option (a sum: `[0, value]` some, `[1, {}]` none) → the value.
pub(super) fn some(v: &Value) -> Option<&Value> {
    if tag(v)? == 0 { v.as_array()?.get(1) } else { None }
}

/// Timestamp `[micros since epoch]` or
/// `{"__timestamp_micros_since_unix_epoch__": micros}` → seconds.
pub(super) fn date(v: &Value) -> Option<f64> {
    let micros = match v {
        Value::Array(a) => a.first()?.as_f64()?,
        Value::Object(o) => o.values().next()?.as_f64()?,
        _ => return None,
    };
    (micros > 0.0).then_some(micros / 1e6)
}

/// Schedule `scheduled_at` (sum: 0 Interval, 1 Time) → the time, in
/// seconds; None for an interval.
pub(super) fn scheduled_time(v: &Value) -> Option<f64> {
    let at = v.as_array()?;
    (at.first().and_then(int) == Some(1)).then(|| at.get(1).and_then(date)).flatten()
}

/// A field of a nested product type: an object in subscribe replies, an
/// array in `TransactionUpdate`s.
pub(super) fn field<'a>(v: &'a Value, name: &str, index: usize) -> Option<&'a Value> {
    match v {
        Value::Object(o) => o.get(name),
        Value::Array(a) => a.get(index),
        _ => None,
    }
}

/// First id of a list of pairs, `[[id, …], …]` (crafted item stacks,
/// experience per progress).
pub(super) fn first_pair_id(v: &Value) -> Option<i64> {
    v.as_array()?.first()?.as_array()?.first().and_then(int)
}

/// The longest of a catalog time range `[min, max]`.
pub(super) fn max_time(v: &Value) -> Option<f64> {
    v.as_array()?.iter().filter_map(Value::as_f64).reduce(f64::max)
}

/// Placeable ids of an outcome list: option `[0 (some), [[probability,
/// placeable_id, radius_min, radius_max], …]]` (entries may be objects);
/// despawn (0) left out. None: the option is none.
pub(super) fn outcome_ids(v: &Value) -> Option<Vec<i64>> {
    let list = match v {
        Value::Array(a) if a.len() == 2 && a[0].is_number() => (int(&a[0]) == Some(0)).then(|| a[1].as_array()).flatten()?,
        Value::Object(o) => o.get("some")?.as_array()?,
        _ => return None,
    };
    Some(list.iter().filter_map(entry_placeable).filter(|id| *id != 0).collect())
}

/// `placeable_id` of an outcome entry: `[probability, placeable_id, …]` or
/// an object.
pub(super) fn entry_placeable(entry: &Value) -> Option<i64> {
    match entry {
        Value::Array(a) => a.get(1).and_then(int),
        Value::Object(o) => o.get("placeable_id").and_then(int),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::net::relay::testing::update;
    use crate::net::relay::changes;

    #[test]
    fn subscribe_replies_carry_table_updates() {
        let single = json!({"rows": {"table_id": 1, "table_name": "resource_desc", "table_rows": update("resource_desc", &[], &["[12, \"Young Beech Tree\"]"])}});
        let mut store = Store::default();
        store.apply(&changes("SubscribeApplied", &single));
        assert!(store.has("resource_desc", "12"));
        let gone = json!({"rows": {"table_id": 1, "table_name": "resource_desc", "table_rows": update("resource_desc", &["[12, \"Young Beech Tree\"]"], &[])}});
        store.apply(&changes("UnsubscribeApplied", &gone));
        assert!(!store.has("resource_desc", "12"));
        let multi = json!({"update": {"tables": [update("player_state", &[], &["[0, 7, 0, 0, 0, 0, true]"])]}});
        store.apply(&changes("SubscribeMultiApplied", &multi));
        assert!(store.has("player_state", "7"));
    }

    #[test]
    fn rows_from_arrays_and_objects() {
        // Updates: arrays; initial rows: objects in column order.
        let update = json!([
            "[1, 7, [1700000000000000]]",
            "{\"entity_id\":2,\"owner_entity_id\":7,\"timestamp\":{\"__timestamp_micros_since_unix_epoch__\":1700000000000000}}"
        ]);
        let rows = rows(&update);
        assert_eq!(rows[0][0], json!(1));
        assert_eq!(rows[1][0], json!(2));
        assert_eq!(rows[1][1], json!(7));
        assert_eq!(date(&rows[0][2]), Some(1_700_000_000.0));
        assert_eq!(date(&rows[1][2]), Some(1_700_000_000.0));
    }
}
