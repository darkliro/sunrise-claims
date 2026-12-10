use uuid::Uuid;

use crate::claims::{Claim, ClaimDimension, ClaimOwner};
use crate::config::{ClaimMode, ClaimsConfig};
use crate::error::ClaimError;
use crate::geom::{BlockBox, BlockPos, Facing};
use crate::manager::{ClaimOutcome, ClaimsManager};
use crate::trust::TrustLevel;

/// Everything a command needs to know about the player running it.
#[derive(Debug, Clone, Copy)]
pub struct CommandContext {
    pub actor: Uuid,
    pub position: BlockPos,
    pub facing: Facing,
    pub admin: bool,
}

impl CommandContext {
    pub fn new(actor: Uuid, position: BlockPos, facing: Facing) -> Self {
        Self {
            actor,
            position,
            facing,
            admin: false,
        }
    }

    pub fn admin(actor: Uuid, position: BlockPos, facing: Facing) -> Self {
        Self {
            actor,
            position,
            facing,
            admin: true,
        }
    }
}

/// Text a command produced, plus whether it changed state successfully.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CommandOutput {
    pub messages: Vec<String>,
    pub success: bool,
}

impl CommandOutput {
    pub fn ok(message: impl Into<String>) -> Self {
        Self {
            messages: vec![message.into()],
            success: true,
        }
    }

    pub fn ok_lines(messages: Vec<String>) -> Self {
        Self {
            messages,
            success: true,
        }
    }

    pub fn err(message: impl Into<String>) -> Self {
        Self {
            messages: vec![message.into()],
            success: false,
        }
    }

    fn from_error(error: &ClaimError) -> Self {
        Self::err(error.to_string())
    }
}

/// Parse and run one command line. Unknown commands return usage text instead
/// of failing, matching how a chat command dispatcher behaves.
pub fn dispatch(manager: &mut ClaimsManager, ctx: &CommandContext, line: &str) -> CommandOutput {
    let cleaned = line.trim().trim_start_matches('/');
    let mut parts = cleaned.split_whitespace();
    let Some(command) = parts.next() else {
        return CommandOutput::err("Usage: /claim, /abandonclaim, /trust, /untrust");
    };
    let args: Vec<&str> = parts.collect();
    match command.to_ascii_lowercase().as_str() {
        "claim" => command_claim(manager, ctx, &args),
        "abandonclaim" | "unclaim" => command_abandon(manager, ctx),
        "trust" => command_trust(manager, ctx, &args, TrustLevel::Build),
        "accesstrust" => command_trust(manager, ctx, &args, TrustLevel::Access),
        "containertrust" => command_trust(manager, ctx, &args, TrustLevel::Container),
        "permissiontrust" => command_trust(manager, ctx, &args, TrustLevel::Permission),
        "untrust" => command_untrust(manager, ctx, &args),
        "trustlist" => command_trustlist(manager, ctx),
        "claimlist" => command_claimlist(manager, ctx, &args),
        "extendclaim" => command_extend(manager, ctx, &args),
        "subdivideclaims" => command_subdivide(manager, ctx),
        "claimmode" => command_claimmode(manager, ctx, &args),
        other => CommandOutput::err(format!("Unknown command '/{other}'.")),
    }
}

fn command_claim(
    manager: &mut ClaimsManager,
    ctx: &CommandContext,
    args: &[&str],
) -> CommandOutput {
    let mut dimension = ClaimDimension::TwoD;
    let mut radius = None;
    for arg in args {
        match *arg {
            "3d" | "-3d" | "--3d" => dimension = ClaimDimension::ThreeD,
            value => match value.parse::<i32>() {
                Ok(parsed) if parsed >= 0 => radius = Some(parsed),
                _ => return CommandOutput::err("Usage: /claim [radius] [3d]"),
            },
        }
    }
    let result = match radius {
        Some(radius) => manager
            .claim_radius(ctx.actor, ctx.position, radius, dimension)
            .map(ClaimOutcome::Created),
        None => manager.claim_with_tool(ctx.actor, ctx.position, dimension),
    };
    match result {
        Ok(ClaimOutcome::Pending(pos)) => CommandOutput::ok(format!(
            "First corner set at {}. Right-click the opposite corner to finish the claim.",
            format_pos(pos)
        )),
        Ok(ClaimOutcome::Created(id)) => match manager.store.get(id) {
            Some(claim) => CommandOutput::ok(format!(
                "Claim #{} created covering {} blocks ({}).",
                claim.id,
                claim.block_count(),
                dimension_label(claim.dimension)
            )),
            None => CommandOutput::ok(format!("Claim #{id} created.")),
        },
        Err(error) => CommandOutput::from_error(&error),
    }
}

