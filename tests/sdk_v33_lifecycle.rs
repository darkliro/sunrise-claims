//! End-to-end lifecycle test for `sunrise-claims` as a `sunrise-plugin-sdk` plugin.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use sunrise_claims::ClaimBlocks;
use sunrise_claims::config::ClaimsConfig;
use sunrise_claims::sdk_plugin::{ClaimsPlugin, ClaimsService};
use sunrise_plugin_sdk::actor::{CommandActor, VecMessageSink};
use sunrise_plugin_sdk::combat::{DamageCause, DamageSource};
use sunrise_plugin_sdk::entity::{EntityId, EquipmentSlot};
use sunrise_plugin_sdk::error::SdkResult;
use sunrise_plugin_sdk::event::{Cancellable, dispatch_event, dispatch_event_observe};
use sunrise_plugin_sdk::events::block::{BlockBreakEvent, BlockExplodeEvent, BlockPlaceEvent};
use sunrise_plugin_sdk::events::entity::EntityDamageByEntityEvent;
use sunrise_plugin_sdk::events::player::{
    EventResult, InteractAction, PlayerInteractEvent, PlayerQuitEvent,
};
use sunrise_plugin_sdk::identity::{PlayerId, PlayerRef, WorldId};
use sunrise_plugin_sdk::live_host::LiveServerHost;
use sunrise_plugin_sdk::manager::{PluginManager, PluginState};
use sunrise_plugin_sdk::pdc::NamespacedKey;
use sunrise_plugin_sdk::plugin::CommandResult;
use sunrise_plugin_sdk::server::Server;
use sunrise_plugin_sdk::spatial::{BlockPos, Location};
use sunrise_plugin_sdk::world::{BlockState, MockWorld};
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

