//! Slayer (user request: "a feature for tracking mobs and their dens"):
//! the overworld monsters to pick from (by family and variant, each with
//! its own color), what the relay found of the picked ones (dens, herd
//! homes with mobs alive, live mob positions near the player), and what
//! the slayer window and the minimap overlay show of it (the nearest one,
//! what's on the minimap, rim arcs toward what isn't).
//!
//! Data (see AGENTS.md "Slayer"): a **den** is a resource on the map (user:
//! "a den is a type of resource on the map", `resource_desc` 2145270439
//! "Jakyl Den"; the only one on the map, in every region). Herds are
//! where mobs live: `enemy_mob_monitor_state` = one row per live enemy
//! with its type and its herd's home location; mobs roam within ~60
//! small tiles of it (99% of 10,811 in region 14, max 97). A herd with
//! no mob alive has no row. Every Jakyl Den has a Jakyl herd on the same
//! spot (its spawn); most herds have no den.

use std::collections::BTreeSet;

/// One kind of monster that can be tracked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MobKind {
    /// `enemy_desc.enemy_type`.
    pub enemy_type: i64,
    /// The settings group ("Jakyl", "Hive").
    pub family: &'static str,
    /// Its card in the group ("Normal", "Alpha", "King").
    pub variant: &'static str,
    /// The game's name.
    pub name: &'static str,
    /// Dot / triangle / rim arc color (user request: "each mob has its
    /// own color").
    pub color: u32,
    /// Its den's `resource_desc` id, for the kinds that have one.
    pub den: Option<i64>,
}

const fn kind(enemy_type: i64, family: &'static str, variant: &'static str, name: &'static str, color: u32) -> MobKind {
    MobKind { enemy_type, family, variant, name, color, den: None }
}

/// "Jakyl Den" (`resource_desc`; 2,000 health, respawns after 12h): spawns
/// Jakyls (its `enemy_params_id` → `enemy_ai_params_desc` 121645569,
/// type 17). The catalog's other den-like resources aren't on the map
/// (checked in all 9 regions 2026-12-10): Lusul Burrow (one, no
/// enemies), the taming quest's puppy dens, the Enraged Drone Nest, the
/// Araknir spawners (dungeon).
pub const JAKYL_DEN: i64 = 2145270439;

/// The overworld monsters (`enemy_desc` tag "Monster" with an
/// `enemy_ai_params_desc` spawn in a real biome; listed 2026-12-10).
/// Dungeon variants (user request: excluded) only spawn in the "Dev"
/// biome, i.e. from dungeon spawn tables: Subterranean Jakyl / Skitch /
/// Jakyl Protector, Enraged Alpha Jakyl, Cave Skitch, Giant (Hexite)
/// Skitch, Massive Araknir, Araknir Nest, the Starseeker / Immortal
/// mobs and the Feral Sentinel. Small Araknir is in a dungeon too, but
/// also spawns in Volcanic Crag, so it's here. Families: the name's
/// last word, except the hive (Drone, Soldier, Queen).
pub const MOBS: [MobKind; 15] = [
    MobKind { den: Some(JAKYL_DEN), ..kind(17, "Jakyl", "Normal", "Jakyl", 0xff9f0a) },
    kind(18, "Jakyl", "Alpha", "Alpha Jakyl", 0xff453a),
    kind(19, "Jakyl", "King", "King Jakyl", 0xffd60a),
    kind(26, "Umbura", "Normal", "Umbura", 0x64d2ff),
    kind(27, "Umbura", "Alpha", "Alpha Umbura", 0x0a84ff),
    kind(28, "Umbura", "King", "King Umbura", 0x5e5ce6),
    kind(21, "Crab", "Desert", "Desert Crab", 0xc9a26b),
    kind(22, "Crab", "Frost", "Frost Crab", 0xf2f2f7),
    kind(23, "Terratoad", "Normal", "Terratoad", 0x30d158),
    kind(24, "Terratoad", "Swamp", "Swamp Terratoad", 0x8a9a3a),
    kind(29, "Hive", "Drone", "Drone", 0xff7ac8),
    kind(30, "Hive", "Soldier", "Soldier", 0xd1006b),
    kind(31, "Hive", "Queen", "Queen", 0xe8a0ff),
    kind(20, "Skitch", "Normal", "Skitch", 0x00c7be),
    kind(39, "Araknir", "Small", "Small Araknir", 0x9c6b3c),
];

pub fn mob(enemy_type: i64) -> Option<&'static MobKind> {
    MOBS.iter().find(|m| m.enemy_type == enemy_type)
}

