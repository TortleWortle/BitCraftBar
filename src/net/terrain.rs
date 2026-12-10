//! Terrain for traderun routes (`core::route`): a one-off download, not
//! a subscription. The app asks for chunks it doesn't have cached
//! (`Command::FetchTerrain`); each region is asked in turn (a chunk is in
//! one region's database; the player's region first), on its own short
//! connection: the chunks' `terrain_chunk_state` rows, the paved tiles in
//! them, and the region's river platforms. Then it hangs up.
//!
//! Sizes (checked live, region 14): a chunk ~20 KB, an OR of 50 chunk
//! ids 0.8 s; paving ~1 KB a chunk (an OR of 20 chunks 2.6 s); ~60–180
//! platforms a region. Obstacles (`footprint_tile_state`: trees, rocks,
//! buildings) are left out: ~350 KB a chunk, and the game's own
//! click-to-move walks around them.

use std::collections::BTreeSet;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use crate::core::route::{CELLS, Chunk};

/// River platform buildings (`building_desc`, function 1002, a walkable
/// footprint over water; found by name, item tag "River Platform").
pub const PLATFORMS: [i64; 8] = [
    664939023,  // Makeshift River Platform
    296254839,  // Well Built River Platform
    860178571,  // Ice Ocean Platform (Snowless)
    665766351,  // Ice Ocean Platform
    680906684,  // Ice Block Ocean Platform (Snowless)
    1390362093, // Ice Block Ocean Platform
    1822084787, // Farmer's Ocean Platform
    468846293,  // Ocean Settlement Platform
];

const TERRAIN_BATCH: usize = 40;
const PAVING_BATCH: usize = 20;

/// One downloaded chunk.
#[derive(Clone, Debug)]
pub struct FetchedChunk {
    pub index: u64,
    pub region: i64,
    pub chunk: Chunk,
    /// Paved small tiles (offset x, z).
    pub paved: Vec<(i32, i32)>,
}

#[derive(Clone, Debug, Default)]
pub struct Fetched {
    pub chunks: Vec<FetchedChunk>,
    /// Chunks no region had (off the map).
    pub missing: Vec<u64>,
    /// River platform centers per region that had chunks.
    pub platforms: Vec<(i64, Vec<(f64, f64)>)>,
}

/// Downloads these chunks, asking `regions` in order until each is found.
pub async fn fetch(regions: Vec<i64>, chunks: Vec<u64>) -> Fetched {
    let mut left: BTreeSet<u64> = chunks.into_iter().collect();
    let mut out = Fetched::default();
    for region in regions {
        if left.is_empty() {
            break;
        }
        match timeout(Duration::from_secs(120), fetch_region(region, &left)).await {
            Ok(Ok((found, platforms))) => {
                for c in &found {
                    left.remove(&c.index);
                }
                if !found.is_empty() {
                    out.platforms.push((region, platforms));
                }
                out.chunks.extend(found);
            }
            Ok(Err(e)) => debug(&format!("terrain idc-{region}: {e}")),
            Err(_) => debug(&format!("terrain idc-{region}: timed out")),
        }
    }
    out.missing = left.into_iter().collect();
    out
}

fn debug(message: &str) {
    if std::env::var_os("BITCRAFT_DEBUG").is_some() {
        eprintln!("{message}");
    }
}

