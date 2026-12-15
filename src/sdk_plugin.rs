//! `sunrise-plugin-sdk` host binding for the land-claim engine.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use sunrise_plugin_sdk::actor::MessageSink;
use sunrise_plugin_sdk::brigadier::ArgumentType;
use sunrise_plugin_sdk::command::{ArgSpec, CommandContext as SdkCommandContext, CommandSpec};
use sunrise_plugin_sdk::effect::{EffectHost, EffectOwner};
use sunrise_plugin_sdk::entity::EntityId;
use sunrise_plugin_sdk::error::{SdkError, SdkResult};
use sunrise_plugin_sdk::event::{Cancellable, EventPriority};
use sunrise_plugin_sdk::events::block::{BlockBreakEvent, BlockExplodeEvent, BlockPlaceEvent};
use sunrise_plugin_sdk::events::entity::EntityDamageByEntityEvent;
use sunrise_plugin_sdk::events::player::{InteractAction, PlayerInteractEvent, PlayerQuitEvent};
use sunrise_plugin_sdk::feedback::{Particle, Sound, SoundCategory};
use sunrise_plugin_sdk::identity::{PlayerId, WorldId};
use sunrise_plugin_sdk::manager::{Plugin, PluginContext};
use sunrise_plugin_sdk::pdc::NamespacedKey;
use sunrise_plugin_sdk::plugin::{ApiVersion, CommandResult, PluginMeta};
use sunrise_plugin_sdk::server::ServerContext;
use sunrise_plugin_sdk::spatial::{BlockPos as SdkBlockPos, Location};
use sunrise_plugin_sdk::world::WorldUuid;
use uuid::Uuid;

use crate::commands::{self, CommandContext as EngineCommandContext};
use crate::config::ClaimsConfig;
use crate::geom::{BlockPos, Facing};
use crate::manager::{ClaimBlocks, ClaimsManager};
use crate::protection::{ProtectionAction, ProtectionQuery};
use crate::store::{ClaimSnapshot, ClaimStore};

pub const PLUGIN_NAME: &str = "sunrise-claims";
pub const VAULT_SOFT_DEPENDENCY: &str = "sunrise-vault";

const CLAIMS_FILE: &str = "claims.json";
const CLAIMS_FILE_VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
struct PersistedClaims {
    version: u32,
    store: ClaimSnapshot,
    #[serde(default)]
    blocks: BTreeMap<Uuid, ClaimBlocks>,
}

/// Thread-safe facade over [`ClaimsManager`] shared between the service registry, commands
/// and protection listeners.
pub struct ClaimsService {
    manager: Mutex<ClaimsManager>,
    data_dir: Mutex<Option<PathBuf>>,
    effect_owner: Mutex<Option<EffectOwner>>,
}

impl ClaimsService {
    pub fn new(config: ClaimsConfig) -> Self {
        Self {
            manager: Mutex::new(ClaimsManager::new(config)),
            data_dir: Mutex::new(None),
            effect_owner: Mutex::new(None),
        }
    }

    pub fn with_manager(manager: ClaimsManager) -> Self {
        Self {
            manager: Mutex::new(manager),
            data_dir: Mutex::new(None),
            effect_owner: Mutex::new(None),
        }
    }