fn command_abandon(manager: &mut ClaimsManager, ctx: &CommandContext) -> CommandOutput {
    match manager.abandon_claim(ctx.actor, ctx.position, ctx.admin) {
        Ok(result) => {
            let mut message = format!("Abandoned {} claim(s).", result.removed.len());
            if result.refunded > 0 {
                message.push_str(&format!(" Refunded {} claim blocks.", result.refunded));
            }
            CommandOutput::ok(message)
        }
        Err(error) => CommandOutput::from_error(&error),
    }
}

fn command_trust(
    manager: &mut ClaimsManager,
    ctx: &CommandContext,
    args: &[&str],
    default_level: TrustLevel,
) -> CommandOutput {
    let Some(name) = args.first() else {
        return CommandOutput::err("Usage: /trust <player> [access|container|build|permission]");
    };
    let level = match args.get(1) {
        Some(raw) => match TrustLevel::parse(raw) {
            Some(level) => level,
            None => return CommandOutput::err(format!("Unknown trust level '{}'.", raw)),
        },
        None => default_level,
    };
    let Some(target) = resolve_player(manager, name) else {
        return CommandOutput::err(format!("Unknown player '{name}'."));
    };
    let Some(claim) = manager.store.claim_at(ctx.position) else {
        return CommandOutput::err(ClaimError::NoClaimHere.to_string());
    };
    let claim_id = claim.id;
    match manager.trust(claim_id, ctx.actor, target, level, ctx.admin) {
        Ok(()) => CommandOutput::ok(format!(
            "Trusted {} with {} on claim #{}.",
            display_player(manager, target),
            level,
            claim_id
        )),
        Err(error) => CommandOutput::from_error(&error),
    }
}

fn command_untrust(
    manager: &mut ClaimsManager,
    ctx: &CommandContext,
    args: &[&str],
) -> CommandOutput {
    let Some(name) = args.first() else {
        return CommandOutput::err("Usage: /untrust <player>");
    };
    let Some(target) = resolve_player(manager, name) else {
        return CommandOutput::err(format!("Unknown player '{name}'."));
    };
    let Some(claim) = manager.store.claim_at(ctx.position) else {
        return CommandOutput::err(ClaimError::NoClaimHere.to_string());
    };
    let claim_id = claim.id;
    match manager.untrust(claim_id, ctx.actor, target, ctx.admin) {
        Ok(true) => CommandOutput::ok(format!(
            "Removed {} from the trust list of claim #{}.",
            display_player(manager, target),
            claim_id
        )),
        Ok(false) => CommandOutput::ok(format!(
            "{} was not trusted on claim #{}.",
            display_player(manager, target),
            claim_id
        )),
        Err(error) => CommandOutput::from_error(&error),
    }
}

fn command_trustlist(manager: &mut ClaimsManager, ctx: &CommandContext) -> CommandOutput {
    let Some(claim) = manager.store.claim_at(ctx.position) else {
        return CommandOutput::err(ClaimError::NoClaimHere.to_string());
    };
    let claim_id = claim.id;
    match manager.trust_list(claim_id) {
        Ok(entries) if entries.is_empty() => {
            CommandOutput::ok(format!("No players are trusted on claim #{claim_id}."))
        }
        Ok(entries) => {
            let mut lines = vec![format!("Trust list for claim #{claim_id}:")];
            for (uuid, level) in entries {
                lines.push(format!("- {} ({})", display_player(manager, uuid), level));
            }
            CommandOutput::ok_lines(lines)
        }
        Err(error) => CommandOutput::from_error(&error),
    }
}

fn command_claimlist(
    manager: &mut ClaimsManager,
    ctx: &CommandContext,
    args: &[&str],
) -> CommandOutput {
    let owner = match args.first() {
        None => ClaimOwner::Player(ctx.actor),
        Some(&"all") => {
            if !ctx.admin {
                return CommandOutput::err("Only administrators can list every claim.");
            }
            ClaimOwner::Admin
        }
        Some(name) => {
            if !ctx.admin && !name.eq_ignore_ascii_case(&display_player(manager, ctx.actor)) {
                return CommandOutput::err("Only administrators can list another player's claims.");
            }
            match resolve_player(manager, name) {
                Some(uuid) => ClaimOwner::Player(uuid),
                None => return CommandOutput::err(format!("Unknown player '{name}'.")),
            }
        }
    };
    let list_all = args
        .first()
        .is_some_and(|value| value.eq_ignore_ascii_case("all"));
    let claims: Vec<&Claim> = if list_all {
        manager.store.claims().collect()
    } else {
        manager.store.claims_owned_by(owner)
    };
    if claims.is_empty() {
        return CommandOutput::ok("No claims found.");
    }
    let mut lines = vec![format!("{} claim(s):", claims.len())];
    for claim in claims {
        lines.push(format!(
            "- #{} {} {} {}",
            claim.id,
            format_bounds(&claim.bounds),
            dimension_label(claim.dimension),
            owner_label(manager, claim.owner)
        ));
    }
    CommandOutput::ok_lines(lines)
}

