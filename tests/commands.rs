use sunrise_claims::{
    BlockPos, ClaimDimension, ClaimsConfig, ClaimsManager, CommandContext, Facing,
    ProtectionAction, ProtectionDecision, ProtectionQuery, TrustLevel, dispatch,
};
use uuid::Uuid;

fn uuid(seed: u8) -> Uuid {
    Uuid::from_bytes([seed; 16])
}

fn pos(x: i32, y: i32, z: i32) -> BlockPos {
    BlockPos::new(x, y, z)
}

fn setup() -> (ClaimsManager, Uuid, Uuid, CommandContext) {
    let mut manager = ClaimsManager::new(ClaimsConfig {
        starting_claim_blocks: 1_000,
        min_claim_blocks: 100,
        ..ClaimsConfig::default()
    });
    let alice = uuid(1);
    let bob = uuid(2);
    manager.register_player("Alice", alice);
    manager.register_player("Bob", bob);
    let context = CommandContext::new(alice, pos(0, 64, 0), Facing::North);
    (manager, alice, bob, context)
}

#[test]
fn claim_command_uses_two_pending_corners() {
    let (mut manager, _, _, context) = setup();
    let first = dispatch(&mut manager, &context, "/claim");
    assert!(first.success, "{}", first.messages.join("\n"));
    assert!(first.messages[0].contains("First corner"));
    let end = CommandContext::new(context.actor, pos(9, 64, 9), Facing::North);
    let second = dispatch(&mut manager, &end, "/claim");
    assert!(second.success, "{}", second.messages.join("\n"));
    assert_eq!(manager.store.len(), 1);
    assert_eq!(manager.blocks_for(context.actor).used, 100);
}

#[test]
fn claim_command_rejects_areas_below_minimum() {
    let (mut manager, _, _, context) = setup();
    let output = dispatch(&mut manager, &context, "/claim 3");
    assert!(!output.success);
    assert!(output.messages[0].contains("too small"));
    assert!(manager.store.is_empty());
}

#[test]
fn radius_claim_creates_a_square() {
    let (mut manager, _, _, context) = setup();
    let output = dispatch(&mut manager, &context, "/claim 10");
    assert!(output.success, "{}", output.messages.join("\n"));
    assert_eq!(manager.store.len(), 1);
    let claim = manager.store.claims().next().expect("claim");
    assert_eq!(claim.block_count(), 21 * 21);
}

#[test]
fn trust_untrust_and_trustlist_round_trip() {
    let (mut manager, alice, bob, context) = setup();
    assert!(dispatch(&mut manager, &context, "/claim 10").success);
    let inside = CommandContext::new(alice, pos(5, 64, 5), Facing::North);

    let trusted = dispatch(&mut manager, &inside, "/trust Bob");
    assert!(trusted.success, "{}", trusted.messages.join("\n"));
    assert_eq!(
        ProtectionQuery::new(&manager.store, &manager.config).check(
            bob,
            ProtectionAction::Build,
            pos(5, 64, 5)
        ),
        ProtectionDecision::Allow
    );

    let list = dispatch(&mut manager, &inside, "/trustlist");
    assert!(list.success);
    assert!(list.messages.join("\n").contains("Bob"));
    assert!(list.messages.join("\n").contains("build"));

    let untrusted = dispatch(&mut manager, &inside, "/untrust Bob");
    assert!(untrusted.success);
    assert_eq!(
        ProtectionQuery::new(&manager.store, &manager.config).check(
            bob,
            ProtectionAction::Build,
            pos(5, 64, 5)
        ),
        ProtectionDecision::Deny(sunrise_claims::DenyReason::NotTrusted)
    );
}

#[test]
fn every_trust_level_command_works() {
    let (mut manager, alice, bob, context) = setup();
    assert!(dispatch(&mut manager, &context, "/claim 10").success);
    let inside = CommandContext::new(alice, pos(5, 64, 5), Facing::North);
    for (command, level) in [
        ("/accesstrust Bob", TrustLevel::Access),
        ("/containertrust Bob", TrustLevel::Container),
        ("/permissiontrust Bob", TrustLevel::Permission),
        ("/trust Bob", TrustLevel::Build),
    ] {
        assert!(dispatch(&mut manager, &inside, command).success);
        let claim = manager.store.claim_at(pos(5, 64, 5)).expect("claim");
        assert_eq!(claim.trust.get(&bob), Some(&level));
    }
}

#[test]
fn claim_list_shows_owned_claims() {
    let (mut manager, _, _, context) = setup();
    assert!(dispatch(&mut manager, &context, "/claim 10").success);
    let list = dispatch(&mut manager, &context, "/claimlist");
    assert!(list.success);
    assert!(list.messages.join("\n").contains("#1"));
    assert!(list.messages.join("\n").contains("Alice"));
}

