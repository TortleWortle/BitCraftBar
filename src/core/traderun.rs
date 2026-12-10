//! Traderunning (BitCraft 1.1 "Midwinter", Merchanting part 1; user
//! request: a contract tracker with an arrow and a minimap direction
//! indicator "like slayer"). Found in the live catalog (2026-12-10; the
//! public server repo predates the update), see AGENTS.md "Traderunning":
//!
//! - Every biome has "Rumbagh's <biome> Storehouse" buildings (invisible,
//!   ~9 per region). Each spawns two resources: a **Collect** node (the
//!   storehouse) that gives that biome's **shipment** (cargo) and a
//!   3-hour **contract buff**, and a **Dropoff** node that takes another
//!   biome's shipment (it needs that shipment's contract buff) and pays
//!   Hex Coins + Merchanting XP (1% a runner's medallion).
//! - A biome's shipment always goes to one fixed biome; the routes are
//!   closed loops (deliver, pick up the next one there).
//! - Shipments can't go in buildings or deployables (carried).
//!
//! What the app reads: the carried shipment (`inventory_state`, cargo),
//! the contract buff's start (`active_buff_state`, Unix seconds; it runs
//! offline too, `buff_desc.online_timestamp` false), and where every
//! Dropoff node is (`resource_state` + `location_state`, all regions).

/// One biome's route: its shipment, where it goes, and what delivering
/// it pays (catalog `extraction_recipe_desc` "Deliver" recipes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Route {
    /// The biome the shipment is collected in.
    pub from: &'static str,
    /// The biome whose storehouse takes it.
    pub to: &'static str,
    /// `cargo_desc` id of "Rumbagh's <from> Shipment".
    pub shipment: i64,
    /// `buff_desc` id of "Rumbagh's <from> Contract" (3h).
    pub contract: i64,
    /// `resource_desc` id of the Dropoff node that takes this shipment
    /// ("Rumbagh's <from> Dropoff", standing at a <to> storehouse).
    pub dropoff: i64,
    /// Merchanting level needed (collect and deliver).
    pub level: u32,
    /// Hex Coins and Merchanting XP per delivery.
    pub coins: u32,
    pub xp: u32,
}

const fn route(
    from: &'static str,
    to: &'static str,
    shipment: i64,
    contract: i64,
    dropoff: i64,
    level: u32,
    coins: u32,
    xp: u32,
) -> Route {
    Route { from, to, shipment, contract, dropoff, level, coins, xp }
}

/// Every route (generated from the catalog 2026-12-10). The catalog also
/// has storehouse / dropoff nodes for Ocean, Uncharted Ocean, Volcanic
/// Crag, Tropical Canopy, Cave and Deserted Beach, but no buildings or
/// shipments for them yet (likely Merchanting part 2).
pub const ROUTES: [Route; 12] = [
    route("Safe Meadows", "Calm Forest", 1874511001, 1874541009, 1874501024, 1, 44, 1800),
    route("Calm Forest", "Safe Meadows", 1874511002, 1874541003, 1874501006, 1, 44, 1800),
    route("Breezy Grasslands", "Rocky Garden", 1874511003, 1874541002, 1874501004, 20, 287, 14000),
    route("Rocky Garden", "Pine Woods", 1874511004, 1874541008, 1874501022, 20, 287, 14000),
    route("Pine Woods", "Breezy Grasslands", 1874511005, 1874541007, 1874501020, 20, 250, 12180),
    route("Swamp", "Autumn Forest", 1874511008, 1874541012, 1874501030, 30, 1316, 58940),
    route("Autumn Forest", "Swamp", 1874511012, 1874541001, 1874501002, 30, 1316, 58940),
    route("Misty Tundra", "Sapwoods", 1874511006, 1874541006, 1874501016, 40, 2705, 107100),
    route("Sapwoods", "Misty Tundra", 1874511007, 1874541010, 1874501026, 40, 2705, 107100),
    route("Desert Wasteland", "Snowy Peaks", 1874511009, 1874541004, 1874501012, 60, 7781, 234500),
    route("Snowy Peaks", "Jungle", 1874511010, 1874541011, 1874501028, 60, 6497, 195860),
    route("Jungle", "Desert Wasteland", 1874511011, 1874541005, 1874501014, 60, 6715, 202300),
];

