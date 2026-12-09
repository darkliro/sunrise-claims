use sunrise_claims::{
    BlockPos, ClaimDimension, ClaimFlags, ClaimId, ClaimsConfig, ClaimsManager, DenyReason,
    ProtectionAction, ProtectionDecision, ProtectionQuery, TrustLevel,
};
use uuid::Uuid;

fn uuid(seed: u8) -> Uuid {
    Uuid::from_bytes([seed; 16])
}

fn pos(x: i32, z: i32) -> BlockPos {
    BlockPos::new(x, 64, z)
}

fn setup() -> (ClaimsManager, ClaimId) {
    let mut manager = ClaimsManager::new(ClaimsConfig {
        starting_claim_blocks: 10_000,
        min_claim_blocks: 1,
        ..ClaimsConfig::default()
    });
    let alice = uuid(1);
    let id = manager
        .create_claim(alice, pos(0, 0), pos(9, 9), ClaimDimension::TwoD, false)
        .expect("claim");
    (manager, id)
}

fn check(manager: &ClaimsManager, player: Uuid, action: ProtectionAction) -> ProtectionDecision {
    ProtectionQuery::new(&manager.store, &manager.config).check(player, action, pos(5, 5))
}

#[test]
fn strangers_are_denied_every_level() {
    let (manager, _) = setup();
    let stranger = uuid(2);
    for action in [
        ProtectionAction::Access,
        ProtectionAction::Container,
        ProtectionAction::Build,
        ProtectionAction::Manage,
    ] {
        assert_eq!(
            check(&manager, stranger, action),
            ProtectionDecision::Deny(DenyReason::NotTrusted)
        );
    }
}

#[test]
fn access_trust_allows_only_access() {
    let (mut manager, id) = setup();
    let bob = uuid(2);
    manager
        .trust(id, uuid(1), bob, TrustLevel::Access, false)
        .expect("trust");
    assert_eq!(
        check(&manager, bob, ProtectionAction::Access),
        ProtectionDecision::Allow
    );
    assert_eq!(
        check(&manager, bob, ProtectionAction::Container),
        ProtectionDecision::Deny(DenyReason::NotTrusted)
    );
    assert_eq!(
        check(&manager, bob, ProtectionAction::Build),
        ProtectionDecision::Deny(DenyReason::NotTrusted)
    );
}

#[test]
fn container_trust_allows_access_and_containers_not_build() {
    let (mut manager, id) = setup();
    let bob = uuid(2);
    manager
        .trust(id, uuid(1), bob, TrustLevel::Container, false)
        .expect("trust");
    assert_eq!(
        check(&manager, bob, ProtectionAction::Access),
        ProtectionDecision::Allow
    );
    assert_eq!(
        check(&manager, bob, ProtectionAction::Container),
        ProtectionDecision::Allow
    );
    assert_eq!(
        check(&manager, bob, ProtectionAction::Build),
        ProtectionDecision::Deny(DenyReason::NotTrusted)
    );
}

#[test]
fn build_trust_allows_building_not_management() {
    let (mut manager, id) = setup();
    let bob = uuid(2);
    manager
        .trust(id, uuid(1), bob, TrustLevel::Build, false)
        .expect("trust");
    assert_eq!(
        check(&manager, bob, ProtectionAction::Build),
        ProtectionDecision::Allow
    );
    assert_eq!(
        check(&manager, bob, ProtectionAction::Manage),
        ProtectionDecision::Deny(DenyReason::NotTrusted)
    );
}

#[test]
fn permission_trust_allows_management_and_owner_is_always_allowed() {
    let (mut manager, id) = setup();
    let bob = uuid(2);
    manager
        .trust(id, uuid(1), bob, TrustLevel::Permission, false)
        .expect("trust");
    assert_eq!(
        check(&manager, bob, ProtectionAction::Manage),
        ProtectionDecision::Allow
    );
    assert_eq!(
        check(&manager, uuid(1), ProtectionAction::Manage),
        ProtectionDecision::Allow
    );
}

#[test]
fn public_access_flag_opens_only_access() {
    let (mut manager, id) = setup();
    let stranger = uuid(2);
    let flags = ClaimFlags {
        public_access: true,
        ..ClaimFlags::default()
    };
    manager
        .update_flags(id, uuid(1), flags, false)
        .expect("flags");
    assert_eq!(
        check(&manager, stranger, ProtectionAction::Access),
        ProtectionDecision::Allow
    );
    assert_eq!(
        check(&manager, stranger, ProtectionAction::Build),
        ProtectionDecision::Deny(DenyReason::NotTrusted)
    );
}

#[test]
fn subclaims_inherit_parent_trust() {
    let (mut manager, _) = setup();
    let alice = uuid(1);
    let bob = uuid(2);
    manager
        .trust(ClaimId(1), alice, bob, TrustLevel::Build, false)
        .expect("parent trust");
    manager.toggle_subdivide(alice);
    let child = manager
        .create_claim(alice, pos(2, 2), pos(5, 5), ClaimDimension::TwoD, false)
        .expect("subclaim");
    let query = ProtectionQuery::new(&manager.store, &manager.config);
    let result = query.check(bob, ProtectionAction::Build, pos(3, 3));
    assert_eq!(result, ProtectionDecision::Allow);
    assert_eq!(manager.store.claim_at(pos(3, 3)).map(|c| c.id), Some(child));
}