fn temp_data_dir(label: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    std::env::temp_dir().join(format!(
        "sunrise-claims-{label}-{}-{unique}",
        std::process::id()
    ))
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

fn interact_event(world: &WorldId, pos: BlockPos, player: PlayerId) -> PlayerInteractEvent {
    PlayerInteractEvent {
        player,
        world: world.clone(),
        action: InteractAction::RightClickBlock,
        hand: EquipmentSlot::Hand,
        clicked_block: Some(pos),
        block_face: None,
        item: None,
        use_interacted_block: EventResult::Default,
        use_item_in_hand: EventResult::Default,
    }
}

fn explode_event(world: &WorldId, pos: BlockPos) -> BlockExplodeEvent {
    BlockExplodeEvent {
        pos,
        world: world.clone(),
        block: BlockState::air(),
        affected_blocks: vec![pos],
        yield_ratio: 0.0,
        cancelled: false,
    }
}

fn pvp_event(
    world: &WorldId,
    pos: BlockPos,
    damager: EntityId,
    victim: EntityId,
) -> SdkResult<EntityDamageByEntityEvent> {
    let source = DamageSource::new(
        NamespacedKey::minecraft("player_attack")?,
        Some(damager),
        Some(damager),
        Some(Location::new(
            world.clone(),
            f64::from(pos.x) + 0.5,
            f64::from(pos.y),
            f64::from(pos.z) + 0.5,
            0.0,
            0.0,
        )),
    )?;
    Ok(EntityDamageByEntityEvent {
        entity_id: victim,
        world: world.clone(),
        pos,
        damager_id: damager,
        damage: 1.0,
        final_damage: 1.0,
        cause: DamageCause::EntityAttack,
        source,
        cancelled: false,
    })
}

fn spawn_player_entity(
    host: &mut LiveServerHost,
    world: &WorldId,
    location: Location,
) -> SdkResult<(EntityId, PlayerId)> {
    let kind = NamespacedKey::minecraft("player")?;
    let mut spawned = None;
    host.server_mut().with_world(world, &mut |view| {
        if let Ok(id) = view.spawn_entity(kind.clone(), location.clone()) {
            spawned = Some(id);
        }
    });
    let Some(id) = spawned else {
        return Err(sunrise_plugin_sdk::error::SdkError::PluginError(
            "failed to spawn player entity".to_owned(),
        ));
    };
    let mut uuid = None;
    host.server_mut().with_world(world, &mut |view| {
        view.with_entity(id, &mut |entity| {
            uuid = Some(entity.entity_uuid().as_u128());
        });
    });
    match uuid {
        Some(uuid) => Ok((id, PlayerId::new(uuid))),
        None => Err(sunrise_plugin_sdk::error::SdkError::EntityNotFound(
            id.as_u64(),
        )),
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

    let data_dir = temp_data_dir("lifecycle");
    let mut host = LiveServerHost::new();
    host.server_mut().set_data_dir(&data_dir);
    assert_eq!(manager.enable_all(&mut host)?, vec![ClaimsPlugin::NAME]);
    assert_eq!(
        manager.state(ClaimsPlugin::NAME),
        Some(&PluginState::Enabled)
    );
    assert_eq!(host.commands().command_count(), 7);
    assert_eq!(host.event_bus().listener_count_for::<BlockBreakEvent>(), 1);
    assert_eq!(host.event_bus().listener_count_for::<BlockPlaceEvent>(), 1);
    assert_eq!(
        host.event_bus().listener_count_for::<PlayerInteractEvent>(),
        1
    );
    assert_eq!(
        host.event_bus()
            .listener_count_for::<EntityDamageByEntityEvent>(),
        1
    );
    assert_eq!(
        host.event_bus().listener_count_for::<BlockExplodeEvent>(),
        1
    );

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
    assert!(
        data_dir
            .join(ClaimsPlugin::NAME)
            .join("claims.json")
            .exists()
    );
    fs::remove_dir_all(&data_dir).ok();
    Ok(())
}

#[test]
fn claims_persist_across_restart_and_guard_pvp_explosions_and_interaction() -> SdkResult<()> {
    let config = ClaimsConfig {
        min_claim_blocks: 1,
        starting_claim_blocks: 10_000,
        ..ClaimsConfig::default()
    };
    let plugin = ClaimsPlugin::with_config(config);
    let service = plugin.service();
    let mut manager = PluginManager::new();
    manager.register(Box::new(plugin))?;

    let data_dir = temp_data_dir("persistence");
    let mut host = LiveServerHost::new();
    host.server_mut().set_data_dir(&data_dir);
    assert_eq!(manager.enable_all(&mut host)?, vec![ClaimsPlugin::NAME]);

    let world = WorldId::new("overworld")?;
    host.server_mut().add_world(MockWorld::new(world.clone()));
    let owner_location = Location::at(world.clone(), 10.5, 64.0, 10.5);
    let (owner_entity, owner) = spawn_player_entity(&mut host, &world, owner_location.clone())?;
    let (friend_entity, friend) = spawn_player_entity(
        &mut host,
        &world,
        Location::at(world.clone(), 12.5, 64.0, 12.5),
    )?;

    {
        let mut manager = service.manager();
        manager.register_player("Steve", Uuid::from_u128(owner.as_u128()));
        manager.register_player("Alex", Uuid::from_u128(friend.as_u128()));
    }

    let friend_uuid = Uuid::from_u128(friend.as_u128());
    let actor = CommandActor::player(PlayerRef::new(owner, "Steve"), Some(owner_location));
    let (result, messages) = dispatch(&mut host, &actor, "/claim 2");
    assert!(matches!(result, Ok(CommandResult::Ok(Some(_)))));
    assert!(messages[0].contains("Claim #1 created"), "{messages:?}");

    let (result, messages) = dispatch(&mut host, &actor, "/claimlist");
    assert!(matches!(result, Ok(CommandResult::Ok(Some(_)))));
    assert!(messages.join("\n").contains("#1"), "{messages:?}");

    let (result, messages) = dispatch(&mut host, &actor, "/claimmode chunk");
    assert!(matches!(result, Ok(CommandResult::Ok(Some(_)))));
    assert!(messages[0].contains("chunk"), "{messages:?}");

    let (result, messages) = dispatch(&mut host, &actor, "/subdivideclaims");
    assert!(matches!(result, Ok(CommandResult::Ok(Some(_)))));
    assert!(messages[0].contains("Subdivision mode"), "{messages:?}");

    let (result, messages) = dispatch(&mut host, &actor, "/extendclaim 1 north");
    assert!(matches!(result, Ok(CommandResult::Ok(Some(_)))));
    assert!(messages[0].contains("Extended claim #1"), "{messages:?}");

    manager.disable_all(&mut host)?;
    assert!(service.is_empty());

    manager.enable_plugin(ClaimsPlugin::NAME, &mut host)?;
    assert_eq!(
        manager.state(ClaimsPlugin::NAME),
        Some(&PluginState::Enabled)
    );
    assert_eq!(service.claim_count(), 1);
    assert_eq!(host.commands().command_count(), 7);

    let rock = BlockPos::new(10, 64, 10);

    let mut outsider_break = break_event(&world, rock, friend);
    dispatch_event(&mut host, &mut outsider_break)?;
    assert!(outsider_break.cancelled);

    let mut owner_break = break_event(&world, rock, owner);
    dispatch_event(&mut host, &mut owner_break)?;
    assert!(!owner_break.cancelled);

    let mut outsider_interact = interact_event(&world, rock, friend);
    dispatch_event(&mut host, &mut outsider_interact)?;
    assert!(outsider_interact.is_cancelled());

    let mut owner_interact = interact_event(&world, rock, owner);
    dispatch_event(&mut host, &mut owner_interact)?;
    assert!(!owner_interact.is_cancelled());

    let mut explosion = explode_event(&world, rock);
    dispatch_event(&mut host, &mut explosion)?;
    assert!(explosion.cancelled);

    let mut pvp = pvp_event(&world, rock, owner_entity, friend_entity)?;
    dispatch_event(&mut host, &mut pvp)?;
    assert!(pvp.cancelled);

    let (result, messages) = dispatch(&mut host, &actor, &format!("/trust {friend_uuid}"));
    assert!(matches!(result, Ok(CommandResult::Ok(Some(_)))));
    assert!(messages[0].contains("Trusted"), "{messages:?}");

    let mut trusted_pvp = pvp_event(&world, rock, owner_entity, friend_entity)?;
    dispatch_event(&mut host, &mut trusted_pvp)?;
    assert!(!trusted_pvp.cancelled);

    manager.disable_all(&mut host)?;
    fs::remove_dir_all(&data_dir).ok();
    Ok(())
}

#[test]
fn claim_block_balances_survive_disable_and_reload() -> SdkResult<()> {
    let config = ClaimsConfig {
        min_claim_blocks: 1,
        starting_claim_blocks: 10_000,
        ..ClaimsConfig::default()
    };
    let plugin = ClaimsPlugin::with_config(config.clone());
    let service = plugin.service();
    let mut manager = PluginManager::new();
    manager.register(Box::new(plugin))?;

    let data_dir = temp_data_dir("blocks-disable");
    let mut host = LiveServerHost::new();
    host.server_mut().set_data_dir(&data_dir);
    manager.enable_all(&mut host)?;

    let world = WorldId::new("overworld")?;
    let owner = PlayerId::new(0x4444_4444_4444_4444_4444_4444_4444_4444);
    let owner_uuid = Uuid::from_u128(owner.as_u128());
    service.manager().register_player("Steve", owner_uuid);
    let location = Location::at(world.clone(), 10.5, 64.0, 10.5);
    let actor = CommandActor::player(PlayerRef::new(owner, "Steve"), Some(location));

    let (result, messages) = dispatch(&mut host, &actor, "/claim 2");
    assert!(matches!(result, Ok(CommandResult::Ok(Some(_)))));
    assert!(messages[0].contains("Claim #1 created"), "{messages:?}");

    {
        let mut inner = service.manager();
        inner.accrue_blocks(owner_uuid, 333);
        inner
            .blocks
            .get_mut(&owner_uuid)
            .expect("owner ledger")
            .add_bonus(42);
    }
    let expected = ClaimBlocks {
        accrued: 10_333,
        bonus: 42,
        used: 25,
    };
    assert_eq!(service.manager().blocks_for(owner_uuid), expected);

    manager.disable_all(&mut host)?;
    assert_eq!(service.manager().blocks_for(owner_uuid).used, 0);

    manager.enable_plugin(ClaimsPlugin::NAME, &mut host)?;
    assert_eq!(service.claim_count(), 1);
    assert_eq!(service.manager().blocks_for(owner_uuid), expected);

    manager.disable_all(&mut host)?;
    fs::remove_dir_all(&data_dir).ok();
    Ok(())
}

#[test]
fn claim_block_balances_survive_crash_after_mutation_and_quit() -> SdkResult<()> {
    let config = ClaimsConfig {
        min_claim_blocks: 1,
        starting_claim_blocks: 10_000,
        ..ClaimsConfig::default()
    };
    let data_dir = temp_data_dir("blocks-crash");
    let world = WorldId::new("overworld")?;
    let owner = PlayerId::new(0x5555_5555_5555_5555_5555_5555_5555_5555);
    let owner_uuid = Uuid::from_u128(owner.as_u128());
    let location = Location::at(world.clone(), 10.5, 64.0, 10.5);
    let actor = CommandActor::player(PlayerRef::new(owner, "Steve"), Some(location));

    let after_claim = {
        let plugin = ClaimsPlugin::with_config(config.clone());
        let service = plugin.service();
        let mut manager = PluginManager::new();
        manager.register(Box::new(plugin))?;
        let mut host = LiveServerHost::new();
        host.server_mut().set_data_dir(&data_dir);
        manager.enable_all(&mut host)?;
        service.manager().register_player("Steve", owner_uuid);
        let (result, _) = dispatch(&mut host, &actor, "/claim 2");
        assert!(matches!(result, Ok(CommandResult::Ok(Some(_)))));
        service.manager().blocks_for(owner_uuid)
        // Dropping host/manager without disable simulates a crash after the mutating command.
    };
    assert_eq!(after_claim.used, 25);

    let expected = {
        let plugin = ClaimsPlugin::with_config(config.clone());
        let service = plugin.service();
        let mut manager = PluginManager::new();
        manager.register(Box::new(plugin))?;
        let mut host = LiveServerHost::new();
        host.server_mut().set_data_dir(&data_dir);
        manager.enable_all(&mut host)?;
        assert_eq!(service.claim_count(), 1);
        assert_eq!(service.manager().blocks_for(owner_uuid), after_claim);
        {
            let mut inner = service.manager();
            inner.accrue_blocks(owner_uuid, 777);
            inner
                .blocks
                .get_mut(&owner_uuid)
                .expect("owner ledger")
                .add_bonus(55);
        }
        dispatch_event_observe(
            &mut host,
            &mut PlayerQuitEvent {
                player: owner,
                quit_message: None,
            },
        )?;
        service.manager().blocks_for(owner_uuid)
        // Drop without disable to prove the quit event saved the accrual state.
    };

    let plugin = ClaimsPlugin::with_config(config);
    let service = plugin.service();
    let mut manager = PluginManager::new();
    manager.register(Box::new(plugin))?;
    let mut host = LiveServerHost::new();
    host.server_mut().set_data_dir(&data_dir);
    manager.enable_all(&mut host)?;
    assert_eq!(service.claim_count(), 1);
    let loaded = service.manager().blocks_for(owner_uuid);
    assert_eq!(loaded, expected);
    assert_eq!(
        loaded,
        ClaimBlocks {
            accrued: 10_777,
            bonus: 55,
            used: 25,
        }
    );
    manager.disable_all(&mut host)?;
    fs::remove_dir_all(&data_dir).ok();
    Ok(())
}

#[cfg(feature = "vault")]
#[test]
fn binds_vault_registry_economy_when_present() -> SdkResult<()> {
    use sunrise_vault::{Economy, MemoryEconomy, ServicePriority, VaultRegistry};

    let data_dir = temp_data_dir("vault-bind");
    let registry = Arc::new(VaultRegistry::new());
    let economy: Arc<dyn Economy> = Arc::new(MemoryEconomy::new());
    registry.register_economy("test-vault", ServicePriority::Normal, economy);

    let mut host = LiveServerHost::new();
    host.server_mut().set_data_dir(&data_dir);
    host.plugin_context("test-host")
        .register_service(Arc::clone(&registry))?;

    let mut manager = PluginManager::new();
    manager.register(Box::new(ClaimsPlugin::new()))?;
    manager.enable_all(&mut host)?;
    let service = host.services().require::<ClaimsService>()?;
    assert!(service.manager().economy().is_some());

    manager.disable_all(&mut host)?;
    fs::remove_dir_all(&data_dir).ok();
    Ok(())
}
