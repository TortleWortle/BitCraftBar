//! Traderunning: the shipments the character carries, and where every
//! drop-off is (see `core::traderun`).

use super::Feed;
use super::tables::{InventoryState, LocationState, ResourceState};
use crate::core::traderun::{Dropoff, ROUTES, route_for_dropoff};
use crate::core::types::OVERWORLD;

pub(super) fn queries(u: &str) -> Vec<String> {
    let mut q = vec![
        // The character's inventories (a carried shipment is cargo there).
        format!("SELECT * FROM inventory_state WHERE owner_entity_id = {u}"),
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

impl Feed {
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
        assert_eq!(queries("7").len(), 2 + ROUTES.len());
    }
}