    fn lock(&self) -> MutexGuard<'_, ClaimsManager> {
        match self.manager.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    pub fn manager(&self) -> MutexGuard<'_, ClaimsManager> {
        self.lock()
    }

    pub fn claim_count(&self) -> usize {
        self.lock().store.len()
    }

    pub fn is_empty(&self) -> bool {
        self.claim_count() == 0
    }

    /// Directory the plugin persists into; set once from `PluginContext::data_dir`.
    pub fn set_data_dir(&self, dir: PathBuf) {
        let mut slot = match self.data_dir.lock() {
            Ok(slot) => slot,
            Err(poisoned) => poisoned.into_inner(),
        };
        *slot = Some(dir);
    }

    fn persistence_path(&self) -> Option<PathBuf> {
        let slot = match self.data_dir.lock() {
            Ok(slot) => slot,
            Err(poisoned) => poisoned.into_inner(),
        };
        slot.as_ref().map(|dir| dir.join(CLAIMS_FILE))
    }

    fn set_effect_owner(&self, owner: Option<EffectOwner>) {
        match self.effect_owner.lock() {
            Ok(mut slot) => *slot = owner,
            Err(poisoned) => *poisoned.into_inner() = owner,
        }
    }

    fn effect_owner(&self) -> Option<EffectOwner> {
        match self.effect_owner.lock() {
            Ok(slot) => slot.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// Load claims from disk, replacing the in-memory store. A missing file is a
    /// first start, not an error.
    pub fn load(&self) -> Result<(), String> {
        let Some(path) = self.persistence_path() else {
            return Ok(());
        };
        if !path.exists() {
            return Ok(());
        }
        let bytes = fs::read(&path).map_err(|error| format!("read {}: {error}", path.display()))?;
        let persisted: PersistedClaims = serde_json::from_slice(&bytes)
            .map_err(|error| format!("parse {}: {error}", path.display()))?;
        if persisted.version != CLAIMS_FILE_VERSION {
            return Err(format!(
                "unsupported claims file version {} (expected {CLAIMS_FILE_VERSION})",
                persisted.version
            ));
        }
        let store = ClaimStore::from_snapshot(persisted.store)
            .map_err(|error| format!("rebuild claims from {}: {error}", path.display()))?;
        let mut manager = self.lock();
        manager.store = store;
        manager.blocks = persisted.blocks;
        Ok(())
    }

    /// Write the current claims atomically so a crash never leaves a partial file.
    pub fn persist(&self) -> Result<(), String> {
        let Some(path) = self.persistence_path() else {
            return Ok(());
        };
        let (store, blocks) = {
            let manager = self.lock();
            (manager.store.snapshot(), manager.blocks.clone())
        };
        let persisted = PersistedClaims {
            version: CLAIMS_FILE_VERSION,
            store,
            blocks,
        };
        let json = serde_json::to_vec_pretty(&persisted)
            .map_err(|error| format!("serialize claims: {error}"))?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("create {}: {error}", parent.display()))?;
        }
        let temp = path.with_extension("json.tmp");
        fs::write(&temp, &json).map_err(|error| format!("write {}: {error}", temp.display()))?;
        if let Err(error) = fs::rename(&temp, &path) {
            let _ = fs::remove_file(&temp);
            return Err(format!("replace {}: {error}", path.display()));
        }
        Ok(())
    }
}

impl Default for ClaimsService {
    fn default() -> Self {
        Self::new(ClaimsConfig::default())
    }
}

/// `sunrise-plugin-sdk` host binding for `sunrise-claims`.
pub struct ClaimsPlugin {
    meta: PluginMeta,
    service: Arc<ClaimsService>,
    config: ClaimsConfig,
}

impl ClaimsPlugin {
    pub const NAME: &'static str = PLUGIN_NAME;

    pub fn new() -> Self {
        Self::with_config(ClaimsConfig::default())
    }

    pub fn with_config(config: ClaimsConfig) -> Self {
        let mut meta = PluginMeta::new(Self::NAME, env!("CARGO_PKG_VERSION"))
            .with_api_version(ApiVersion::new(8, 0));
        meta.soft_depends.push(VAULT_SOFT_DEPENDENCY.to_owned());
        Self {
            meta,
            service: Arc::new(ClaimsService::new(config.clone())),
            config,
        }
    }

    pub fn service(&self) -> Arc<ClaimsService> {
        Arc::clone(&self.service)
    }
}

impl Default for ClaimsPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for ClaimsPlugin {
    fn meta(&self) -> &PluginMeta {
        &self.meta
    }

