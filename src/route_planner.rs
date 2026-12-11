//! Traderun routes (see `core::route`): when to download terrain and
//! (re)plan, per character carrying a shipment. Run on the 1s tick and
//! when terrain arrives; planning runs on a background thread. Also the
//! minimap's roads layer: terrain around the overlay's character, from
//! the same cache (one download at a time, routes first).

use std::collections::{HashMap, HashSet};

use gpui::Context;

use crate::core::route::{self, DEFAULT_REACH, Mode, Mover, Route};
use crate::net::Command;
use crate::terrain_cache::TerrainCache;
use crate::ui::AppState;

/// Off the route by more than this (small tiles): plan again.
const OFF_ROUTE: f64 = 25.0;
/// A route planned part way: plan on when this close to its end.
const NEAR_PARTIAL_END: f64 = 400.0;
/// No route found: try again after moving this far.
const RETRY_AFTER_MOVING: f64 = 50.0;
/// Chunks asked for in one download.
const FETCH_MAX: usize = 300;
/// The roads layer downloads this much further than the minimap shows
/// (small tiles, one chunk), so walking doesn't run into missing roads.
const ROADS_AHEAD: f64 = 96.0;

/// What a route was planned for: a new one is planned when this changes.
#[derive(Clone, Debug, PartialEq)]
pub struct RouteKey {
    pub dropoff: String,
    pub mover: Mover,
    pub mode: Mode,
    pub reach: i32,
}

pub struct Planned {
    pub key: RouteKey,
    /// Where the player was when it was planned.
    pub from: (f64, f64),
    /// None: no way at all.
    pub route: Option<Route>,
}

/// Shown in the tracker.
pub enum RouteStatus<'a> {
    Loading,
    Planning,
    Ready(&'a Route),
    NoRoute,
}

pub struct Planner {
    pub cache: TerrainCache,
    fetching: bool,
    /// The download running is for a route: when it arrives, routes are
    /// planned again (not for the roads layer's downloads).
    fetching_for_route: bool,
    planning: HashSet<String>,
    /// Per character: the route last planned.
    planned: HashMap<String, Planned>,
    /// Per character: what a route is wanted for now, and whether terrain
    /// is being downloaded for it.
    wanted: HashMap<String, (RouteKey, bool)>,
}

impl Planner {
    pub fn new() -> Self {
        Planner {
            cache: TerrainCache::load(crate::core::types::now()),
            fetching: false,
            fetching_for_route: false,
            planning: HashSet::new(),
            planned: HashMap::new(),
            wanted: HashMap::new(),
        }
    }

    /// The route to show for a character (planned for what it wants now).
    pub fn route(&self, user: &str) -> Option<&Route> {
        match self.status(user)? {
            RouteStatus::Ready(r) => Some(r),
            _ => None,
        }
    }

    pub fn status(&self, user: &str) -> Option<RouteStatus<'_>> {
        let (key, loading) = self.wanted.get(user)?;
        Some(match self.planned.get(user).filter(|p| &p.key == key) {
            Some(Planned { route: Some(r), .. }) => RouteStatus::Ready(r),
            Some(Planned { route: None, .. }) => RouteStatus::NoRoute,
            None if *loading => RouteStatus::Loading,
            None => RouteStatus::Planning,
        })
    }

    /// "Clear terrain cache": also drops the routes, so they're planned
    /// again on fresh terrain.
    pub fn clear(&mut self) {
        self.cache.clear();
        self.planned.clear();
    }

    pub fn terrain_arrived(&mut self, fetched: crate::net::terrain::Fetched) {
        self.fetching = false;
        self.cache.add(fetched, crate::core::types::now());
        self.cache.save();
        // Routes planned while terrain was missing get planned again.
        if std::mem::take(&mut self.fetching_for_route) {
            self.planned.clear();
        }
    }
}

/// How far one click goes (small tiles): the calibrated minimap's radius,
/// else a default.
fn reach(state: &AppState) -> f64 {
    let s = &state.settings;
    match (s.minimap_scale, s.minimap_radius) {
        (Some(scale), Some(radius)) if scale > 0.0 => radius as f64 / scale,
        (Some(scale), None) if scale > 0.0 => 147.0 / scale,
        _ => DEFAULT_REACH,
    }
}