type Socket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn fetch_region(region: i64, wanted: &BTreeSet<u64>) -> Result<(Vec<FetchedChunk>, Vec<(f64, f64)>), String> {
    let url = format!("wss://relay.bitcraftsync.app:{}/v1/database/idc-{region}/subscribe?compression=None", 3000 + region);
    let mut request = url.into_client_request().map_err(|e| e.to_string())?;
    request.headers_mut().insert("Sec-WebSocket-Protocol", "v1.json.spacetimedb".parse().expect("header"));
    let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(64 << 20))
        .max_frame_size(Some(64 << 20));
    let (mut ws, _) = timeout(Duration::from_secs(20), tokio_tungstenite::connect_async_with_config(request, Some(config), false))
        .await
        .map_err(|_| "connect timed out".to_string())?
        .map_err(|e| e.to_string())?;
    let mut next_id = 1u32;

    let wanted: Vec<u64> = wanted.iter().copied().collect();
    let mut found = Vec::new();
    for batch in wanted.chunks(TERRAIN_BATCH) {
        let query = format!(
            "SELECT * FROM terrain_chunk_state WHERE {}",
            batch.iter().map(|i| format!("chunk_index = {i}")).collect::<Vec<_>>().join(" OR ")
        );
        for row in ask(&mut ws, &mut next_id, &query).await? {
            if let Some((index, chunk)) = parse_chunk(&row) {
                found.push(FetchedChunk { index, region, chunk, paved: Vec::new() });
            }
        }
    }
    let indices: Vec<u64> = found.iter().map(|c| c.index).collect();
    for batch in indices.chunks(PAVING_BATCH) {
        let query = format!(
            "SELECT l.* FROM location_state l JOIN paved_tile_state p ON l.entity_id = p.entity_id WHERE {}",
            batch.iter().map(|i| format!("l.chunk_index = {i}")).collect::<Vec<_>>().join(" OR ")
        );
        for row in ask(&mut ws, &mut next_id, &query).await? {
            let (Some(index), Some(x), Some(z)) = (col_u64(&row, "chunk_index", 1), col_i64(&row, "x", 2), col_i64(&row, "z", 3)) else {
                continue;
            };
            if let Some(c) = found.iter_mut().find(|c| c.index == index) {
                c.paved.push((x as i32, z as i32));
            }
        }
    }
    let mut platforms = Vec::new();
    if !found.is_empty() {
        // One join per type (an OR inside a join is slow on the relay).
        for id in PLATFORMS {
            let query = format!(
                "SELECT l.* FROM location_state l JOIN building_state b ON l.entity_id = b.entity_id WHERE b.building_description_id = {id}"
            );
            for row in ask(&mut ws, &mut next_id, &query).await? {
                if let (Some(x), Some(z), Some(1)) = (col_i64(&row, "x", 2), col_i64(&row, "z", 3), col_i64(&row, "dimension", 4)) {
                    platforms.push((x as f64, z as f64));
                }
            }
        }
    }
    let _ = ws.close(None).await;
    Ok((found, platforms))
}

/// Subscribes one query and returns its rows (the subscription goes with
/// the connection).
async fn ask(ws: &mut Socket, next_id: &mut u32, query: &str) -> Result<Vec<Value>, String> {
    let id = *next_id;
    *next_id += 1;
    let message = json!({"SubscribeSingle": {"query": query, "request_id": id, "query_id": {"id": id}}});
    ws.send(Message::Text(message.to_string().into())).await.map_err(|e| e.to_string())?;
    loop {
        let text = match timeout(Duration::from_secs(60), ws.next()).await {
            Ok(Some(Ok(Message::Text(t)))) => t.to_string(),
            Ok(Some(Ok(Message::Binary(b)))) => String::from_utf8_lossy(&b).into_owned(),
            Ok(Some(Ok(_))) => continue,
            Ok(Some(Err(e))) => return Err(e.to_string()),
            Ok(None) => return Err("connection closed".into()),
            Err(_) => return Err("no answer".into()),
        };
        let Ok(m) = serde_json::from_str::<Value>(&text) else { continue };
        if m.pointer("/SubscriptionError/query_id/id").and_then(Value::as_u64) == Some(id as u64) {
            return Err(m.pointer("/SubscriptionError/error").and_then(Value::as_str).unwrap_or("refused").to_string());
        }
        let Some(applied) = m.get("SubscribeApplied") else { continue };
        if applied.pointer("/query_id/id").and_then(Value::as_u64) != Some(id as u64) {
            continue;
        }
        return Ok(applied
            .pointer("/rows/table_rows/updates")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .flat_map(|u| u["inserts"].as_array().cloned().unwrap_or_default())
            .filter_map(|r| match r {
                Value::String(s) => serde_json::from_str(&s).ok(),
                other => Some(other),
            })
            .collect());
    }
}

/// A column by name (object rows, subscribe replies) or index (arrays).
fn col<'a>(row: &'a Value, name: &str, index: usize) -> Option<&'a Value> {
    match row {
        Value::Object(o) => o.get(name),
        Value::Array(a) => a.get(index),
        _ => None,
    }
}

fn col_i64(row: &Value, name: &str, index: usize) -> Option<i64> {
    col(row, name, index).and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
}

fn col_u64(row: &Value, name: &str, index: usize) -> Option<u64> {
    col(row, name, index).and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
}

