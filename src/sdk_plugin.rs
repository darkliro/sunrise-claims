//! `sunrise-plugin-sdk` host binding for the land-claim engine.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use sunrise_plugin_sdk::actor::MessageSink;
use sunrise_plugin_sdk::brigadier::ArgumentType;
use sunrise_plugin_sdk::command::{ArgSpec, CommandContext as SdkCommandContext, CommandSpec};
use sunrise_plugin_sdk::entity::EntityId;
use sunrise_plugin_sdk::error::{SdkError, SdkResult};
use sunrise_plugin_sdk::event::{Cancellable, EventPriority};
use sunrise_plugin_sdk::events::block::{BlockBreakEvent, BlockExplodeEvent, BlockPlaceEvent};
use sunrise_plugin_sdk::events::entity::EntityDamageByEntityEvent;
use sunrise_plugin_sdk::events::player::{InteractAction, PlayerInteractEvent};
use sunrise_plugin_sdk::identity::{PlayerId, WorldId};
use sunrise_plugin_sdk::manager::{Plugin, PluginContext};
use sunrise_plugin_sdk::plugin::{ApiVersion, CommandResult, PluginMeta};
use sunrise_plugin_sdk::server::ServerContext;
use sunrise_plugin_sdk::spatial::BlockPos as SdkBlockPos;
use uuid::Uuid;

use crate::commands::{self, CommandContext as EngineCommandContext};
use crate::config::ClaimsConfig;
use crate::geom::{BlockPos, Facing};
use crate::manager::ClaimsManager;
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
}

/// Thread-safe facade over [`ClaimsManager`] shared between the service registry, commands
/// and protection listeners.
pub struct ClaimsService {
    manager: Mutex<ClaimsManager>,
    data_dir: Mutex<Option<PathBuf>>,
}

impl ClaimsService {
    pub fn new(config: ClaimsConfig) -> Self {
        Self {
            manager: Mutex::new(ClaimsManager::new(config)),
            data_dir: Mutex::new(None),
        }
    }

    pub fn with_manager(manager: ClaimsManager) -> Self {
        Self {
            manager: Mutex::new(manager),
            data_dir: Mutex::new(None),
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
        self.lock().store = store;
        Ok(())
    }

    /// Write the current claims atomically so a crash never leaves a partial file.
    pub fn persist(&self) -> Result<(), String> {
        let Some(path) = self.persistence_path() else {
            return Ok(());
        };
        let persisted = PersistedClaims {
            version: CLAIMS_FILE_VERSION,
            store: self.lock().store.snapshot(),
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

/// `sunrise-plugin-sdk` v3.3.0 host binding for `sunrise-claims`.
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
            .with_api_version(ApiVersion::new(5, 0));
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
            move |event, _server| {
                if event.cancelled {
                    return;
                }
                if denies_action(
                    &break_service,
                    event.player,
                    ProtectionAction::Build,
                    block_pos(event.pos),
                ) {
                    event.set_cancelled(true);
                }
            },
        );

        let place_service = Arc::clone(&self.service);
        ctx.subscribe_cancellable::<BlockPlaceEvent>(
            EventPriority::High,
            false,
            move |event, _server| {
                if event.cancelled {
                    return;
                }
                if denies_action(
                    &place_service,
                    event.player,
                    ProtectionAction::Build,
                    block_pos(event.pos),
                ) {
                    event.set_cancelled(true);
                }
            },
        );

        let interact_service = Arc::clone(&self.service);
        ctx.subscribe_cancellable::<PlayerInteractEvent>(
            EventPriority::High,
            true,
            move |event, _server| {
                if !matches!(
                    event.action,
                    InteractAction::RightClickBlock | InteractAction::Physical
                ) {
                    return;
                }
                let Some(clicked) = event.clicked_block else {
                    return;
                };
                if denies_action(
                    &interact_service,
                    event.player,
                    ProtectionAction::Container,
                    block_pos(clicked),
                ) {
                    event.set_cancelled(true);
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
                let manager = pvp_service.lock();
                let query = ProtectionQuery::new(&manager.store, &manager.config);
                if !query
                    .check_pvp(attacker, victim, block_pos(location.block_pos()))
                    .is_allowed()
                {
                    event.set_cancelled(true);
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

        register_commands(ctx)
    }

    fn on_disable(&mut self, _ctx: &mut PluginContext<'_>) -> SdkResult<()> {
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
    let mut found = None;
    server.with_world(world, &mut |view| {
        view.with_entity(entity, &mut |entity| {
            let kind = entity.kind();
            if kind.namespace() == "minecraft" && kind.key() == "player" {
                found = Some(Uuid::from_u128(entity.entity_uuid().as_u128()));
            }
        });
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plugin_declares_the_v50_api() {
        let plugin = ClaimsPlugin::new();
        let meta = plugin.meta();
        assert_eq!(meta.name, PLUGIN_NAME);
        assert_eq!(meta.api_version, Some(ApiVersion::new(5, 0)));
    }
}
