use std::time::Duration;

use sunrise_claims::{
    BlockBox, BlockPos, ClaimDimension, ClaimError, ClaimMode, ClaimOwner, ClaimsConfig,
    ClaimsManager,
};
use uuid::Uuid;

fn uuid(seed: u8) -> Uuid {
    Uuid::from_bytes([seed; 16])
}

fn pos(x: i32, y: i32, z: i32) -> BlockPos {
    BlockPos::new(x, y, z)
}

fn manager() -> ClaimsManager {
    ClaimsManager::new(ClaimsConfig {
        starting_claim_blocks: 10_000,
        min_claim_blocks: 100,
        ..ClaimsConfig::default()
    })
}

#[test]
fn two_dimensional_claim_costs_area_and_spans_full_height() {
    let mut manager = manager();
    let alice = uuid(1);
    let id = manager
        .create_claim(
            alice,
            pos(0, 64, 0),
            pos(9, 64, 9),
            ClaimDimension::TwoD,
            false,
        )
        .expect("claim should be created");
    let claim = manager.store.get(id).expect("claim exists");
    assert_eq!(claim.block_count(), 100);
    assert_eq!(claim.bounds.min.y, i32::MIN);
    assert_eq!(claim.bounds.max.y, i32::MAX);
    assert_eq!(manager.blocks_for(alice).used, 100);
    assert_eq!(manager.blocks_for(alice).available(), 9_900);
}

#[test]
fn minimum_size_is_enforced() {
    let mut manager = manager();
    let error = manager
        .create_claim(
            uuid(1),
            pos(0, 0, 0),
            pos(8, 0, 8),
            ClaimDimension::TwoD,
            false,
        )
        .expect_err("81 blocks is below the minimum");
    assert_eq!(
        error,
        ClaimError::TooSmall {
            minimum: 100,
            actual: 81
        }
    );
}

#[test]
fn overlapping_claims_are_rejected_without_charging() {
    let mut manager = manager();
    let alice = uuid(1);
    manager
        .create_claim(
            alice,
            pos(0, 0, 0),
            pos(9, 0, 9),
            ClaimDimension::TwoD,
            false,
        )
        .expect("first claim");
    let error = manager
        .create_claim(
            alice,
            pos(5, 0, 5),
            pos(14, 0, 14),
            ClaimDimension::TwoD,
            false,
        )
        .expect_err("overlap must fail");
    assert!(matches!(error, ClaimError::Overlap { .. }));
    assert_eq!(manager.blocks_for(alice).used, 100);
    assert_eq!(manager.store.len(), 1);
}

#[test]
fn three_dimensional_claims_can_stack_but_not_intersect() {
    let mut manager = manager();
    let alice = uuid(1);
    manager
        .create_claim(
            alice,
            pos(0, 0, 0),
            pos(9, 9, 9),
            ClaimDimension::ThreeD,
            false,
        )
        .expect("lower claim");
    manager
        .create_claim(
            alice,
            pos(0, 20, 0),
            pos(9, 29, 9),
            ClaimDimension::ThreeD,
            false,
        )
        .expect("higher claim does not intersect");
    let error = manager
        .create_claim(
            alice,
            pos(0, 5, 0),
            pos(9, 14, 9),
            ClaimDimension::ThreeD,
            false,
        )
        .expect_err("middle claim intersects both");
    assert!(matches!(error, ClaimError::Overlap { .. }));
    assert_eq!(manager.store.len(), 2);
}

#[test]
fn subclaim_is_nested_free_and_wins_point_lookup() {
    let mut manager = manager();
    let alice = uuid(1);
    let parent = manager
        .create_claim(
            alice,
            pos(0, 0, 0),
            pos(19, 0, 19),
            ClaimDimension::TwoD,
            false,
        )
        .expect("parent claim");
    manager.toggle_subdivide(alice);
    let child = manager
        .create_claim(
            alice,
            pos(2, 0, 2),
            pos(7, 0, 7),
            ClaimDimension::TwoD,
            false,
        )
        .expect("subclaim");
    let child_claim = manager.store.get(child).expect("child exists");
    assert_eq!(child_claim.parent, Some(parent));
    assert_eq!(child_claim.owner, ClaimOwner::Player(alice));
    assert_eq!(manager.blocks_for(alice).used, 400);
    assert_eq!(
        manager.store.claim_at(pos(3, 0, 3)).map(|c| c.id),
        Some(child)
    );
    assert_eq!(
        manager.store.claim_at(pos(15, 0, 15)).map(|c| c.id),
        Some(parent)
    );
}

#[test]
fn overlapping_sibling_subclaims_are_rejected() {
    let mut manager = manager();
    let alice = uuid(1);
    manager
        .create_claim(
            alice,
            pos(0, 0, 0),
            pos(19, 0, 19),
            ClaimDimension::TwoD,
            false,
        )
        .expect("parent");
    manager.toggle_subdivide(alice);
    manager
        .create_claim(
            alice,
            pos(2, 0, 2),
            pos(5, 0, 5),
            ClaimDimension::TwoD,
            false,
        )
        .expect("first subclaim");
    let error = manager
        .create_claim(
            alice,
            pos(0, 0, 0),
            pos(3, 0, 3),
            ClaimDimension::TwoD,
            false,
        )
        .expect_err("siblings cannot overlap");
    assert!(matches!(error, ClaimError::Overlap { .. }), "{error:?}");
}