/// The roads layer's reach around the player (small tiles): the
/// calibrated minimap's radius; None until calibrated (nothing drawn).
pub fn roads_reach(state: &AppState) -> Option<f64> {
    let s = &state.settings;
    let scale = s.minimap_scale.filter(|&v| v > 0.0)?;
    Some(s.minimap_radius.unwrap_or(147.0) as f64 / scale)
}

/// Terrain to download for the minimap's roads layer: the chunks around
/// the overlay's character not cached yet (setting on, outside,
/// calibrated).
fn roads_fetch(state: &AppState, now: f64) -> Option<(Vec<i64>, Vec<u64>)> {
    if !state.settings.minimap_roads {
        return None;
    }
    let (user, _) = state.minimap_window.as_ref()?;
    let m = state.character(user).filter(|m| m.is_outside())?;
    let here = m.overworld_tiles()?;
    let chunks = route::chunks_around(here, roads_reach(state)? + ROADS_AHEAD);
    let region = m.region?;
    let missing = state.planner.cache.missing(&chunks, now);
    (!missing.is_empty()).then(|| (vec![region], missing.into_iter().take(FETCH_MAX).collect()))
}

pub fn sync(state: &mut AppState, cx: &mut Context<AppState>) {
    let now = crate::core::types::now();
    let reach = reach(state);
    let mode = state.settings.traderun_route_mode;
    let on = state.settings.traderun_route;
    let mut fetch: Option<(Vec<i64>, Vec<u64>)> = None;
    let mut jobs = Vec::new();
    let mut wanted_now = HashSet::new();
    for m in &state.characters {
        let user = m.user_id.clone();
        let (Some(contract), Some(here), Some(mover)) = (m.traderun(), m.overworld_tiles(), m.mount.clone()) else { continue };
        if !on || !m.is_outside() {
            continue;
        }
        let Some(dropoff) = contract.nearest(&m.dropoffs, here) else { continue };
        let key = RouteKey { dropoff: dropoff.id.clone(), mover, mode, reach: reach.round() as i32 };
        wanted_now.insert(user.clone());
        let p = &mut state.planner;
        if let Some(planned) = p.planned.get(&user).filter(|pl| pl.key == key) {
            let keep = match &planned.route {
                Some(r) => {
                    let end = r.points.last().copied().unwrap_or(here);
                    let near_end = ((end.0 - here.0).powi(2) + (end.1 - here.1).powi(2)).sqrt() < NEAR_PARTIAL_END;
                    r.off_by(here) <= OFF_ROUTE && !(r.partial && near_end)
                }
                None => ((planned.from.0 - here.0).powi(2) + (planned.from.1 - here.1).powi(2)).sqrt() < RETRY_AFTER_MOVING,
            };
            if keep {
                p.wanted.insert(user, (key, false));
                continue;
            }
        }
        let chunks = route::chunks_for(here, dropoff.at);
        let missing = p.cache.missing(&chunks, now);
        if !missing.is_empty() {
            p.wanted.insert(user, (key, true));
            if !p.fetching && fetch.is_none() {
                let mut prefer = vec![m.region.unwrap_or(dropoff.region)];
                if !prefer.contains(&dropoff.region) {
                    prefer.push(dropoff.region);
                }
                fetch = Some((prefer, missing.into_iter().take(FETCH_MAX).collect()));
            }
            continue;
        }
        p.wanted.insert(user.clone(), (key.clone(), false));
        if p.planning.contains(&user) {
            continue;
        }
        p.planning.insert(user.clone());
        jobs.push((user, key, p.cache.terrain(&chunks), here, dropoff.at));
    }
    state.planner.wanted.retain(|u, _| wanted_now.contains(u));
    let for_route = fetch.is_some();
    if fetch.is_none() && !state.planner.fetching {
        fetch = roads_fetch(state, now);
    }
    if let Some((prefer, chunks)) = fetch {
        state.planner.fetching = true;
        state.planner.fetching_for_route = for_route;
        state.send(Command::FetchTerrain { prefer, chunks });
    }
    for (user, key, terrain, from, to) in jobs {
        let task = cx.background_executor().spawn({
            let key = key.clone();
            async move { route::plan(&terrain, &key.mover, from, to, key.mode, key.reach as f64) }
        });
        cx.spawn(async move |this, cx| {
            let route = task.await;
            let _ = this.update(cx, |s, cx| {
                s.planner.planning.remove(&user);
                s.planner.planned.insert(user, Planned { key, from, route });
                cx.notify();
            });
        })
        .detach();
    }
}