/// A contract's length (every contract buff, catalog `buff_desc`).
pub const CONTRACT_SECONDS: f64 = 3.0 * 60.0 * 60.0;
/// "Contract ending" alert this long before the buff runs out.
pub const WARN_BEFORE: f64 = 10.0 * 60.0;

pub fn route_for_shipment(cargo: i64) -> Option<&'static Route> {
    ROUTES.iter().find(|r| r.shipment == cargo)
}

pub fn route_for_dropoff(resource: i64) -> Option<&'static Route> {
    ROUTES.iter().find(|r| r.dropoff == resource)
}

/// A Dropoff node on the map.
#[derive(Clone, Debug, PartialEq)]
pub struct Dropoff {
    /// `resource_state` entity id.
    pub id: String,
    /// `resource_desc` id (which shipment it takes: [`route_for_dropoff`]).
    pub resource: i64,
    /// Small tiles.
    pub at: (f64, f64),
    pub region: i64,
}

/// A shipment being carried, with its contract's end (None: the buff
/// isn't seen, e.g. buffs not delivered yet).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Contract {
    pub route: &'static Route,
    /// Unix seconds.
    pub ends_at: Option<f64>,
}

impl Contract {
    /// The carried shipments' contracts (cargo ids from the inventory),
    /// soonest ending first; unknown ends last.
    pub fn carried(shipments: &[i64], buffs: &[crate::core::types::RawBuff]) -> Vec<Contract> {
        let mut out: Vec<Contract> = shipments
            .iter()
            .filter_map(|s| route_for_shipment(*s))
            .map(|route| Contract {
                route,
                ends_at: buffs.iter().filter(|b| b.id == route.contract).map(|b| b.start + b.duration).reduce(f64::max),
            })
            .collect();
        out.sort_by(|a, b| a.ends_at.unwrap_or(f64::INFINITY).total_cmp(&b.ends_at.unwrap_or(f64::INFINITY)));
        out.dedup_by(|a, b| a.route == b.route);
        out
    }

    /// Seconds left (0 once expired); None: unknown.
    pub fn left(&self, now: f64) -> Option<f64> {
        self.ends_at.map(|e| (e - now).max(0.0))
    }

    /// Time elapsed of the contract, 0..1 (the window's bar shows what's
    /// left: 1 − this).
    pub fn elapsed_fraction(&self, now: f64) -> Option<f64> {
        self.left(now).map(|l| (1.0 - l / CONTRACT_SECONDS).clamp(0.0, 1.0))
    }

    /// The nearest Dropoff node that takes this shipment, from `here`
    /// (any region: the high-level routes cross regions).
    pub fn nearest<'a>(&self, dropoffs: &'a [Dropoff], here: (f64, f64)) -> Option<&'a Dropoff> {
        dropoffs
            .iter()
            .filter(|d| d.resource == self.route.dropoff)
            .min_by(|a, b| dist(a.at, here).total_cmp(&dist(b.at, here)))
    }

    /// What the minimap overlay draws: the drop-off as a mark when it's on
    /// the minimap (`radius` small tiles to its rim), else the direction
    /// and distance for a rim arc (no max range: it's where you're going).
    pub fn overlay(&self, dropoffs: &[Dropoff], here: (f64, f64), radius: f64) -> Option<Overlay> {
        let d = self.nearest(dropoffs, here)?;
        let distance = dist(d.at, here);
        Some(if distance <= radius {
            Overlay::OnMap(d.at)
        } else {
            Overlay::Rim { angle: (d.at.1 - here.1).atan2(d.at.0 - here.0), distance }
        })
    }
}