#[test]
fn abandoning_a_claim_refunds_its_blocks() {
    let mut manager = manager();
    let alice = uuid(1);
    manager
        .create_claim(
            alice,
            pos(0, 0, 0),
            pos(9, 0, 9),
            ClaimDimension::TwoD,
            false,
        )
        .expect("claim");
    let result = manager
        .abandon_claim(alice, pos(5, 0, 5), false)
        .expect("abandon");
    assert_eq!(result.refunded, 100);
    assert_eq!(result.removed.len(), 1);
    assert_eq!(manager.blocks_for(alice).used, 0);
    assert!(manager.store.is_empty());
}

#[test]
fn playtime_accrues_claim_blocks() {
    let mut manager = ClaimsManager::new(ClaimsConfig {
        starting_claim_blocks: 0,
        claim_block_accrual_per_hour: 120,
        ..ClaimsConfig::default()
    });
    let alice = uuid(1);
    assert_eq!(
        manager.accrue_playtime(alice, Duration::from_secs(3_600)),
        120
    );
    assert_eq!(manager.blocks_for(alice).available(), 120);
}

#[test]
fn extension_charges_only_the_growth() {
    let mut manager = manager();
    let alice = uuid(1);
    let id = manager
        .create_claim(
            alice,
            pos(0, 0, 0),
            pos(9, 0, 9),
            ClaimDimension::TwoD,
            false,
        )
        .expect("claim");
    let grown = BlockBox::full_height(pos(0, 0, 0), pos(9, 0, 19));
    let (claim, charged) = manager
        .extend_claim(alice, id, grown, false)
        .expect("extend");
    assert_eq!(claim.block_count(), 200);
    assert_eq!(charged, 100);
    assert_eq!(manager.blocks_for(alice).used, 200);
    let error = manager
        .extend_claim(
            alice,
            id,
            BlockBox::full_height(pos(0, 0, 0), pos(4, 0, 4)),
            false,
        )
        .expect_err("shrinking is not an extension");
    assert_eq!(error, ClaimError::CannotShrink);
}

#[test]
fn chunk_mode_claims_a_full_chunk() {
    let mut manager = manager();
    let alice = uuid(1);
    manager.set_claim_mode(alice, ClaimMode::Chunk);
    let outcome = manager
        .claim_with_tool(alice, pos(20, 64, 20), ClaimDimension::TwoD)
        .expect("chunk claim");
    let sunrise_claims::ClaimOutcome::Created(id) = outcome else {
        panic!("chunk mode claims immediately");
    };
    assert_eq!(manager.store.get(id).map(|c| c.block_count()), Some(256));
}

#[test]
fn golden_shovel_needs_two_corners() {
    let mut manager = manager();
    let alice = uuid(1);
    let first = manager
        .claim_with_tool(alice, pos(0, 0, 0), ClaimDimension::TwoD)
        .expect("first click");
    assert!(matches!(first, sunrise_claims::ClaimOutcome::Pending(_)));
    let second = manager
        .claim_with_tool(alice, pos(9, 0, 9), ClaimDimension::TwoD)
        .expect("second click");
    assert!(matches!(second, sunrise_claims::ClaimOutcome::Created(_)));
    assert_eq!(manager.store.len(), 1);
}

#[test]
fn admin_claims_are_free() {
    let mut manager = manager();
    let admin = uuid(9);
    let id = manager
        .create_claim(
            admin,
            pos(0, 0, 0),
            pos(9, 0, 9),
            ClaimDimension::TwoD,
            true,
        )
        .expect("admin claim");
    assert_eq!(
        manager.store.get(id).map(|c| c.owner),
        Some(ClaimOwner::Admin)
    );
    assert_eq!(manager.blocks_for(admin).used, 0);
}

#[test]
fn directory_resolves_names_case_insensitively() {
    let mut manager = manager();
    let alice = uuid(1);
    manager.register_player("Alice", alice);
    assert_eq!(manager.directory.resolve("alice"), Some(alice));
    assert_eq!(manager.directory.name_of(alice), Some("Alice"));
}

#[test]
fn trust_is_ordered_and_parseable() {
    use sunrise_claims::TrustLevel;
    assert!(TrustLevel::Permission.satisfies(TrustLevel::Build));
    assert!(TrustLevel::Build.satisfies(TrustLevel::Container));
    assert!(!TrustLevel::Access.satisfies(TrustLevel::Build));
    assert_eq!(TrustLevel::parse("CONTAINER"), Some(TrustLevel::Container));
    assert_eq!(TrustLevel::parse("nonsense"), None);
}
