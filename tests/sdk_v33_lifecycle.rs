//! End-to-end lifecycle test for `sunrise-claims` as an SDK v3.3.0 plugin.

use std::sync::Arc;

use sunrise_claims::config::ClaimsConfig;
use sunrise_claims::sdk_plugin::{ClaimsPlugin, ClaimsService};
use sunrise_plugin_sdk::actor::{CommandActor, VecMessageSink};
use sunrise_plugin_sdk::entity::EquipmentSlot;
use sunrise_plugin_sdk::error::SdkResult;
use sunrise_plugin_sdk::event::dispatch_event;
use sunrise_plugin_sdk::events::block::{BlockBreakEvent, BlockPlaceEvent};
use sunrise_plugin_sdk::identity::{PlayerId, PlayerRef, WorldId};
use sunrise_plugin_sdk::live_host::LiveServerHost;
use sunrise_plugin_sdk::manager::{PluginManager, PluginState};
use sunrise_plugin_sdk::plugin::CommandResult;
use sunrise_plugin_sdk::spatial::{BlockPos, Location};
use sunrise_plugin_sdk::world::BlockState;
use uuid::Uuid;

fn dispatch(
    host: &mut LiveServerHost,
    actor: &CommandActor,
    line: &str,
) -> (SdkResult<CommandResult>, Vec<String>) {
    let dispatcher = std::mem::take(host.commands_mut());
    let mut sink = VecMessageSink::new();
    let result = dispatcher.dispatch(actor, host, line, &mut sink);
    *host.commands_mut() = dispatcher;
    (result, sink.messages().to_vec())
}

fn break_event(world: &WorldId, pos: BlockPos, player: PlayerId) -> BlockBreakEvent {
    BlockBreakEvent {
        pos,
        world: world.clone(),
        block: BlockState::air(),
        player,
        drop_items: true,
        exp_to_drop: 0,
        cancelled: false,
    }
}

fn place_event(world: &WorldId, pos: BlockPos, player: PlayerId) -> BlockPlaceEvent {
    BlockPlaceEvent {
        pos,
        world: world.clone(),
        block: BlockState::air(),
        replaced_state: BlockState::air(),
        player,
        hand: EquipmentSlot::Hand,
        cancelled: false,
    }
}

#[test]
fn claims_plugin_boots_serves_commands_protects_blocks_and_tears_down() -> SdkResult<()> {
    let config = ClaimsConfig {
        min_claim_blocks: 1,
        starting_claim_blocks: 10_000,
        ..ClaimsConfig::default()
    };
    let plugin = ClaimsPlugin::with_config(config);
    let service = plugin.service();
    let mut manager = PluginManager::new();
    manager.register(Box::new(plugin))?;

    let mut host = LiveServerHost::new();
    assert_eq!(manager.enable_all(&mut host)?, vec![ClaimsPlugin::NAME]);
    assert_eq!(
        manager.state(ClaimsPlugin::NAME),
        Some(&PluginState::Enabled)
    );
    assert_eq!(host.commands().command_count(), 3);
    assert_eq!(host.event_bus().listener_count_for::<BlockBreakEvent>(), 1);
    assert_eq!(host.event_bus().listener_count_for::<BlockPlaceEvent>(), 1);

    let registered = host.services().require::<ClaimsService>()?;
    assert!(Arc::ptr_eq(&registered, &service));
    assert!(service.is_empty());

    let world = WorldId::new("overworld")?;
    let owner = PlayerId::new(0x1111_1111_1111_1111_1111_1111_1111_1111);
    let friend = PlayerId::new(0x2222_2222_2222_2222_2222_2222_2222_2222);
    let owner_uuid = Uuid::from_u128(owner.as_u128());
    let friend_uuid = Uuid::from_u128(friend.as_u128());
    service.manager().register_player("Steve", owner_uuid);
    service.manager().register_player("Alex", friend_uuid);

    let location = Location::at(world.clone(), 10.5, 64.0, 10.5);
    let actor = CommandActor::player(PlayerRef::new(owner, "Steve"), Some(location));

    let (result, messages) = dispatch(&mut host, &actor, "/claim 2");
    assert!(matches!(result, Ok(CommandResult::Ok(Some(_)))));
    assert!(messages[0].contains("Claim #1 created"), "{messages:?}");
    assert_eq!(service.claim_count(), 1);

    let rock = BlockPos::new(10, 64, 10);
    let mut outsider_break = break_event(&world, rock, friend);
    dispatch_event(&mut host, &mut outsider_break)?;
    assert!(outsider_break.cancelled);

    let mut outsider_place = place_event(&world, rock, friend);
    dispatch_event(&mut host, &mut outsider_place)?;
    assert!(outsider_place.cancelled);

    let mut owner_break = break_event(&world, rock, owner);
    dispatch_event(&mut host, &mut owner_break)?;
    assert!(!owner_break.cancelled);

    let (result, messages) = dispatch(&mut host, &actor, "/trust Alex");
    assert!(matches!(result, Ok(CommandResult::Ok(Some(_)))));
    assert!(messages[0].contains("Trusted Alex"), "{messages:?}");

    let mut trusted_break = break_event(&world, rock, friend);
    dispatch_event(&mut host, &mut trusted_break)?;
    assert!(!trusted_break.cancelled);

    let (result, _) = dispatch(&mut host, &actor, "/untrust Alex");
    assert!(matches!(result, Ok(CommandResult::Ok(Some(_)))));

    let mut revoked_break = break_event(&world, rock, friend);
    dispatch_event(&mut host, &mut revoked_break)?;
    assert!(revoked_break.cancelled);

    let (result, _) = dispatch(&mut host, &actor, "/unclaim");
    assert!(matches!(result, Ok(CommandResult::Ok(Some(_)))));
    assert!(service.is_empty());

    let mut abandoned_break = break_event(&world, rock, friend);
    dispatch_event(&mut host, &mut abandoned_break)?;
    assert!(!abandoned_break.cancelled);

    let (result, messages) = dispatch(&mut host, &actor, "/claims 1");
    assert!(matches!(result, Ok(CommandResult::Ok(Some(_)))));
    assert!(messages[0].contains("Claim #2 created"), "{messages:?}");
    assert_eq!(service.claim_count(), 1);

    manager.disable_all(&mut host)?;
    assert_eq!(
        manager.state(ClaimsPlugin::NAME),
        Some(&PluginState::Disabled)
    );
    assert_eq!(host.commands().command_count(), 0);
    assert_eq!(host.event_bus().listener_count(), 0);
    assert!(host.services().is_empty());
    assert!(host.folia().folia_handle().is_empty());
    assert!(service.is_empty());
    Ok(())
}