fn command_extend(
    manager: &mut ClaimsManager,
    ctx: &CommandContext,
    args: &[&str],
) -> CommandOutput {
    let Some(raw) = args.first() else {
        return CommandOutput::err("Usage: /extendclaim <blocks> [north|south|east|west|up|down]");
    };
    let Ok(amount) = raw.parse::<i32>() else {
        return CommandOutput::err("Usage: /extendclaim <blocks> [direction]");
    };
    if amount <= 0 {
        return CommandOutput::err("Extension must be greater than zero.");
    }
    let facing = match args.get(1) {
        Some(direction) => match Facing::parse(direction) {
            Some(facing) => facing,
            None => return CommandOutput::err(format!("Unknown direction '{direction}'.")),
        },
        None => ctx.facing,
    };
    let Some(claim) = manager.store.claim_at(ctx.position).cloned() else {
        return CommandOutput::err(ClaimError::NoClaimHere.to_string());
    };
    if claim.dimension == ClaimDimension::TwoD && matches!(facing, Facing::Up | Facing::Down) {
        return CommandOutput::err("Vertical extension needs a 3D claim.");
    }
    let mut bounds = claim.bounds;
    match facing {
        Facing::North => bounds.min.z = bounds.min.z.saturating_sub(amount),
        Facing::South => bounds.max.z = bounds.max.z.saturating_add(amount),
        Facing::East => bounds.max.x = bounds.max.x.saturating_add(amount),
        Facing::West => bounds.min.x = bounds.min.x.saturating_sub(amount),
        Facing::Up => bounds.max.y = bounds.max.y.saturating_add(amount),
        Facing::Down => bounds.min.y = bounds.min.y.saturating_sub(amount),
    }
    match manager.extend_claim(ctx.actor, claim.id, bounds, ctx.admin) {
        Ok((claim, charged)) => CommandOutput::ok(format!(
            "Extended claim #{} to {} blocks ({} claim blocks charged).",
            claim.id,
            claim.block_count(),
            charged
        )),
        Err(error) => CommandOutput::from_error(&error),
    }
}

fn command_subdivide(manager: &mut ClaimsManager, ctx: &CommandContext) -> CommandOutput {
    let enabled = manager.toggle_subdivide(ctx.actor);
    if enabled {
        CommandOutput::ok(
            "Subdivision mode enabled. Your next /claim creates a subclaim inside the current claim.",
        )
    } else {
        CommandOutput::ok("Subdivision mode disabled.")
    }
}

fn command_claimmode(
    manager: &mut ClaimsManager,
    ctx: &CommandContext,
    args: &[&str],
) -> CommandOutput {
    let Some(raw) = args.first() else {
        return CommandOutput::err("Usage: /claimmode <golden-shovel|chunk>");
    };
    let Some(mode) = ClaimMode::parse(raw) else {
        return CommandOutput::err(format!("Unknown claim mode '{raw}'."));
    };
    manager.set_claim_mode(ctx.actor, mode);
    CommandOutput::ok(format!("Claim mode set to {}.", mode.label()))
}

fn resolve_player(manager: &ClaimsManager, name: &str) -> Option<Uuid> {
    manager
        .directory
        .resolve(name)
        .or_else(|| Uuid::parse_str(name).ok())
}

fn display_player(manager: &ClaimsManager, uuid: Uuid) -> String {
    manager
        .directory
        .name_of(uuid)
        .map(str::to_string)
        .unwrap_or_else(|| uuid.to_string())
}

fn owner_label(manager: &ClaimsManager, owner: ClaimOwner) -> String {
    match owner {
        ClaimOwner::Player(uuid) => format!("owned by {}", display_player(manager, uuid)),
        ClaimOwner::Admin => "admin claim".to_string(),
    }
}

fn dimension_label(dimension: ClaimDimension) -> &'static str {
    match dimension {
        ClaimDimension::TwoD => "2D",
        ClaimDimension::ThreeD => "3D",
    }
}

fn format_pos(pos: BlockPos) -> String {
    format!("({}, {}, {})", pos.x, pos.y, pos.z)
}

fn format_bounds(bounds: &BlockBox) -> String {
    format!(
        "[{},{} -> {},{}]",
        bounds.min.x, bounds.min.z, bounds.max.x, bounds.max.z
    )
}

impl ClaimsConfig {
    /// Small helper for command prompts that quote the configured prices.
    pub fn buy_summary(&self, blocks: u64) -> String {
        format!(
            "{} blocks cost {:.2} at {:.2} per block.",
            blocks,
            blocks as f64 * self.buy_price_per_block,
            self.buy_price_per_block
        )
    }
}