/// `terrain_chunk_state` = [chunk_index, chunk_x, chunk_z, dimension,
/// biomes, biome_density, elevations (6, i16), water_levels (7, i16),
/// water_body_types (8, u8: a hex string in JSON), …].
fn parse_chunk(row: &Value) -> Option<(u64, Chunk)> {
    let index = col_u64(row, "chunk_index", 0)?;
    let numbers = |name: &str, i: usize| -> Option<Vec<i16>> {
        let list: Vec<i16> = col(row, name, i)?.as_array()?.iter().filter_map(|v| v.as_i64().map(|n| n as i16)).collect();
        (list.len() == CELLS).then_some(list)
    };
    let body = match col(row, "water_body_types", 8)? {
        Value::String(hex) => (0..hex.len() / 2).filter_map(|i| u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok()).collect(),
        Value::Array(a) => a.iter().filter_map(|v| v.as_u64().map(|n| n as u8)).collect(),
        _ => Vec::new(),
    };
    Some((index, Chunk { elevations: numbers("elevations", 6)?, water: numbers("water_levels", 7)?, body }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_rows_with_hex_water_types() {
        let row = json!({
            "chunk_index": 210284, "chunk_x": 283, "chunk_z": 210, "dimension": 1,
            "biomes": [], "biome_density": [],
            "elevations": vec![30; CELLS], "water_levels": vec![0; CELLS],
            "water_body_types": format!("02{}", "0".repeat(2 * CELLS - 2)),
        });
        let (index, chunk) = parse_chunk(&row).unwrap();
        assert_eq!(index, 210284);
        assert_eq!(chunk.body.len(), CELLS);
        assert_eq!(chunk.body[0], 2);
        assert_eq!(chunk.elevations[5], 30);
        // Cut short: not a chunk.
        assert!(parse_chunk(&json!({"chunk_index": 1, "elevations": [1, 2]})).is_none());
    }
}

/// Live check (network): `cargo test live_route -- --ignored --nocapture`.
#[cfg(test)]
mod live {
    use crate::core::route::{self, Mode, Mover, Terrain};

    #[test]
    #[ignore]
    fn live_route() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        // Region 14: the Calm Forest drop-off, from ~700 tiles west.
        let (from, to) = ((26550.0, 20500.0), (27251.0, 20214.0));
        let chunks = route::chunks_for(from, to);
        let t0 = std::time::Instant::now();
        let fetched = rt.block_on(super::fetch(vec![14, 13], chunks.clone()));
        println!(
            "{} chunks wanted, {} fetched, {} missing, platforms {:?}, {:.1}s",
            chunks.len(),
            fetched.chunks.len(),
            fetched.missing.len(),
            fetched.platforms.iter().map(|(r, p)| (r, p.len())).collect::<Vec<_>>(),
            t0.elapsed().as_secs_f64()
        );
        let mut terrain = Terrain::default();
        let mut paved = 0;
        let mut wet = 0;
        for c in &fetched.chunks {
            paved += c.paved.len();
            wet += c.chunk.elevations.iter().zip(&c.chunk.water).filter(|(e, w)| *w - *e >= 5).count();
            terrain.chunks.insert(c.index, c.chunk.clone());
            terrain.add_paved(c.paved.iter().copied());
        }
        terrain.add_platforms(fetched.platforms.iter().flat_map(|(_, p)| p.iter().copied()));
        println!("paved tiles {paved}, deep cells {wet}");
        let horse = Mover {
            name: Some("Equous (I)".into()),
            speeds: [27.0 / route::WORLD_PER_TILE; 6],
            min_depth: 0,
            max_depth: 4,
            climb_up: 6,
            climb_down: 6,
            swim_delta: 4,
        };
        for (who, mover) in [("foot", Mover::on_foot()), ("horse", horse)] {
            for mode in Mode::ALL {
                let t0 = std::time::Instant::now();
                let r = route::plan(&terrain, &mover, from, to, mode, 90.0);
                match r {
                    Some(r) => println!(
                        "{who} {:?}: {:.0}s, {} clicks, swim {}, blocked {}, road {:.0}%, planned in {:.2}s",
                        mode,
                        r.seconds,
                        r.clicks(),
                        r.swim_tiles,
                        r.blocked_tiles,
                        r.road_share * 100.0,
                        t0.elapsed().as_secs_f64()
                    ),
                    None => println!("{who} {mode:?}: no route"),
                }
            }
        }
    }
}