/// The families in display order, each with its variants.
pub fn families() -> Vec<(&'static str, Vec<&'static MobKind>)> {
    let mut out: Vec<(&'static str, Vec<&'static MobKind>)> = Vec::new();
    for m in &MOBS {
        match out.iter_mut().find(|(f, _)| *f == m.family) {
            Some((_, list)) => list.push(m),
            None => out.push((m.family, vec![m])),
        }
    }
    out
}

/// A picked kind and what's shown of it (user: "selected mob and/or
/// den"; dens only for kinds that have one). Saved in the settings; a
/// kind with both off isn't kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Target {
    pub enemy_type: i64,
    #[serde(default)]
    pub mobs: bool,
    #[serde(default)]
    pub dens: bool,
}

/// The kinds whose mobs and whose dens are picked (dens only of kinds
/// that have one).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Picked {
    pub mobs: BTreeSet<i64>,
    pub dens: BTreeSet<i64>,
}

impl Picked {
    pub fn new(targets: &[Target]) -> Self {
        let has_den = |t: &&Target| mob(t.enemy_type).is_some_and(|m| m.den.is_some());
        Picked {
            mobs: targets.iter().filter(|t| t.mobs).map(|t| t.enemy_type).collect(),
            dens: targets.iter().filter(|t| t.dens).filter(has_den).map(|t| t.enemy_type).collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.mobs.is_empty() && self.dens.is_empty()
    }
}

/// What the network looks up (one character's feeds; none when the
/// window is off or nothing is picked): the picked kinds, and where the
/// player is (rounded to `NEAR_STEP`, so walking doesn't re-send it all
/// the time).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Interest {
    pub picked: Picked,
    pub near: Option<(f64, f64)>,
}

/// The player's position is passed on rounded to this many small tiles.
pub const NEAR_STEP: f64 = 25.0;
/// Herds within this many small tiles of the player are sent (plus the
/// nearest one per kind and region, wherever it is). Dens are all sent
/// (~90 per region).
pub const HERD_RADIUS: f64 = 400.0;
/// Mobs whose herd is within this many small tiles get their live
/// position looked up (one lookup each), nearest herds first, at most
/// `LIVE_MOBS` per region.
pub const LIVE_RADIUS: f64 = 250.0;
pub const LIVE_MOBS: usize = 60;

pub fn round_near((x, z): (f64, f64)) -> (f64, f64) {
    ((x / NEAR_STEP).round() * NEAR_STEP, (z / NEAR_STEP).round() * NEAR_STEP)
}

/// The max range choices for the rim arcs (user request: "Max-range
/// should be configurable"), in the game's units like the distances
/// shown (small tiles / 3); `u32::MAX` = the whole region.
pub const RANGES: [u32; 5] = [100, 250, 500, 1000, u32::MAX];
pub const DEFAULT_RANGE: u32 = 500;

/// The minimap labels' text size choices (user request: "add a font
/// size option"), px: the names' size; the rim arcs' distances one
/// larger.
pub const TEXT_SIZES: [u32; 5] = [8, 9, 10, 12, 14];
pub const DEFAULT_TEXT_SIZE: u32 = 9;

/// A max range setting in small tiles.
pub fn range_tiles(range: u32) -> f64 {
    if range == u32::MAX { f64::INFINITY } else { range as f64 * 3.0 }
}

/// A distance for the rim arc's label (user: "show the rough distance"),
/// in the game's units (small tiles / 3): tens under 100, fifties under
/// 1,000, then "1.2k".
pub fn rough_distance(tiles: f64) -> String {
    let units = tiles / 3.0;
    if units < 100.0 {
        format!("{}", ((units / 10.0).round() * 10.0).max(10.0))
    } else if units < 975.0 {
        format!("{}", (units / 50.0).round() * 50.0)
    } else {
        format!("{:.1}k", units / 1000.0)
    }
}

/// A den (resource) of a picked kind.
#[derive(Clone, Debug, PartialEq)]
pub struct Den {
    /// `resource_state` entity id.
    pub id: String,
    pub enemy_type: i64,
    /// Small tiles.
    pub at: (f64, f64),
    pub region: i64,
}

/// A herd's home with mobs of a picked kind alive (where its mobs are,
/// for those whose position isn't looked up).
#[derive(Clone, Debug, PartialEq)]
pub struct Herd {
    /// `herd_state` entity id.
    pub id: String,
    pub enemy_type: i64,
    /// Small tiles.
    pub at: (f64, f64),
    /// Mobs alive (monitor rows).
    pub alive: u32,
    pub region: i64,
    /// Its spawn's biome (looked up for the nearest herd per kind only).
    pub biome: Option<String>,
}

