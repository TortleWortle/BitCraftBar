//! The current prospecting search and where its next step probably is
//! (see `core::prospecting`).

use super::Feed;
use super::tables::{CrumbTrailExposedState, MobileEntityState, ProspectingDesc, ProspectingState};
use crate::core::prospecting::{self, Prospect};
use crate::core::types::OVERWORLD;

/// Positions kept for finding where a prospecting ping was made.
const POSITIONS_KEPT: usize = 64;

pub(super) fn queries(u: &str) -> Vec<String> {
    vec![
        // The current search (distance + pointer angle to the next step
        // at the last ping) and its name.
        format!("SELECT * FROM prospecting_state WHERE entity_id = {u}"),
        format!("SELECT prospecting_desc.* FROM prospecting_desc JOIN prospecting_state ON prospecting_desc.id = prospecting_state.prospecting_id WHERE prospecting_state.entity_id = {u}"),
        // Steps of the search already uncovered (prospecting window's map).
        format!("SELECT crumb_trail_exposed_state.* FROM crumb_trail_exposed_state JOIN prospecting_state ON crumb_trail_exposed_state.crumb_trail_entity_id = prospecting_state.crumb_trail_entity_id WHERE prospecting_state.entity_id = {u}"),
    ]
}

impl Feed {
    /// Remembers the current position with the time the player last moved,
    /// overworld only.
    fn record_position(&mut self) {
        let Some(row) = self.store.by_id::<MobileEntityState>(&self.user) else { return };
        let (Some(at), Some(x), Some(z)) = (row.moved_at_ms, row.x, row.z) else { return };
        if row.dimension != Some(OVERWORLD) {
            return;
        }
        let entry = (at as f64 / 1000.0, x as f64 / 1000.0, z as f64 / 1000.0);
        if self.positions.back() != Some(&entry) {
            self.positions.push_back(entry);
            if self.positions.len() > POSITIONS_KEPT {
                self.positions.pop_front();
            }
        }
    }

    /// The current search (user request: estimated location of the next
    /// step). The estimate starts where the player stood at the ping: the
    /// last position whose movement time isn't after it.
    pub(super) fn prospect(&mut self) -> Option<Prospect> {
        self.record_position();
        let search = self.store.all::<ProspectingState>().next()?;
        let pinged_at = search.pinged_at?;
        let name = search
            .prospecting
            .and_then(|id| self.store.by_num::<ProspectingDesc>(id))
            .and_then(|d| d.name)
            .unwrap_or_else(|| "Prospecting".into());
        let angles = search.angles?;
        let distance = search.distance?;
        let origin = self.positions.iter().rev().find(|(at, _, _)| *at <= pinged_at + 0.5).map(|&(_, x, z)| (x, z));
        let target = origin.and_then(|o| prospecting::estimate(o, distance, &angles));
        let trail = search.trail?;
        let found = self.store.by_id::<CrumbTrailExposedState>(&trail).map(|e| e.found).unwrap_or_default();
        Some(Prospect {
            trail,
            name,
            completed: search.completed?,
            total: search.total?,
            pinged_at,
            origin,
            distance,
            angles: prospecting::angle_range(&angles).unwrap_or_default(),
            target,
            found,
            earlier_ping: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::relay::testing::update;

    #[test]
    fn prospect_from_the_ping_position() {
        let mut feed = Feed::new("7".into());
        // Live shapes (region 18): standing still since before the ping.
        feed.store.apply(&[
            update("mobile_entity_state", &[], &[
                r#"{"entity_id": 7, "chunk_index": 1, "timestamp": 1796151599742, "location_x": 17907510, "location_z": 24598066, "destination_x": 17907510, "destination_z": 24598066, "dimension": 1, "is_walking": false}"#,
            ]),
            update("prospecting_state", &[], &[
                r#"{"entity_id": 7, "prospecting_id": 126942728, "crumb_trail_entity_id": 9, "completed_steps": 0, "ongoing_step": 0, "total_steps": 11, "next_crumb_angle": [-2.7807488, -2.5668578], "last_prospection_timestamp": {"__timestamp_micros_since_unix_epoch__": 1796151618414053}, "contribution": 0, "to_next_node": 61.543}"#,
            ]),
            update("prospecting_desc", &[], &[r#"{"id": 126942728, "name": "Argent Ore Prospecting"}"#]),
        ]);
        let p = feed.prospect().unwrap();
        assert_eq!((p.short_name().as_str(), p.completed, p.total, p.trail.as_str()), ("Argent Ore", 0, 11, "9"));
        assert!(p.found.is_empty());
        assert_eq!(p.target_string().as_deref(), Some("N 8190 E 5951"));
        // Walked off, then pinged again (step found): the estimate starts
        // where the player stood at that ping, not where they are now.
        feed.store.apply(&[update(
            "mobile_entity_state",
            &["[7, 1, 1796151599742, 17907510, 24598066, 17907510, 24598066, 1, false]"],
            &["[7, 1, 1796151640000, 17853000, 24570000, 17853000, 24570000, 1, false]"],
        )]);
        feed.prospect();
        feed.store.apply(&[update(
            "mobile_entity_state",
            &["[7, 1, 1796151640000, 17853000, 24570000, 17853000, 24570000, 1, false]"],
            &["[7, 1, 1796151660000, 17800000, 24500000, 17800000, 24500000, 1, true]"],
        )]);
        feed.store.apply(&[update(
            "prospecting_state",
            &[],
            &["[7, 126942728, 9, 1, 1, 11, [0.0], [1796151650000000], 3, 30.0]"],
        )]);
        feed.store.apply(&[update(
            "crumb_trail_exposed_state",
            &[],
            &[r#"{"crumb_trail_entity_id": 9, "exposed_locations": [[17853, 24570, 1]], "exposed_herd_entity_id": 0}"#],
        )]);
        let p = feed.prospect().unwrap();
        assert_eq!(p.completed, 1);
        assert_eq!(p.found, vec![(17853.0, 24570.0)]);
        assert_eq!(p.origin, Some((17853.0, 24570.0)));
        let (x, z) = p.target.unwrap();
        assert!((x - 17883.0).abs() < 0.01 && (z - 24570.0).abs() < 0.01, "{x}, {z}");
        // Pinged before the first known position: unknown.
        let mut fresh = Feed::new("7".into());
        fresh.store.apply(&[
            update("mobile_entity_state", &[], &["[7, 1, 1796151660000, 17800000, 24500000, 17800000, 24500000, 1, false]"]),
            update("prospecting_state", &[], &["[7, 126942728, 9, 1, 1, 11, [0.0], [1796151650000000], 3, 30.0]"]),
        ]);
        assert_eq!(fresh.prospect().unwrap().target, None);
    }
}
