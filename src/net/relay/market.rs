//! Trades other players offer the character, and filled market orders
//! waiting to be collected.

use std::collections::BTreeSet;

use super::{Feed, Regions};
use crate::net::NetEvent;
use super::tables::{ClosedListingState, TradeSessionState};
use crate::core::types::{MarketCollect, TradeOffer};

pub(super) fn queries(u: &str) -> Vec<String> {
    vec![
        // Trades other players start with the character.
        format!("SELECT * FROM trade_session_state WHERE acceptor_entity_id = {u}"),
        // Filled market orders waiting at a market (region of the market).
        format!("SELECT * FROM closed_listing_state WHERE owner_entity_id = {u}"),
    ]
}

/// Merge rule: trade sessions live in the region the players are in.
pub(in crate::net) fn merge_trades(regions: &Regions) -> Option<NetEvent> {
    Some(NetEvent::TradeOffers(regions.merge_by(|d| &d.trades, |t| t.id.as_str())))
}

/// Merge rule: filled orders sit in the market's region; one entry per
/// region, ascending.
pub(in crate::net) fn merge_market(regions: &Regions) -> Option<NetEvent> {
    let mut market: Vec<MarketCollect> = regions.iter().filter_map(|d| d.market.clone()).collect();
    market.sort_by_key(|m| m.region);
    Some(NetEvent::MarketCollect(market))
}

impl Feed {
    /// Trade partner names.
    pub(super) fn market_lookups(&self, q: &mut BTreeSet<String>) {
        for id in self.store.all::<TradeSessionState>().filter_map(|t| t.initiator) {
            q.insert(format!("SELECT * FROM player_username_state WHERE entity_id = {id}"));
        }
    }

    /// Trades offered to the character (status 0 = offered).
    pub(super) fn trade_offers(&self) -> Vec<TradeOffer> {
        self.store
            .all::<TradeSessionState>()
            .filter(|t| t.status == Some(0))
            .map(|t| TradeOffer { from: t.initiator.as_deref().and_then(|i| self.player_name(i)), id: t.id })
            .collect()
    }

    /// Filled orders to collect: coins = item 1 (not cargo). None when
    /// there's nothing.
    pub(super) fn market(&self, region: i64) -> Option<MarketCollect> {
        let mut m = MarketCollect { region, coins: 0, items: 0 };
        let mut any = false;
        for listing in self.store.all::<ClosedListingState>() {
            any = true;
            if listing.item == Some(1) && !listing.cargo {
                m.coins += listing.quantity;
            } else {
                m.items += listing.quantity;
            }
        }
        any.then_some(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::relay::testing::update;

    #[test]
    fn trade_offers_with_initiator_name() {
        let mut feed = Feed::new("7".into());
        feed.store.apply(&[
            update("trade_session_state", &[], &[
                // Offered by 9 (status 0) and an already accepted one (1).
                "[500, [0, {}], 9, 7, [], [], [1700000000000000], \"\"]",
                "[501, [1, {}], 8, 7, [], [], [1700000000000000], \"\"]",
            ]),
            update("player_username_state", &[], &["[9, \"Trader\"]", "[7, \"Me\"]"]),
        ]);
        assert_eq!(feed.trade_offers(), vec![TradeOffer { id: "500".into(), from: Some("Trader".into()) }]);
        // The character's own name isn't confused with the partner's.
        assert_eq!(feed.username().as_deref(), Some("Me"));
        // Both partners' names are looked up.
        let wanted = feed.wanted_lookups();
        assert!(wanted.contains("SELECT * FROM player_username_state WHERE entity_id = 9"));
        assert!(wanted.contains("SELECT * FROM player_username_state WHERE entity_id = 8"));
    }

    #[test]
    fn market_collect_sums_coins_and_items() {
        let mut feed = Feed::new("7".into());
        assert_eq!(feed.market(14), None);
        feed.store.apply(&[update("closed_listing_state", &[], &[
            // Subscribe reply (object stack) and update (array stack).
            "{\"entity_id\":1,\"owner_entity_id\":7,\"claim_entity_id\":3,\"item_stack\":{\"item_id\":1,\"quantity\":942,\"item_type\":[0,{}],\"durability\":[1,{}]},\"timestamp\":{\"__timestamp_micros_since_unix_epoch__\":1}}",
            "[2, 7, 3, [686903785, 2, [0, {}], [1, {}]], [1]]",
            // Cargo with id 1 isn't coins.
            "[3, 7, 3, [1, 5, [1, {}], [1, {}]], [1]]",
        ])]);
        assert_eq!(feed.market(14), Some(MarketCollect { region: 14, coins: 942, items: 7 }));
    }
}