/// The minimap overlay's traderun layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Overlay {
    /// The drop-off is on the minimap (small tiles).
    OnMap((f64, f64)),
    /// Off it: a rim arc. Radians, atan2(dz, dx) (0 = east, π/2 = north);
    /// small tiles.
    Rim { angle: f64, distance: f64 },
}

/// "Contract ending" / "Contract expired" alerts: once each per contract
/// (by shipment and end time, so the next contract alerts again), only
/// while the shipment is carried. A contract first seen already past the
/// warning (app start) doesn't warn, but still says when it expires.
#[derive(Default)]
pub struct ContractCue {
    /// Contracts seen: (contract buff id, end) → (warned, expired told).
    seen: Vec<((i64, i64), bool, bool)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cue {
    Ending,
    Expired,
}

impl ContractCue {
    pub fn update(&mut self, contracts: &[Contract], now: f64) -> Vec<(Contract, Cue)> {
        let mut out = Vec::new();
        let keys: Vec<(i64, i64)> =
            contracts.iter().filter_map(|c| Some((c.route.contract, c.ends_at? as i64))).collect();
        self.seen.retain(|(k, _, _)| keys.contains(k));
        for c in contracts {
            let Some(end) = c.ends_at else { continue };
            let key = (c.route.contract, end as i64);
            let left = end - now;
            let i = match self.seen.iter().position(|(k, _, _)| *k == key) {
                Some(i) => i,
                None => {
                    // First sight: already in the warning time is no news.
                    self.seen.push((key, left <= WARN_BEFORE, left <= 0.0));
                    continue;
                }
            };
            let (_, warned, expired) = &mut self.seen[i];
            if left <= 0.0 && !*expired {
                *expired = true;
                *warned = true;
                out.push((*c, Cue::Expired));
            } else if left <= WARN_BEFORE && !*warned {
                *warned = true;
                out.push((*c, Cue::Ending));
            }
        }
        out
    }
}

/// Stopped walking: no position change for this long (updates come ~1/s
/// while walking).
pub const STOPPED_AFTER: f64 = 3.0;
/// Same, while the game isn't in front (user request: "can stopped
/// walking be instant if the game is not focused"): as soon as the next
/// ~1/s position update is missing. Not lower: updates aren't exactly 1s
/// apart, and a late one would sound mid-walk.
pub const STOPPED_AFTER_AWAY: f64 = 1.5;
/// Stopping this close to the drop-off (small tiles) is delivering, not
/// news.
pub const AT_DROPOFF: f64 = 15.0;

/// "Stopped walking" sound (user request: "an optional sound alert when
/// you stop walking when doing a delivery"): once each time the player
/// stops while carrying a shipment, after having walked with it; not at
/// the drop-off. Walking again re-arms it.
#[derive(Default)]
pub struct StopCue {
    walking: bool,
}

impl StopCue {
    /// `moved_at`: the last position change (Unix s); `after`: how long
    /// standing still counts as stopped (`STOPPED_AFTER`, or
    /// `STOPPED_AFTER_AWAY` while the game isn't in front).
    pub fn update(&mut self, carrying: bool, moved_at: Option<f64>, at_dropoff: bool, after: f64, now: f64) -> bool {
        if !carrying {
            self.walking = false;
            return false;
        }
        if moved_at.is_some_and(|t| now - t < after) {
            self.walking = true;
            return false;
        }
        std::mem::replace(&mut self.walking, false) && !at_dropoff
    }
}

/// "Very close to the drop-off" (small tiles; 10 in the game's units),
/// and how far away it re-arms.
pub const NEAR_DROPOFF: f64 = 30.0;
pub const NEAR_REARM: f64 = 2.0 * NEAR_DROPOFF;

/// "Near the drop-off" sound (user request: "an optional alert when you
/// are very close to the drop-off"): once when the player comes within
/// `NEAR_DROPOFF` of it with a shipment; again only after going past
/// `NEAR_REARM` (or a new shipment). Not at the first sight (app start
/// next to it).
#[derive(Default)]
pub struct NearCue {
    seen: bool,
    near: bool,
}

impl NearCue {
    /// `distance`: to the nearest drop-off taking the carried shipment
    /// (small tiles); None: no shipment, or unknown.
    pub fn update(&mut self, distance: Option<f64>) -> bool {
        let Some(d) = distance else {
            *self = NearCue::default();
            return false;
        };
        let first = !std::mem::replace(&mut self.seen, true);
        if d <= NEAR_DROPOFF && !self.near {
            self.near = true;
            return !first;
        }
        if d > NEAR_REARM {
            self.near = false;
        }
        false
    }
}

fn dist(a: (f64, f64), b: (f64, f64)) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::types::RawBuff;