    fn on_enable(&mut self, ctx: &mut PluginContext<'_>) -> SdkResult<()> {
        self.service.set_data_dir(ctx.data_dir());
        if let Err(error) = self.service.load() {
            ctx.logger()
                .error(PLUGIN_NAME, &format!("failed to load claims: {error}"));
            return Err(SdkError::PluginError(error));
        }

        ctx.register_service(Arc::clone(&self.service))?;

        let effect_owner = if ctx.server().effect_host().is_some() {
            Some(ctx.effect_owner())
        } else {
            None
        };
        self.service.set_effect_owner(effect_owner);

        #[cfg(feature = "vault")]
        if let Some(registry) = ctx
            .server()
            .services()
            .get::<sunrise_vault::VaultRegistry>()
            && let Some(economy) = registry.economy()
        {
            self.service
                .lock()
                .set_economy(Arc::new(crate::economy::VaultEconomy::new(economy)));
        }

        let break_service = Arc::clone(&self.service);
        ctx.subscribe_cancellable::<BlockBreakEvent>(
            EventPriority::High,
            false,
            move |event, server| {
                if event.cancelled {
                    return;
                }
                let pos = block_pos(event.pos);
                if denies_action(&break_service, event.player, ProtectionAction::Build, pos) {
                    event.set_cancelled(true);
                    report_denial(server, &break_service, event.player, &event.world, pos);
                }
            },
        );

        let place_service = Arc::clone(&self.service);
        ctx.subscribe_cancellable::<BlockPlaceEvent>(
            EventPriority::High,
            false,
            move |event, server| {
                if event.cancelled {
                    return;
                }
                let pos = block_pos(event.pos);
                if denies_action(&place_service, event.player, ProtectionAction::Build, pos) {
                    event.set_cancelled(true);
                    report_denial(server, &place_service, event.player, &event.world, pos);
                }
            },
        );

        let interact_service = Arc::clone(&self.service);
        ctx.subscribe_cancellable::<PlayerInteractEvent>(
            EventPriority::High,
            true,
            move |event, server| {
                if !matches!(
                    event.action,
                    InteractAction::RightClickBlock | InteractAction::Physical
                ) {
                    return;
                }
                let Some(clicked) = event.clicked_block else {
                    return;
                };
                let pos = block_pos(clicked);
                if denies_action(
                    &interact_service,
                    event.player,
                    ProtectionAction::Container,
                    pos,
                ) {
                    event.set_cancelled(true);
                    report_denial(server, &interact_service, event.player, &event.world, pos);
                }
            },
        );

        let pvp_service = Arc::clone(&self.service);
        ctx.subscribe_cancellable::<EntityDamageByEntityEvent>(
            EventPriority::High,
            true,
            move |event, server| {
                if event.cancelled {
                    return;
                }
                let Some(location) = event.source.damage_location().cloned() else {
                    return;
                };
                let Some(attacker) = player_uuid(server, &location.world, event.damager_id) else {
                    return;
                };
                let Some(victim) = player_uuid(server, &location.world, event.entity_id) else {
                    return;
                };
                let pos = block_pos(location.block_pos());
                let denied = {
                    let manager = pvp_service.lock();
                    let query = ProtectionQuery::new(&manager.store, &manager.config);
                    !query.check_pvp(attacker, victim, pos).is_allowed()
                };
                if denied {
                    event.set_cancelled(true);
                    report_denial(
                        server,
                        &pvp_service,
                        PlayerId::new(attacker.as_u128()),
                        &location.world,
                        pos,
                    );
                }
            },
        );

        let explosion_service = Arc::clone(&self.service);
        ctx.subscribe_cancellable::<BlockExplodeEvent>(
            EventPriority::High,
            false,
            move |event, _server| {
                if event.cancelled {
                    return;
                }
                let manager = explosion_service.lock();
                let query = ProtectionQuery::new(&manager.store, &manager.config);
                if !query
                    .check_explosion(block_pos(event.pos), None)
                    .is_allowed()
                {
                    event.set_cancelled(true);
                }
            },
        );

        let quit_service = Arc::clone(&self.service);
        ctx.subscribe::<PlayerQuitEvent>(EventPriority::Normal, move |_event, server| {
            if let Err(error) = quit_service.persist() {
                server
                    .logger()
                    .error(PLUGIN_NAME, &format!("failed to save claims: {error}"));
            }
        });

        register_commands(ctx)
    }

    fn on_disable(&mut self, _ctx: &mut PluginContext<'_>) -> SdkResult<()> {
        self.service.set_effect_owner(None);
        self.service.persist().map_err(SdkError::PluginError)?;
        *self.service.lock() = ClaimsManager::new(self.config.clone());
        Ok(())
    }
}

