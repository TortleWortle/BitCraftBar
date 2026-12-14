//! Traderunning: the shipments the character carries, and where every
//! drop-off is (see `core::traderun`).

use super::{Feed, Regions};
use std::collections::BTreeSet;

use super::tables::{DeployableDesc, DeployableState, InventoryState, LocationState, MountingState, PathfindingDesc, ResourceState};
use crate::core::route::{Mover, WORLD_PER_TILE};
use crate::core::traderun::{Dropoff, ROUTES, route_for_dropoff};
use crate::core::types::OVERWORLD;
use crate::net::NetEvent;

pub(super) fn queries(u: &str) -> Vec<String> {
    let mut q = vec![
        // The character's inventories (a carried shipment is cargo there).
        format!("SELECT * FROM inventory_state WHERE owner_entity_id = {u}"),
        // What the character rides (route planning: speeds, water, cliffs).
        format!("SELECT * FROM mounting_state WHERE entity_id = {u}"),
        // Every drop-off node (~9 per region; an OR on one table is fast).
        format!(
            "SELECT * FROM resource_state WHERE {}",
            ROUTES.iter().map(|r| format!("resource_id = {}", r.dropoff)).collect::<Vec<_>>().join(" OR ")
        ),
    ];
    // Their locations: one join per node type (an OR in a join took the
    // relay 5s to answer, one each well under a millisecond; checked live).
    for r in &ROUTES {
        q.push(format!(
            "SELECT l.* FROM location_state l JOIN resource_state r ON l.entity_id = r.entity_id WHERE r.resource_id = {}",
            r.dropoff
        ));
    }
    q
}

/// Merge rule: drop-off nodes stay in their region.
pub(in crate::net) fn merge_dropoffs(regions: &Regions) -> Option<NetEvent> {
    Some(NetEvent::Dropoffs(regions.merge_by(|d| &d.dropoffs, |d| d.id.as_str())))
}

impl Feed {
    /// The ridden mount's catalog rows: its deployable, the deployable's
    /// type, the type's pathfinding rules.
    pub(super) fn traderun_lookups(&self, q: &mut BTreeSet<String>) {
        let Some(deployable) = self.riding() else { return };
        q.insert(format!("SELECT * FROM deployable_state_v2 WHERE entity_id = {deployable}"));
        let Some(desc) = self.store.by_id::<DeployableState>(&deployable).and_then(|d| d.desc) else { return };
        q.insert(format!("SELECT * FROM deployable_desc WHERE id = {desc}"));
        if let Some(p) = self.store.by_num::<DeployableDesc>(desc).and_then(|d| d.pathfinding) {
            q.insert(format!("SELECT * FROM pathfinding_desc WHERE id = {p}"));
        }
    }

    /// The deployable the character steers (slot 0), if any.
    fn riding(&self) -> Option<String> {
        let m = self.store.by_id::<MountingState>(&self.user)?;
        (m.slot.unwrap_or(0) == 0).then_some(m.deployable).flatten()
    }

    /// How the character moves: its mount once its catalog rows are in,
    /// else on foot. None while riding something not looked up yet.
    pub(super) fn mount(&self) -> Option<Mover> {
        let Some(deployable) = self.riding() else { return Some(Mover::on_foot()) };
        let desc_id = self.store.by_id::<DeployableState>(&deployable)?.desc?;
        let desc = self.store.by_num::<DeployableDesc>(desc_id)?;
        let path = self.store.by_num::<PathfindingDesc>(desc.pathfinding?)?;
        let mut speeds = [0.0; 6];
        for (surface, speed) in &desc.speeds {
            if let Some(s) = speeds.get_mut(*surface as usize) {
                *s = speed / WORLD_PER_TILE;
            }
        }
        let clamp = |v: Option<i64>, default: i32| v.map_or(default, |v| v.clamp(i32::MIN as i64, i32::MAX as i64) as i32);
        Some(Mover {
            name: desc.name,
            speeds,
            min_depth: clamp(path.min_depth, 0),
            max_depth: clamp(path.max_depth, 0),
            climb_up: clamp(path.climb_up, 5),
            climb_down: clamp(path.climb_down, -5).abs(),
            swim_delta: clamp(path.swim_delta, 4),
        })
    }