    fn dropoff(id: &str, resource: i64, at: (f64, f64), region: i64) -> Dropoff {
        Dropoff { id: id.into(), resource, at, region }
    }

    const SWAMP: i64 = 1874511008;
    const SWAMP_CONTRACT: i64 = 1874541012;
    const SWAMP_DROPOFF: i64 = 1874501030;

    #[test]
    fn routes_form_closed_loops_with_unique_ids() {
        for r in &ROUTES {
            // Delivering at `to`, the next shipment there goes on, and the
            // loop comes back to `from`.
            let mut at = r.to;
            let mut steps = 1;
            while at != r.from {
                at = ROUTES.iter().find(|n| n.from == at).expect(at).to;
                steps += 1;
                assert!(steps <= 3, "{} loop too long", r.from);
            }
            assert_eq!(route_for_shipment(r.shipment), Some(r));
            assert_eq!(route_for_dropoff(r.dropoff), Some(r));
        }
        let mut ids: Vec<i64> = ROUTES.iter().flat_map(|r| [r.shipment, r.contract, r.dropoff]).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 36);
        let swamp = route_for_shipment(SWAMP).unwrap();
        assert_eq!((swamp.to, swamp.contract, swamp.dropoff), ("Autumn Forest", SWAMP_CONTRACT, SWAMP_DROPOFF));
    }

    #[test]
    fn carried_contract_takes_its_buff() {
        let buffs = [
            RawBuff { id: 1, start: 100.0, duration: 900.0 },
            RawBuff { id: SWAMP_CONTRACT, start: 1000.0, duration: CONTRACT_SECONDS },
        ];
        // Not a shipment (another cargo) is ignored.
        let c = Contract::carried(&[42, SWAMP], &buffs);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].ends_at, Some(1000.0 + CONTRACT_SECONDS));
        assert_eq!(c[0].left(1000.0), Some(CONTRACT_SECONDS));
        assert_eq!(c[0].left(1e9), Some(0.0));
        assert!((c[0].elapsed_fraction(1000.0 + CONTRACT_SECONDS / 2.0).unwrap() - 0.5).abs() < 1e-9);
        // No buff seen: unknown end.
        let c = Contract::carried(&[SWAMP], &[]);
        assert_eq!((c[0].ends_at, c[0].left(0.0)), (None, None));
        assert!(Contract::carried(&[], &buffs).is_empty());
    }

    #[test]
    fn nearest_dropoff_takes_the_shipment_in_any_region() {
        let c = Contract { route: route_for_shipment(SWAMP).unwrap(), ends_at: None };
        let list = [
            dropoff("a", SWAMP_DROPOFF, (900.0, 0.0), 12),
            dropoff("b", SWAMP_DROPOFF, (400.0, 0.0), 14),
            // Closer, but takes another shipment.
            dropoff("c", 1874501024, (10.0, 0.0), 14),
        ];
        assert_eq!(c.nearest(&list, (0.0, 0.0)).map(|d| d.id.as_str()), Some("b"));
        assert_eq!(c.nearest(&list, (1000.0, 0.0)).map(|d| d.id.as_str()), Some("a"));
        assert_eq!(c.nearest(&list[2..], (0.0, 0.0)), None);
        // On the minimap / off it (north = +z).
        assert_eq!(c.overlay(&list, (400.0, 50.0), 100.0), Some(Overlay::OnMap((400.0, 0.0))));
        match c.overlay(&list, (400.0, -500.0), 100.0) {
            Some(Overlay::Rim { angle, distance }) => {
                assert!((angle - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
                assert_eq!(distance, 500.0);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn near_cue_once_per_approach() {
        let mut cue = NearCue::default();
        // App start right next to it: quiet.
        assert!(!cue.update(Some(10.0)));
        assert!(!cue.update(Some(5.0)));
        // Away (past the re-arm distance), back: once.
        assert!(!cue.update(Some(100.0)));
        assert!(!cue.update(Some(40.0)));
        assert!(cue.update(Some(29.0)));
        assert!(!cue.update(Some(20.0)));
        // Hovering around the line doesn't repeat.
        assert!(!cue.update(Some(45.0)));
        assert!(!cue.update(Some(25.0)));
        // Delivered (no shipment), next one picked up far away, arriving.
        assert!(!cue.update(None));
        assert!(!cue.update(Some(900.0)));
        assert!(cue.update(Some(30.0)));
    }

    #[test]
    fn stop_cue_once_per_stop_with_a_shipment() {
        let mut cue = StopCue::default();
        // Standing still since before: nothing (app start, pick-up).
        assert!(!cue.update(true, Some(0.0), false, STOPPED_AFTER, 100.0));
        // Walking, then stopped for 3s: once.
        assert!(!cue.update(true, Some(100.0), false, STOPPED_AFTER, 101.0));
        assert!(!cue.update(true, Some(101.0), false, STOPPED_AFTER, 103.0));
        assert!(cue.update(true, Some(101.0), false, STOPPED_AFTER, 104.0));
        assert!(!cue.update(true, Some(101.0), false, STOPPED_AFTER, 110.0));
        // Walking again, stopping at the drop-off: quiet.
        assert!(!cue.update(true, Some(111.0), false, STOPPED_AFTER, 112.0));
        assert!(!cue.update(true, Some(111.0), true, STOPPED_AFTER, 115.0));
        // No shipment: never.
        assert!(!cue.update(false, Some(120.0), false, STOPPED_AFTER, 121.0));
        assert!(!cue.update(false, Some(120.0), false, STOPPED_AFTER, 130.0));
        // Game not in front: 1.5s is enough.
        assert!(!cue.update(true, Some(140.0), false, STOPPED_AFTER_AWAY, 141.0));
        assert!(cue.update(true, Some(140.0), false, STOPPED_AFTER_AWAY, 141.5));
    }

    #[test]
    fn cue_warns_then_expires_once_per_contract() {
        let route = route_for_shipment(SWAMP).unwrap();
        let c = Contract { route, ends_at: Some(10_000.0) };
        let mut cue = ContractCue::default();
        // First sight: nothing, even inside the warning time.
        assert!(cue.update(&[c], 10_000.0 - WARN_BEFORE + 1.0).is_empty());
        assert_eq!(cue.update(&[c], 9_999.0), vec![]);
        assert_eq!(cue.update(&[c], 10_000.0), vec![(c, Cue::Expired)]);
        assert!(cue.update(&[c], 10_100.0).is_empty());
        // A new contract: warns, then expires.
        let next = Contract { route, ends_at: Some(20_000.0) };
        assert!(cue.update(&[next], 15_000.0).is_empty());
        assert_eq!(cue.update(&[next], 20_000.0 - WARN_BEFORE), vec![(next, Cue::Ending)]);
        assert!(cue.update(&[next], 19_500.0).is_empty());
        assert_eq!(cue.update(&[next], 20_001.0), vec![(next, Cue::Expired)]);
        // Delivered (not carried anymore): forgotten.
        assert!(cue.update(&[], 20_002.0).is_empty());
    }
}