fn register_commands(ctx: &mut PluginContext<'_>) -> SdkResult<()> {
    ctx.register_command(
        CommandSpec::new("claim")
            .alias("claims")
            .description("Create or manage land claims")
            .usage("/claim [radius] [3d]")
            .arg(ArgSpec::optional("arguments").with_type(ArgumentType::GreedyString)),
        Box::new(handle_claim),
    )?;
    ctx.register_command(
        CommandSpec::new("trust")
            .alias("accesstrust")
            .alias("containertrust")
            .alias("permissiontrust")
            .alias("untrust")
            .alias("trustlist")
            .description("Grant or revoke trust on the claim you are standing in")
            .usage("/trust <player> [access|container|build|permission]")
            .arg(ArgSpec::optional("arguments").with_type(ArgumentType::GreedyString)),
        Box::new(handle_engine_command),
    )?;
    ctx.register_command(
        CommandSpec::new("unclaim")
            .alias("abandonclaim")
            .description("Abandon the claim you are standing in")
            .usage("/unclaim"),
        Box::new(handle_engine_command),
    )?;
    ctx.register_command(
        CommandSpec::new("claimlist")
            .description("List your claims or another player's claims")
            .usage("/claimlist [player|all]")
            .arg(ArgSpec::optional("arguments").with_type(ArgumentType::GreedyString)),
        Box::new(handle_engine_command),
    )?;
    ctx.register_command(
        CommandSpec::new("extendclaim")
            .description("Grow the claim you are standing in")
            .usage("/extendclaim <blocks> [north|south|east|west|up|down]")
            .arg(ArgSpec::optional("arguments").with_type(ArgumentType::GreedyString)),
        Box::new(handle_engine_command),
    )?;
    ctx.register_command(
        CommandSpec::new("subdivideclaims")
            .description("Toggle subclaim mode for your next claim")
            .usage("/subdivideclaims"),
        Box::new(handle_engine_command),
    )?;
    ctx.register_command(
        CommandSpec::new("claimmode")
            .description("Choose how the claim tool creates claims")
            .usage("/claimmode <golden-shovel|chunk>")
            .arg(ArgSpec::optional("arguments").with_type(ArgumentType::GreedyString)),
        Box::new(handle_engine_command),
    )
}

fn handle_claim(
    ctx: &SdkCommandContext<'_>,
    server: &mut dyn ServerContext,
    sink: &mut dyn MessageSink,
) -> CommandResult {
    let Some(engine_ctx) = engine_context(ctx) else {
        return CommandResult::Error("claim commands must be run by a player".to_owned());
    };
    let line = claim_line(ctx.args);
    run_command(server, sink, &engine_ctx, &line)
}

fn handle_engine_command(
    ctx: &SdkCommandContext<'_>,
    server: &mut dyn ServerContext,
    sink: &mut dyn MessageSink,
) -> CommandResult {
    let Some(engine_ctx) = engine_context(ctx) else {
        return CommandResult::Error(format!("{} commands must be run by a player", ctx.label));
    };
    let line = join_tokens(ctx.label, ctx.args);
    run_command(server, sink, &engine_ctx, &line)
}

fn run_command(
    server: &mut dyn ServerContext,
    sink: &mut dyn MessageSink,
    engine_ctx: &EngineCommandContext,
    line: &str,
) -> CommandResult {
    let service = match server.services().require::<ClaimsService>() {
        Ok(service) => service,
        Err(error) => return CommandResult::Error(error.to_string()),
    };
    let output = {
        let mut manager = service.lock();
        commands::dispatch(&mut manager, engine_ctx, line)
    };
    for message in &output.messages {
        sink.send_message(message);
    }
    if output.success
        && let Err(error) = service.persist()
    {
        server
            .logger()
            .error(PLUGIN_NAME, &format!("failed to save claims: {error}"));
    }
    let joined = output.messages.join("\n");
    if output.success {
        CommandResult::Ok((!joined.is_empty()).then_some(joined))
    } else {
        CommandResult::Error(joined)
    }
}

fn engine_context(ctx: &SdkCommandContext<'_>) -> Option<EngineCommandContext> {
    let player = ctx.actor.player_id()?;
    let position = ctx.actor.location()?.block_pos();
    Some(EngineCommandContext {
        actor: Uuid::from_u128(player.as_u128()),
        position: BlockPos::new(position.x, position.y, position.z),
        facing: Facing::North,
        admin: false,
    })
}

fn join_tokens(label: &str, args: &[String]) -> String {
    if args.is_empty() {
        label.to_owned()
    } else {
        format!("{label} {}", args.join(" "))
    }
}

const CLAIM_SUBCOMMANDS: &[&str] = &[
    "claim",
    "abandonclaim",
    "trust",
    "accesstrust",
    "containertrust",
    "permissiontrust",
    "untrust",
    "trustlist",
    "claimlist",
    "extendclaim",
    "subdivideclaims",
    "claimmode",
];