/// A live mob of a picked kind near the player.
#[derive(Clone, Debug, PartialEq)]
pub struct Mob {
    pub id: String,
    pub enemy_type: i64,
    pub herd: String,
    pub at: (f64, f64),
    pub region: i64,
}

/// Everything found for the picked kinds (all regions merged).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SlayerData {
    pub dens: Vec<Den>,
    pub herds: Vec<Herd>,
    pub mobs: Vec<Mob>,
    /// Biomes each picked kind spawns in (catalog), by kind.
    pub homes: Vec<(i64, Vec<String>)>,
    /// The region the player is in (the one with their rows).
    pub region: Option<i64>,
}

impl SlayerData {
    pub fn homes_of(&self, enemy_type: i64) -> &[String] {
        self.homes.iter().find(|(t, _)| *t == enemy_type).map(|(_, b)| b.as_slice()).unwrap_or(&[])
    }

    /// Where the target's things are: live mobs (shown as dots), herds
    /// whose mobs aren't looked up standing in for them (not shown; for
    /// the nearest and the rim arc: their mobs are within ~60 tiles), and
    /// dens (triangles), as the target asks.
    fn spots(&self, target: &Target) -> Vec<Spot<'_>> {
        let t = target.enemy_type;
        let mut spots = Vec::new();
        if target.mobs {
            let live: BTreeSet<&str> =
                self.mobs.iter().filter(|m| m.enemy_type == t).map(|m| m.herd.as_str()).collect();
            spots.extend(self.mobs.iter().filter(|m| m.enemy_type == t).map(|m| Spot {
                at: m.at,
                shape: Shape::Mob,
                herd: Some(&m.herd),
                region: m.region,
            }));
            spots.extend(self.herds.iter().filter(|h| h.enemy_type == t && !live.contains(h.id.as_str())).map(|h| Spot {
                at: h.at,
                shape: Shape::Herd,
                herd: Some(&h.id),
                region: h.region,
            }));
        }
        if target.dens {
            spots.extend(self.dens.iter().filter(|d| d.enemy_type == t).map(|d| Spot {
                at: d.at,
                shape: Shape::Den,
                herd: None,
                region: d.region,
            }));
        }
        spots
    }

    /// The target's nearest mob (user: "how far the nearest mob of that
    /// type is"; the nearest den when only dens are shown) from `here`:
    /// where, and the region / biome of its herd.
    pub fn nearest(&self, target: &Target, here: (f64, f64)) -> Option<Nearest> {
        let spot = self
            .spots(target)
            .into_iter()
            .filter(|s| !target.mobs || s.shape != Shape::Den)
            .min_by(|a, b| dist(a.at, here).total_cmp(&dist(b.at, here)))?;
        let herd = spot.herd.and_then(|id| self.herds.iter().find(|h| h.id == id));
        // The nearest herd of the kind in that region has its biome looked
        // up; a mob's own herd may not be that one. A den: none known
        // (its herd spawns from the den, biome "Dev").
        let biome = herd.and_then(|h| h.biome.clone()).or_else(|| {
            self.herds
                .iter()
                .filter(|h| h.enemy_type == target.enemy_type && h.region == spot.region)
                .find_map(|h| h.biome.clone())
        });
        Some(Nearest { at: spot.at, region: spot.region, biome, live: spot.shape == Shape::Mob })
    }

    /// What the minimap overlay draws for the targets, `here` at its
    /// center and `radius` small tiles to its rim: live mobs and dens on
    /// it, and for a target with nothing on it, the direction of its
    /// nearest and how far (user: "when out of range it should display
    /// the direction on the edge of the minimap like a partial border",
    /// "show the rough distance") when it's within `max_range` small
    /// tiles. Only what's in the player's region (user: "only show the
    /// indicators if its in the same region"; unknown region: all).
    pub fn overlay(&self, targets: &[Target], here: (f64, f64), radius: f64, max_range: f64) -> Overlay {
        let mut out = Overlay::default();
        for target in targets {
            let spots: Vec<Spot> =
                self.spots(target).into_iter().filter(|s| self.region.is_none_or(|r| s.region == r)).collect();
            let inside = |s: &&Spot| dist(s.at, here) <= radius;
            let mut any = false;
            for s in spots.iter().filter(inside) {
                match s.shape {
                    Shape::Mob => out.mobs.push((target.enemy_type, s.at)),
                    Shape::Den => out.dens.push((target.enemy_type, s.at)),
                    // Its mobs (not looked up: past the cap) are around
                    // it; not drawn, the rim arc points there.
                    Shape::Herd => {}
                }
                any = any || s.shape != Shape::Herd;
            }
            if any {
                continue;
            }
            if let Some(s) = spots
                .iter()
                .filter(|s| dist(s.at, here) <= max_range)
                .min_by(|a, b| dist(a.at, here).total_cmp(&dist(b.at, here)))
            {
                out.arcs.push(Arc {
                    enemy_type: target.enemy_type,
                    angle: (s.at.1 - here.1).atan2(s.at.0 - here.0),
                    distance: dist(s.at, here),
                });
            }
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    Mob,
    /// A herd standing in for its mobs (not looked up).
    Herd,
    Den,
}

struct Spot<'a> {
    at: (f64, f64),
    shape: Shape,
    /// The mob's herd, or the herd itself.
    herd: Option<&'a str>,
    region: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Nearest {
    pub at: (f64, f64),
    pub region: i64,
    pub biome: Option<String>,
    /// A live position (else a den, or a herd standing in for its mobs).
    pub live: bool,
}

/// The minimap overlay's slayer layer (small tiles; kind per item).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overlay {
    pub mobs: Vec<(i64, (f64, f64))>,
    pub dens: Vec<(i64, (f64, f64))>,
    pub arcs: Vec<Arc>,
}