#[test]
fn non_admin_cannot_list_all_claims() {
    let (mut manager, _, _, context) = setup();
    let output = dispatch(&mut manager, &context, "/claimlist all");
    assert!(!output.success);
    assert!(output.messages[0].contains("administrators"));
}

#[test]
fn extend_claim_charges_the_growth() {
    let (mut manager, alice, _, context) = setup();
    assert!(dispatch(&mut manager, &context, "/claim 10").success);
    let inside = CommandContext::new(alice, pos(5, 64, 5), Facing::North);
    let output = dispatch(&mut manager, &inside, "/extendclaim 5");
    assert!(output.success, "{}", output.messages.join("\n"));
    let claim = manager.store.claim_at(pos(5, 64, 0)).expect("claim");
    assert_eq!(claim.block_count(), 21 * 26);
    assert!(output.messages.join("\n").contains("546"));
    assert!(output.messages.join("\n").contains("105"));
}

#[test]
fn abandon_claim_refunds_blocks() {
    let (mut manager, alice, _, context) = setup();
    assert!(dispatch(&mut manager, &context, "/claim 10").success);
    let inside = CommandContext::new(alice, pos(5, 64, 5), Facing::North);
    let output = dispatch(&mut manager, &inside, "/abandonclaim");
    assert!(output.success, "{}", output.messages.join("\n"));
    assert!(output.messages.join("\n").contains("441"));
    assert!(manager.store.is_empty());
    assert_eq!(manager.blocks_for(alice).used, 0);
}

#[test]
fn subdivide_mode_creates_a_subclaim() {
    let (mut manager, alice, _, context) = setup();
    assert!(dispatch(&mut manager, &context, "/claim 15").success);
    let inside = CommandContext::new(alice, pos(2, 64, 2), Facing::North);
    let toggle = dispatch(&mut manager, &inside, "/subdivideclaims");
    assert!(toggle.success);
    assert!(toggle.messages[0].contains("enabled"));
    let first = dispatch(&mut manager, &inside, "/claim");
    assert!(first.success, "{}", first.messages.join("\n"));
    assert!(first.messages[0].contains("First corner"));
    let opposite = CommandContext::new(alice, pos(6, 64, 6), Facing::North);
    let second = dispatch(&mut manager, &opposite, "/claim");
    assert!(second.success, "{}", second.messages.join("\n"));
    assert_eq!(manager.store.len(), 2);
    let subclaim = manager.store.claim_at(pos(4, 64, 4)).expect("subclaim");
    assert!(subclaim.is_subclaim());
}

#[test]
fn chunk_mode_command_switches_the_tool() {
    let (mut manager, alice, _, context) = setup();
    let mode = dispatch(&mut manager, &context, "/claimmode chunk");
    assert!(mode.success, "{}", mode.messages.join("\n"));
    let inside = CommandContext::new(alice, pos(20, 64, 20), Facing::North);
    let output = dispatch(&mut manager, &inside, "/claim");
    assert!(output.success, "{}", output.messages.join("\n"));
    let claim = manager.store.claims().next().expect("claim");
    assert_eq!(claim.dimension, ClaimDimension::TwoD);
    assert_eq!(claim.block_count(), 256);
}

#[test]
fn unknown_players_and_commands_are_reported() {
    let (mut manager, alice, _, context) = setup();
    assert!(dispatch(&mut manager, &context, "/claim 10").success);
    let inside = CommandContext::new(alice, pos(5, 64, 5), Facing::North);
    let unknown = dispatch(&mut manager, &inside, "/trust Nobody");
    assert!(!unknown.success);
    assert!(unknown.messages[0].contains("Unknown player"));
    let bad = dispatch(&mut manager, &inside, "/nonsense");
    assert!(!bad.success);
    assert!(bad.messages[0].contains("Unknown command"));
}

#[test]
fn admin_context_can_manage_another_players_claim() {
    let (mut manager, alice, bob, context) = setup();
    assert!(dispatch(&mut manager, &context, "/claim 10").success);
    let admin = CommandContext::admin(uuid(9), pos(5, 64, 5), Facing::North);
    let output = dispatch(&mut manager, &admin, "/trust Bob");
    assert!(output.success, "{}", output.messages.join("\n"));
    let claim = manager.store.claim_at(pos(5, 64, 5)).expect("claim");
    assert_eq!(claim.owner, sunrise_claims::ClaimOwner::Player(alice));
    assert_eq!(claim.trust.get(&bob), Some(&TrustLevel::Build));
}