fn claim_line(args: &[String]) -> String {
    let uses_subcommand = args.first().is_some_and(|first| {
        CLAIM_SUBCOMMANDS
            .iter()
            .any(|known| first.eq_ignore_ascii_case(known))
    });
    if uses_subcommand {
        args.join(" ")
    } else {
        join_tokens("claim", args)
    }
}

fn block_pos(pos: SdkBlockPos) -> BlockPos {
    BlockPos::new(pos.x, pos.y, pos.z)
}

fn deny_particle() -> Particle {
    Particle::new(
        NamespacedKey::from_static("minecraft", "smoke"),
        8,
        0.25,
        0.25,
        0.25,
        0.01,
    )
}

fn deny_sound() -> Sound {
    Sound {
        key: NamespacedKey::from_static("minecraft", "entity.villager.no"),
        category: SoundCategory::Players,
        volume: 1.0,
        pitch: 1.0,
    }
}

fn emit_deny_feedback(
    host: Option<&mut dyn EffectHost>,
    owner: Option<&EffectOwner>,
    player: PlayerId,
    world: &WorldId,
    pos: BlockPos,
) {
    let (Some(host), Some(owner)) = (host, owner) else {
        return;
    };
    let location = Location::at(
        world.clone(),
        f64::from(pos.x) + 0.5,
        f64::from(pos.y) + 0.5,
        f64::from(pos.z) + 0.5,
    );
    let _ = host.spawn_particle(owner, &location, &deny_particle());
    let _ = host.play_sound(owner, player, &deny_sound());
}

fn resolve_world_identity(
    server: &mut dyn ServerContext,
    world: &WorldId,
) -> (WorldId, Option<WorldUuid>) {
    let uuid = server
        .chunk_world_host()
        .and_then(|host| host.world_uuid(world));
    let resolved = uuid
        .and_then(|uuid| {
            server
                .chunk_world_host()
                .and_then(|host| host.world_id_by_uuid(&uuid))
        })
        .unwrap_or_else(|| world.clone());
    (resolved, uuid)
}

fn report_denial(
    server: &mut dyn ServerContext,
    service: &ClaimsService,
    player: PlayerId,
    world: &WorldId,
    pos: BlockPos,
) {
    let Some(owner) = service.effect_owner() else {
        return;
    };
    let (world, _) = resolve_world_identity(server, world);
    let host = server.effect_host();
    emit_deny_feedback(host, Some(&owner), player, &world, pos);
}

fn denies_action(
    service: &ClaimsService,
    player: PlayerId,
    action: ProtectionAction,
    pos: BlockPos,
) -> bool {
    let manager = service.lock();
    let query = ProtectionQuery::new(&manager.store, &manager.config);
    !query
        .check(Uuid::from_u128(player.as_u128()), action, pos)
        .is_allowed()
}

/// Resolve an event entity to its player UUID, returning `None` for non-player
/// entities so mob damage never triggers PvP protection.
fn player_uuid(server: &mut dyn ServerContext, world: &WorldId, entity: EntityId) -> Option<Uuid> {
    let (world, uuid) = resolve_world_identity(server, world);
    if let Some(uuid) = uuid {
        let mut found = None;
        let visited = server.chunk_world_host().is_some_and(|host| {
            host.with_world_by_uuid(&uuid, &mut |view| {
                found = find_player(view, entity);
            })
        });
        if visited {
            return found;
        }
    }
    let mut found = None;
    server.with_world(&world, &mut |view| {
        found = find_player(view, entity);
    });
    found
}