    /// Cargo the character carries that is a shipment (cargo ids).
    pub(super) fn shipments(&self) -> Vec<i64> {
        let mut out: Vec<i64> = self
            .store
            .all::<InventoryState>()
            .filter(|i| i.owner.as_deref() == Some(self.user.as_str()))
            .flat_map(|i| i.cargo)
            .filter(|c| crate::core::traderun::route_for_shipment(*c).is_some())
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// This region's drop-off nodes on the overworld.
    pub(super) fn dropoffs(&self, region: i64) -> Vec<Dropoff> {
        self.store
            .all::<ResourceState>()
            .filter_map(|r| {
                let resource = r.resource.filter(|id| route_for_dropoff(*id).is_some())?;
                let l = self.store.by_id::<LocationState>(&r.id)?;
                (l.dimension? == OVERWORLD).then_some(Dropoff { id: r.id, resource, at: (l.x?, l.z?), region })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::relay::testing::update;

    #[test]
    fn carried_shipments_from_cargo_pockets() {
        let mut feed = Feed::new("7".into());
        feed.store.apply(&[update("inventory_state", &[], &[
            // Subscribe reply style (object row, array pockets): an item, an
            // empty pocket, the Swamp shipment (cargo), another cargo.
            "{\"entity_id\":70,\"pockets\":[[6000,[0,[905125849,1,[0,[]],[1,[]]]],false],[6000,[1,[]],false],[6000,[0,[1874511008,1,[1,[]],[1,[]]]],false],[6000,[0,[123,1,[1,[]],[1,[]]]],false]],\"inventory_index\":0,\"cargo_index\":0,\"owner_entity_id\":7,\"player_owner_entity_id\":0}",
            // Objects all the way down.
            "[71, [{\"volume\":6000,\"contents\":{\"some\":{\"item_id\":1874511001,\"quantity\":1,\"item_type\":{\"cargo\":[]},\"durability\":{\"none\":[]}}},\"locked\":false}], 1, 1, 7, 0]",
            // Someone else's (a building's) inventory.
            "[72, [[6000,[0,[1874511002,1,[1,[]],[1,[]]]],false]], 0, 0, 99, 0]",
        ])]);
        assert_eq!(feed.shipments(), vec![1874511001, 1874511008]);
    }

    #[test]
    fn mount_from_its_catalog_rows() {
        let mut feed = Feed::new("7".into());
        assert_eq!(feed.mount(), Some(Mover::on_foot()));
        feed.store.apply(&[update("mounting_state", &[], &["[7, 500, 0]"])]);
        assert_eq!(feed.mount(), None);
        feed.store.apply(&[
            update("deployable_state_v2", &[], &["[500, 7, 0, 0, 1894527632, \"\", false, 0]"]),
            update("deployable_desc", &[], &[
                "[1894527632, \"Equous (I)\", 0, 1.0, [1, []], 1534240652, [1, []], false, false, 0.0, [[[0, []], 27.0], [[1, []], 27.0]], true]",
            ]),
            update("pathfinding_desc", &[], &[
                "[1534240652, true, false, false, 0, 4, 4, false, [[6, [2, []]]], [[-6, [2, []]]]]",
            ]),
        ]);
        let m = feed.mount().unwrap();
        assert_eq!(m.name.as_deref(), Some("Equous (I)"));
        assert!((m.speeds[0] - 27.0 / WORLD_PER_TILE).abs() < 1e-9);
        assert_eq!((m.max_depth, m.climb_up, m.climb_down, m.swim_delta), (4, 6, 6, 4));
        assert!(m.max_depth < crate::core::route::SWIM_DEPTH);
    }

    #[test]
    fn dropoffs_with_locations() {
        let mut feed = Feed::new("7".into());
        feed.store.apply(&[
            update("resource_state", &[], &[
                "[500, 1874501030, 2]",
                // A Jakyl den (slayer) isn't a drop-off.
                "[501, 2145270439, 0]",
                // Not located yet.
                "[502, 1874501024, 2]",
            ]),
            update("location_state", &[], &["[500, 1, 29172, 20809, 1]", "[501, 1, 10, 10, 1]"]),
        ]);
        assert_eq!(
            feed.dropoffs(14),
            vec![Dropoff { id: "500".into(), resource: 1874501030, at: (29172.0, 20809.0), region: 14 }]
        );
        assert_eq!(queries("7").len(), 3 + ROUTES.len());
    }
}
