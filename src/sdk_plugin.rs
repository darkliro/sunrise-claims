//! `sunrise-plugin-sdk` v3.3.0 host binding for the land-claim engine.

use std::sync::{Arc, Mutex, MutexGuard};

use sunrise_plugin_sdk::actor::MessageSink;
use sunrise_plugin_sdk::brigadier::ArgumentType;
use sunrise_plugin_sdk::command::{ArgSpec, CommandContext as SdkCommandContext, CommandSpec};
use sunrise_plugin_sdk::error::SdkResult;
use sunrise_plugin_sdk::event::{Cancellable, EventPriority};
use sunrise_plugin_sdk::events::block::{BlockBreakEvent, BlockPlaceEvent};
use sunrise_plugin_sdk::identity::PlayerId;
use sunrise_plugin_sdk::manager::{Plugin, PluginContext};
use sunrise_plugin_sdk::plugin::{CommandResult, PluginMeta};
use sunrise_plugin_sdk::server::ServerContext;
use sunrise_plugin_sdk::spatial::BlockPos as SdkBlockPos;
use uuid::Uuid;

use crate::commands::{self, CommandContext as EngineCommandContext};
use crate::config::ClaimsConfig;
use crate::geom::{BlockPos, Facing};
use crate::manager::ClaimsManager;
use crate::protection::{ProtectionAction, ProtectionQuery};

pub const PLUGIN_NAME: &str = "sunrise-claims";
pub const VAULT_SOFT_DEPENDENCY: &str = "sunrise-vault";

/// Thread-safe facade over [`ClaimsManager`] shared between the service registry, commands
/// and protection listeners.
pub struct ClaimsService {
    manager: Mutex<ClaimsManager>,
}

impl ClaimsService {
    pub fn new(config: ClaimsConfig) -> Self {
        Self {
            manager: Mutex::new(ClaimsManager::new(config)),
        }
    }

    pub fn with_manager(manager: ClaimsManager) -> Self {
        Self {
            manager: Mutex::new(manager),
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
        let mut meta = PluginMeta::new(Self::NAME, env!("CARGO_PKG_VERSION"));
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
        ctx.register_service(Arc::clone(&self.service))?;
        ctx.subscribe_cancellable::<BlockBreakEvent>(
            EventPriority::High,
            false,
            |event, server| {
                if denies_block_action(event.player, event.pos, server) {
                    event.set_cancelled(true);
                }
            },
        );
        ctx.subscribe_cancellable::<BlockPlaceEvent>(
            EventPriority::High,
            false,
            |event, server| {
                if denies_block_action(event.player, event.pos, server) {
                    event.set_cancelled(true);
                }
            },
        );
        register_commands(ctx)
    }

    fn on_disable(&mut self, _ctx: &mut PluginContext<'_>) -> SdkResult<()> {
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
        Box::new(handle_trust),
    )?;
    ctx.register_command(
        CommandSpec::new("unclaim")
            .alias("abandonclaim")
            .description("Abandon the claim you are standing in")
            .usage("/unclaim"),
        Box::new(handle_unclaim),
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

fn handle_trust(
    ctx: &SdkCommandContext<'_>,
    server: &mut dyn ServerContext,
    sink: &mut dyn MessageSink,
) -> CommandResult {
    let Some(engine_ctx) = engine_context(ctx) else {
        return CommandResult::Error("trust commands must be run by a player".to_owned());
    };
    let line = join_tokens(ctx.label, ctx.args);
    run_command(server, sink, &engine_ctx, &line)
}

fn handle_unclaim(
    ctx: &SdkCommandContext<'_>,
    server: &mut dyn ServerContext,
    sink: &mut dyn MessageSink,
) -> CommandResult {
    let Some(engine_ctx) = engine_context(ctx) else {
        return CommandResult::Error("claim commands must be run by a player".to_owned());
    };
    run_command(server, sink, &engine_ctx, "abandonclaim")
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

fn denies_block_action(player: PlayerId, pos: SdkBlockPos, server: &dyn ServerContext) -> bool {
    let Ok(service) = server.services().require::<ClaimsService>() else {
        return false;
    };
    let manager = service.lock();
    let query = ProtectionQuery::new(&manager.store, &manager.config);
    let decision = query.check(
        Uuid::from_u128(player.as_u128()),
        ProtectionAction::Build,
        BlockPos::new(pos.x, pos.y, pos.z),
    );
    !decision.is_allowed()
}
