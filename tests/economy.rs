use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use sunrise_claims::{ClaimEconomy, ClaimError, ClaimsConfig, ClaimsManager, EconomyClaimBlocks};
use uuid::Uuid;

#[derive(Default)]
struct MockEconomy {
    balances: Mutex<BTreeMap<Uuid, f64>>,
    deny: bool,
}

impl MockEconomy {
    fn with_balance(player: Uuid, balance: f64) -> Self {
        let economy = Self::default();
        economy
            .balances
            .lock()
            .expect("balance lock")
            .insert(player, balance);
        economy
    }
}

impl ClaimEconomy for MockEconomy {
    fn balance(&self, player: Uuid) -> f64 {
        self.balances
            .lock()
            .expect("balance lock")
            .get(&player)
            .copied()
            .unwrap_or(0.0)
    }

    fn withdraw(&self, player: Uuid, amount: f64) -> bool {
        if self.deny {
            return false;
        }
        let mut balances = self.balances.lock().expect("balance lock");
        let balance = balances.entry(player).or_insert(0.0);
        if *balance < amount {
            return false;
        }
        *balance -= amount;
        true
    }

    fn deposit(&self, player: Uuid, amount: f64) -> bool {
        if self.deny {
            return false;
        }
        *self
            .balances
            .lock()
            .expect("balance lock")
            .entry(player)
            .or_insert(0.0) += amount;
        true
    }
}

fn uuid(seed: u8) -> Uuid {
    Uuid::from_bytes([seed; 16])
}

fn config() -> ClaimsConfig {
    ClaimsConfig {
        starting_claim_blocks: 0,
        buy_price_per_block: 2.0,
        sell_price_per_block: 0.5,
        ..ClaimsConfig::default()
    }
}

#[test]
fn buying_claim_blocks_withdraws_and_credits() {
    let player = uuid(1);
    let economy = Arc::new(MockEconomy::with_balance(player, 500.0));
    let mut manager = ClaimsManager::with_economy(config(), economy.clone());
    let ledger = manager.buy_claim_blocks(player, 100).expect("purchase");
    assert_eq!(ledger.bonus, 100);
    assert_eq!(ledger.available(), 100);
    assert_eq!(economy.balance(player), 300.0);
}

#[test]
fn selling_claim_blocks_deposits_and_debits() {
    let player = uuid(1);
    let economy = Arc::new(MockEconomy::with_balance(player, 500.0));
    let mut manager = ClaimsManager::with_economy(config(), economy.clone());
    manager.buy_claim_blocks(player, 100).expect("purchase");
    let (ledger, income) = manager.sell_claim_blocks(player, 40).expect("sale");
    assert_eq!(ledger.available(), 60);
    assert_eq!(income, 20.0);
    assert_eq!(economy.balance(player), 320.0);
}

#[test]
fn insufficient_funds_are_rejected() {
    let player = uuid(1);
    let economy = Arc::new(MockEconomy::with_balance(player, 10.0));
    let mut manager = ClaimsManager::with_economy(config(), economy);
    let error = manager
        .buy_claim_blocks(player, 100)
        .expect_err("cannot afford");
    assert_eq!(error, ClaimError::EconomyRejected);
    assert_eq!(manager.blocks_for(player).available(), 0);
}

#[test]
fn selling_more_than_owned_is_rejected() {
    let player = uuid(1);
    let economy = Arc::new(MockEconomy::with_balance(player, 500.0));
    let mut manager = ClaimsManager::with_economy(config(), economy);
    manager.buy_claim_blocks(player, 10).expect("purchase");
    let error = manager
        .sell_claim_blocks(player, 11)
        .expect_err("not enough blocks");
    assert!(matches!(error, ClaimError::InsufficientOwnedBlocks { .. }));
}

#[test]
fn economy_is_required_for_trade() {
    let mut manager = ClaimsManager::new(config());
    assert_eq!(
        manager.buy_claim_blocks(uuid(1), 10),
        Err(ClaimError::EconomyUnavailable)
    );
    assert_eq!(
        manager.sell_claim_blocks(uuid(1), 10),
        Err(ClaimError::EconomyUnavailable)
    );
}

#[test]
fn zero_amount_is_rejected() {
    let player = uuid(1);
    let economy = Arc::new(MockEconomy::with_balance(player, 100.0));
    let mut manager = ClaimsManager::with_economy(config(), economy);
    assert_eq!(
        manager.buy_claim_blocks(player, 0),
        Err(ClaimError::InvalidAmount)
    );
}

#[test]
fn quotes_follow_configured_prices() {
    let config = config();
    let buy = EconomyClaimBlocks::buy_quote(&config, 10);
    assert_eq!(buy.total(), 20.0);
    let sell = EconomyClaimBlocks::sell_quote(&config, 10);
    assert_eq!(sell.total(), 5.0);
    assert!(config.buy_summary(10).contains("20.00"));
}

#[cfg(feature = "vault")]
#[test]
fn vault_economy_adapter_moves_money() {
    use std::sync::Arc;

    use sunrise_claims::economy::VaultEconomy;
    use sunrise_vault::{Economy, MemoryEconomy, PlayerRef};

    let player = uuid(1);
    let vault = Arc::new(MemoryEconomy::new());
    let reference = PlayerRef::by_uuid(player);
    assert!(vault.create_player_account(&reference, None));
    assert!(
        vault
            .deposit_player(&reference, None, 100.0)
            .transaction_success()
    );

    let mut manager =
        ClaimsManager::with_economy(config(), Arc::new(VaultEconomy::new(vault.clone())));
    let ledger = manager.buy_claim_blocks(player, 10).expect("purchase");
    assert_eq!(ledger.bonus, 10);
    assert_eq!(vault.get_balance(&reference, None), 80.0);

    let (ledger, income) = manager.sell_claim_blocks(player, 4).expect("sale");
    assert_eq!(ledger.available(), 6);
    assert_eq!(income, 2.0);
    assert_eq!(vault.get_balance(&reference, None), 82.0);
}