/// A rim arc toward a kind's nearest off the minimap.
#[derive(Clone, Debug, PartialEq)]
pub struct Arc {
    pub enemy_type: i64,
    /// Radians, atan2(dz, dx): 0 = east, π/2 = north.
    pub angle: f64,
    /// Small tiles.
    pub distance: f64,
}

fn dist(a: (f64, f64), b: (f64, f64)) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn herd(id: &str, t: i64, at: (f64, f64), region: i64, biome: Option<&str>) -> Herd {
        Herd { id: id.into(), enemy_type: t, at, alive: 1, region, biome: biome.map(str::to_string) }
    }

    fn den(id: &str, t: i64, at: (f64, f64), region: i64) -> Den {
        Den { id: id.into(), enemy_type: t, at, region }
    }

    fn mob(id: &str, t: i64, herd: &str, at: (f64, f64)) -> Mob {
        Mob { id: id.into(), enemy_type: t, herd: herd.into(), at, region: 14 }
    }

    #[test]
    fn catalog_has_no_dungeon_mobs_and_groups_families() {
        for dungeon_only in [33, 34, 35, 36, 37, 38, 40, 41, 43] {
            assert!(super::mob(dungeon_only).is_none(), "{dungeon_only}");
        }
        let families = families();
        let jakyl = families.iter().find(|(f, _)| *f == "Jakyl").unwrap();
        assert_eq!(jakyl.1.iter().map(|m| m.variant).collect::<Vec<_>>(), ["Normal", "Alpha", "King"]);
        assert_eq!(families.iter().find(|(f, _)| *f == "Hive").unwrap().1.len(), 3);
        // Every kind its own color.
        let colors: BTreeSet<u32> = MOBS.iter().map(|m| m.color).collect();
        assert_eq!(colors.len(), MOBS.len());
        // Only the Jakyl has a den.
        assert_eq!(MOBS.iter().filter_map(|m| m.den.map(|d| (m.enemy_type, d))).collect::<Vec<_>>(), [(17, JAKYL_DEN)]);
    }

    #[test]
    fn picked_dens_only_for_kinds_with_one() {
        let picked = Picked::new(&[
            Target { enemy_type: 17, mobs: false, dens: true },
            Target { enemy_type: 18, mobs: true, dens: true },
        ]);
        assert_eq!(picked.mobs, BTreeSet::from([18]));
        assert_eq!(picked.dens, BTreeSet::from([17]));
        assert!(Picked::new(&[Target { enemy_type: 18, mobs: false, dens: true }]).is_empty());
    }

    #[test]
    fn nearest_prefers_live_positions_and_names_the_biome() {
        let data = SlayerData {
            herds: vec![
                herd("h1", 17, (100.0, 0.0), 14, Some("Pine Woods")),
                herd("h2", 17, (40.0, 0.0), 14, None),
                herd("h3", 17, (500.0, 0.0), 13, Some("Calm Forest")),
            ],
            dens: vec![den("d1", 17, (35.0, 0.0), 14)],
            mobs: vec![mob("m1", 17, "h2", (30.0, 5.0))],
            ..Default::default()
        };
        let mobs = Target { enemy_type: 17, mobs: true, dens: false };
        let n = data.nearest(&mobs, (0.0, 0.0)).unwrap();
        assert_eq!(n.at, (30.0, 5.0));
        assert!(n.live);
        // h2 has no biome: the region's looked-up one stands in.
        assert_eq!(n.biome.as_deref(), Some("Pine Woods"));
        // Far away: the other region's herd.
        let n = data.nearest(&mobs, (520.0, 0.0)).unwrap();
        assert_eq!((n.region, n.live, n.biome.as_deref()), (13, false, Some("Calm Forest")));
        // Dens only: the nearest den, not the mob.
        let dens = Target { enemy_type: 17, mobs: false, dens: true };
        let n = data.nearest(&dens, (0.0, 0.0)).unwrap();
        assert_eq!((n.at, n.live), ((35.0, 0.0), false));
        // Both: still the nearest mob, even with a den closer.
        let both = Target { enemy_type: 17, mobs: true, dens: true };
        assert_eq!(data.nearest(&both, (36.0, 0.0)).unwrap().at, (30.0, 5.0));
        // Nothing of another kind.
        assert_eq!(data.nearest(&Target { enemy_type: 18, mobs: true, dens: true }, (0.0, 0.0)), None);
    }

    #[test]
    fn overlay_shows_whats_on_the_minimap_and_points_to_the_rest() {
        let data = SlayerData {
            herds: vec![herd("h1", 17, (20.0, 0.0), 14, None), herd("h2", 18, (0.0, 300.0), 14, None)],
            dens: vec![den("d1", 17, (20.0, 0.0), 14)],
            mobs: vec![mob("m1", 17, "h1", (25.0, 3.0)), mob("m2", 17, "h1", (200.0, 0.0))],
            ..Default::default()
        };
        let targets = [
            Target { enemy_type: 17, mobs: true, dens: true },
            Target { enemy_type: 18, mobs: true, dens: false },
        ];
        let o = data.overlay(&targets, (0.0, 0.0), 100.0, f64::INFINITY);
        // The mob and the den on the minimap; the far mob isn't.
        assert_eq!(o.mobs, vec![(17, (25.0, 3.0))]);
        assert_eq!(o.dens, vec![(17, (20.0, 0.0))]);
        // Alpha Jakyl: only its herd (standing in for its mobs), north,
        // 300 tiles.
        assert_eq!(o.arcs.len(), 1);
        assert_eq!((o.arcs[0].enemy_type, o.arcs[0].distance), (18, 300.0));
        assert!((o.arcs[0].angle - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
        // Past the max range: no arc.
        assert!(data.overlay(&targets, (0.0, 0.0), 100.0, 299.0).arcs.is_empty());
        // A herd standing in for mobs (not looked up) isn't drawn, even on
        // the minimap: the arc points to it.
        let o = data.overlay(&targets[1..], (0.0, 250.0), 100.0, f64::INFINITY);
        assert!(o.mobs.is_empty() && o.dens.is_empty());
        assert_eq!(o.arcs.len(), 1);
    }

    #[test]
    fn overlay_only_shows_the_players_region() {
        let mut data = SlayerData {
            herds: vec![herd("h1", 18, (0.0, 300.0), 13, None)],
            dens: vec![den("d1", 17, (10.0, 0.0), 13)],
            region: Some(14),
            ..Default::default()
        };
        let targets =
            [Target { enemy_type: 17, mobs: false, dens: true }, Target { enemy_type: 18, mobs: true, dens: false }];
        assert_eq!(data.overlay(&targets, (0.0, 0.0), 100.0, f64::INFINITY), Overlay::default());
        data.region = Some(13);
        let o = data.overlay(&targets, (0.0, 0.0), 100.0, f64::INFINITY);
        assert_eq!((o.dens.len(), o.arcs.len()), (1, 1));
        // The window's nearest still looks everywhere.
        data.region = Some(14);
        assert!(data.nearest(&targets[0], (0.0, 0.0)).is_some());
    }

    #[test]
    fn rough_distances_and_ranges() {
        // Game units = small tiles / 3.
        assert_eq!(rough_distance(3.0), "10");
        assert_eq!(rough_distance(130.0), "40");
        assert_eq!(rough_distance(380.0), "150");
        assert_eq!(rough_distance(2900.0), "950");
        assert_eq!(rough_distance(3700.0), "1.2k");
        assert_eq!(range_tiles(500), 1500.0);
        assert!(range_tiles(u32::MAX).is_infinite());
        assert!(RANGES.contains(&DEFAULT_RANGE));
        assert!(TEXT_SIZES.contains(&DEFAULT_TEXT_SIZE));
    }

    #[test]
    fn near_is_rounded() {
        assert_eq!(round_near((112.0, -13.0)), (100.0, -25.0));
    }
}
