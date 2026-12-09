use uuid::Uuid;

use crate::config::ClaimsConfig;

/// Minimal economy seam. `sunrise-vault` supplies an adapter behind the
/// `vault` feature; tests and embedders can implement it directly.
pub trait ClaimEconomy: Send + Sync {
    fn balance(&self, player: Uuid) -> f64;
    fn withdraw(&self, player: Uuid, amount: f64) -> bool;
    fn deposit(&self, player: Uuid, amount: f64) -> bool;

    fn format(&self, amount: f64) -> String {
        format!("{amount:.2}")
    }
}

/// A priced claim-block transaction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClaimPurchase {
    pub blocks: u64,
    pub unit_price: f64,
}

impl ClaimPurchase {
    pub fn total(&self) -> f64 {
        self.blocks as f64 * self.unit_price
    }
}

/// Price helpers kept out of the manager so quoting is testable without state.
pub struct EconomyClaimBlocks;

impl EconomyClaimBlocks {
    pub fn buy_quote(config: &ClaimsConfig, blocks: u64) -> ClaimPurchase {
        ClaimPurchase {
            blocks,
            unit_price: config.buy_price_per_block,
        }
    }

    pub fn sell_quote(config: &ClaimsConfig, blocks: u64) -> ClaimPurchase {
        ClaimPurchase {
            blocks,
            unit_price: config.sell_price_per_block,
        }
    }
}

#[cfg(feature = "vault")]
pub mod vault {
    use std::sync::Arc;

    use sunrise_vault::{Economy, PlayerRef};
    use uuid::Uuid;

    use super::ClaimEconomy;

    /// Bridges the crate's economy seam onto a `sunrise-vault` economy provider.
    pub struct VaultEconomy {
        economy: Arc<dyn Economy>,
    }

    impl VaultEconomy {
        pub fn new(economy: Arc<dyn Economy>) -> Self {
            Self { economy }
        }
    }

    impl ClaimEconomy for VaultEconomy {
        fn balance(&self, player: Uuid) -> f64 {
            self.economy.get_balance(&PlayerRef::by_uuid(player), None)
        }

        fn withdraw(&self, player: Uuid, amount: f64) -> bool {
            self.economy
                .withdraw_player(&PlayerRef::by_uuid(player), None, amount)
                .transaction_success()
        }

        fn deposit(&self, player: Uuid, amount: f64) -> bool {
            self.economy
                .deposit_player(&PlayerRef::by_uuid(player), None, amount)
                .transaction_success()
        }

        fn format(&self, amount: f64) -> String {
            self.economy.format(amount)
        }
    }
}

#[cfg(feature = "vault")]
pub use vault::VaultEconomy;