fn find_player(view: &mut dyn sunrise_plugin_sdk::world::World, entity: EntityId) -> Option<Uuid> {
    let mut found = None;
    view.with_entity(entity, &mut |entity| {
        let kind = entity.kind();
        if kind.namespace() == "minecraft" && kind.key() == "player" {
            found = Some(Uuid::from_u128(entity.entity_uuid().as_u128()));
        }
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use sunrise_plugin_sdk::effect::{EffectEngine, EffectPacket};
    use sunrise_plugin_sdk::live_host::LiveServerHost;
    use sunrise_plugin_sdk::manager::PluginManager;
    use sunrise_plugin_sdk::world::MockWorld;

    #[test]
    fn the_plugin_declares_the_v50_api() {
        let plugin = ClaimsPlugin::new();
        let meta = plugin.meta();
        assert_eq!(meta.name, PLUGIN_NAME);
        assert_eq!(meta.api_version, Some(ApiVersion::new(8, 0)));
    }

    #[test]
    fn deny_feedback_uses_effect_host_and_generation_owner() -> SdkResult<()> {
        let mut host = LiveServerHost::new();
        let owner = host.plugin_context(PLUGIN_NAME).effect_owner();
        let world = WorldId::new("overworld")?;
        let mut effects = EffectEngine::new();
        emit_deny_feedback(
            Some(&mut effects),
            Some(&owner),
            PlayerId::new(7),
            &world,
            BlockPos::new(1, 64, 2),
        );

        let packets = effects.packets();
        assert_eq!(packets.len(), 2);
        assert!(matches!(packets[0], EffectPacket::Particle { .. }));
        assert!(matches!(
            &packets[1],
            EffectPacket::Sound { player, .. } if *player == PlayerId::new(7)
        ));
        assert!(packets.iter().all(|packet| packet.owner() == PLUGIN_NAME));

        assert_eq!(effects.cleanup_plugin_direct(PLUGIN_NAME), 2);
        let location = Location::at(world.clone(), 1.5, 64.5, 2.5);
        assert!(
            EffectHost::spawn_particle(&mut effects, &owner, &location, &deny_particle()).is_err()
        );
        let reloaded = host.plugin_context(PLUGIN_NAME).effect_owner();
        assert!(reloaded.generation() > owner.generation());
        assert!(
            EffectHost::play_sound(&mut effects, &reloaded, PlayerId::new(7), &deny_sound())
                .is_ok()
        );
        Ok(())
    }

    #[test]
    fn deny_feedback_falls_back_when_effect_host_is_missing() -> SdkResult<()> {
        let world = WorldId::new("overworld")?;
        emit_deny_feedback(
            None,
            None,
            PlayerId::new(1),
            &world,
            BlockPos::new(0, 64, 0),
        );
        let mut host = LiveServerHost::new();
        assert!(host.effect_host().is_none());
        let owner = host.plugin_context(PLUGIN_NAME).effect_owner();
        emit_deny_feedback(
            None,
            Some(&owner),
            PlayerId::new(1),
            &world,
            BlockPos::new(0, 64, 0),
        );
        Ok(())
    }

    #[test]
    fn resolve_world_identity_adopts_world_uuid_and_falls_back() -> SdkResult<()> {
        let mut host = LiveServerHost::new();
        let world = WorldId::new("overworld")?;
        let uuid = WorldUuid::new(0x1234_5678_9abc_def0);
        host.server_mut()
            .add_world(MockWorld::new(world.clone()).with_uuid(uuid));
        assert_eq!(
            resolve_world_identity(&mut host, &world),
            (world.clone(), Some(uuid))
        );
        let missing = WorldId::new("missing")?;
        assert_eq!(
            resolve_world_identity(&mut host, &missing),
            (missing.clone(), None)
        );
        Ok(())
    }

    #[test]
    fn plugin_binds_effect_owner_only_with_host_and_clears_on_disable() -> SdkResult<()> {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default();
        let data_dir = std::env::temp_dir().join(format!(
            "sunrise-claims-effect-{}-{unique}",
            std::process::id()
        ));
        let plugin = ClaimsPlugin::new();
        let service = plugin.service();
        let mut manager = PluginManager::new();
        manager.register(Box::new(plugin))?;
        let mut host = LiveServerHost::new();
        host.server_mut().set_data_dir(&data_dir);
        assert!(host.effect_host().is_none());
        manager.enable_all(&mut host)?;
        assert!(service.effect_owner().is_none());

        let probe = host.plugin_context(PLUGIN_NAME).effect_owner();
        service.set_effect_owner(Some(probe));
        assert!(service.effect_owner().is_some());

        manager.disable_all(&mut host)?;
        assert!(service.effect_owner().is_none());

        manager.enable_plugin(ClaimsPlugin::NAME, &mut host)?;
        assert!(service.effect_owner().is_none());
        manager.disable_all(&mut host)?;
        std::fs::remove_dir_all(&data_dir).ok();
        Ok(())
    }
}