#[test]
fn pvp_needs_mutual_build_trust_inside_a_claim() {
    let (mut manager, id) = setup();
    let alice = uuid(1);
    let bob = uuid(2);
    let stranger = uuid(3);
    let query_at = |manager: &ClaimsManager, attacker, victim| {
        ProtectionQuery::new(&manager.store, &manager.config).check_pvp(attacker, victim, pos(5, 5))
    };
    assert_eq!(
        query_at(&manager, bob, alice),
        ProtectionDecision::Deny(DenyReason::NotTrusted)
    );
    manager
        .trust(id, alice, bob, TrustLevel::Build, false)
        .expect("trust");
    assert_eq!(query_at(&manager, bob, alice), ProtectionDecision::Allow);
    assert_eq!(
        query_at(&manager, bob, stranger),
        ProtectionDecision::Deny(DenyReason::NotTrusted)
    );
}

#[test]
fn pvp_flag_and_wilderness_setting_are_respected() {
    let (mut manager, id) = setup();
    let alice = uuid(1);
    let bob = uuid(2);
    manager
        .trust(id, alice, bob, TrustLevel::Build, false)
        .expect("trust");
    let flags = ClaimFlags {
        pvp: false,
        ..ClaimFlags::default()
    };
    manager
        .update_flags(id, alice, flags, false)
        .expect("flags");
    assert_eq!(
        ProtectionQuery::new(&manager.store, &manager.config).check_pvp(bob, alice, pos(5, 5)),
        ProtectionDecision::Deny(DenyReason::PvpDisabled)
    );

    let outside = pos(500, 500);
    let mut config = manager.config.clone();
    config.wilderness_pvp = false;
    let query = ProtectionQuery::new(&manager.store, &config);
    assert_eq!(
        query.check_pvp(bob, alice, outside),
        ProtectionDecision::Deny(DenyReason::WildernessPvpDisabled)
    );
}

#[test]
fn explosions_require_enabled_flag_and_trusted_source() {
    let (mut manager, id) = setup();
    let alice = uuid(1);
    let bob = uuid(2);
    let stranger = uuid(3);
    let query = |manager: &ClaimsManager, source| {
        ProtectionQuery::new(&manager.store, &manager.config).check_explosion(pos(5, 5), source)
    };
    assert_eq!(
        query(&manager, Some(alice)),
        ProtectionDecision::Deny(DenyReason::ExplosionsDisabled)
    );
    let flags = ClaimFlags {
        explosions: true,
        ..ClaimFlags::default()
    };
    manager
        .update_flags(id, alice, flags, false)
        .expect("flags");
    manager
        .trust(id, alice, bob, TrustLevel::Build, false)
        .expect("trust");
    assert_eq!(query(&manager, Some(alice)), ProtectionDecision::Allow);
    assert_eq!(query(&manager, Some(bob)), ProtectionDecision::Allow);
    assert_eq!(
        query(&manager, Some(stranger)),
        ProtectionDecision::Deny(DenyReason::ExplosionSourceUntrusted)
    );
    assert_eq!(
        query(&manager, None),
        ProtectionDecision::Deny(DenyReason::ExplosionSourceUntrusted)
    );
}

#[test]
fn siege_safe_claims_block_siege_damage() {
    let (mut manager, id) = setup();
    let alice = uuid(1);
    let query = |manager: &ClaimsManager| {
        ProtectionQuery::new(&manager.store, &manager.config).check_siege(pos(5, 5))
    };
    assert_eq!(
        query(&manager),
        ProtectionDecision::Deny(DenyReason::SiegeProtected)
    );
    let flags = ClaimFlags {
        siege_safe: false,
        ..ClaimFlags::default()
    };
    manager
        .update_flags(id, alice, flags, false)
        .expect("flags");
    assert_eq!(query(&manager), ProtectionDecision::Allow);
}

#[test]
fn admin_claims_deny_players_but_honour_server_bypass() {
    let mut manager = ClaimsManager::new(ClaimsConfig::default());
    let id = manager
        .create_claim(uuid(9), pos(0, 0), pos(9, 9), ClaimDimension::TwoD, true)
        .expect("admin claim");
    assert_eq!(id, ClaimId(1));
    let query = ProtectionQuery::new(&manager.store, &manager.config);
    assert_eq!(
        query.check(uuid(1), ProtectionAction::Build, pos(5, 5)),
        ProtectionDecision::Deny(DenyReason::AdminClaim)
    );
    assert_eq!(
        query.check_with_bypass(uuid(1), ProtectionAction::Build, pos(5, 5), true),
        ProtectionDecision::Allow
    );
}

#[test]
fn wilderness_has_no_protection() {
    let (manager, _) = setup();
    let query = ProtectionQuery::new(&manager.store, &manager.config);
    assert_eq!(
        query.check(uuid(2), ProtectionAction::Build, pos(500, 500)),
        ProtectionDecision::Allow
    );
}
