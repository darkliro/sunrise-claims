use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::claims::{Claim, ClaimDimension, ClaimFlags, ClaimId, ClaimOwner};
use crate::config::{ClaimMode, ClaimSession, ClaimsConfig};
use crate::economy::{ClaimEconomy, EconomyClaimBlocks};
use crate::error::ClaimError;
use crate::geom::{BlockBox, BlockPos};
use crate::store::ClaimStore;
use crate::trust::TrustLevel;

/// Case-insensitive name to UUID directory used to resolve command arguments.
#[derive(Debug, Clone, Default)]
pub struct PlayerDirectory {
    by_name: BTreeMap<String, Uuid>,
    by_uuid: BTreeMap<Uuid, String>,
}

impl PlayerDirectory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, name: impl Into<String>, uuid: Uuid) {
        let name = name.into();
        self.by_name.insert(name.to_ascii_lowercase(), uuid);
        self.by_uuid.insert(uuid, name);
    }

    pub fn resolve(&self, name: &str) -> Option<Uuid> {
        self.by_name.get(&name.to_ascii_lowercase()).copied()
    }

    pub fn name_of(&self, uuid: Uuid) -> Option<&str> {
        self.by_uuid.get(&uuid).map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.by_uuid.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_uuid.is_empty()
    }
}

/// Claim-block balance for one player. `used` is the running cost of every
/// top-level claim the player owns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ClaimBlocks {
    pub accrued: u64,
    pub bonus: u64,
    pub used: u64,
}

impl ClaimBlocks {
    pub fn available(&self) -> u64 {
        self.accrued
            .saturating_add(self.bonus)
            .saturating_sub(self.used)
    }

    pub fn owned(&self) -> u64 {
        self.accrued.saturating_add(self.bonus)
    }

    pub fn accrue(&mut self, amount: u64) {
        self.accrued = self.accrued.saturating_add(amount);
    }

    pub fn add_bonus(&mut self, amount: u64) {
        self.bonus = self.bonus.saturating_add(amount);
    }

    /// Remove unused blocks, spending the purchased bonus before accrued time.
    pub fn remove_owned(&mut self, amount: u64) -> Result<(), ClaimError> {
        if self.owned() < amount {
            return Err(ClaimError::InsufficientOwnedBlocks {
                requested: amount,
                owned: self.owned(),
            });
        }
        let from_bonus = self.bonus.min(amount);
        self.bonus -= from_bonus;
        let remaining = amount - from_bonus;
        self.accrued = self.accrued.saturating_sub(remaining);
        Ok(())
    }

    pub fn spend(&mut self, amount: u64) -> Result<(), ClaimError> {
        if self.available() < amount {
            return Err(ClaimError::InsufficientClaimBlocks {
                required: amount,
                available: self.available(),
            });
        }
        self.used = self.used.saturating_add(amount);
        Ok(())
    }

    pub fn refund(&mut self, amount: u64) {
        self.used = self.used.saturating_sub(amount);
    }
}

/// Result of an attempted `/claim`: either a finished claim or a pending corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimOutcome {
    Created(ClaimId),
    Pending(BlockPos),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AbandonResult {
    pub removed: Vec<ClaimId>,
    pub refunded: u64,
}

/// Owns claim state, claim-block ledgers, player sessions and the economy hook.
pub struct ClaimsManager {
    pub store: ClaimStore,
    pub config: ClaimsConfig,
    pub blocks: BTreeMap<Uuid, ClaimBlocks>,
    pub sessions: BTreeMap<Uuid, ClaimSession>,
    pub directory: PlayerDirectory,
    economy: Option<Arc<dyn ClaimEconomy>>,
}

impl ClaimsManager {
    pub fn new(config: ClaimsConfig) -> Self {
        Self {
            store: ClaimStore::new(),
            config,
            blocks: BTreeMap::new(),
            sessions: BTreeMap::new(),
            directory: PlayerDirectory::new(),
            economy: None,
        }
    }

    pub fn with_economy(config: ClaimsConfig, economy: Arc<dyn ClaimEconomy>) -> Self {
        let mut manager = Self::new(config);
        manager.economy = Some(economy);
        manager
    }

    pub fn set_economy(&mut self, economy: Arc<dyn ClaimEconomy>) {
        self.economy = Some(economy);
    }

    pub fn economy(&self) -> Option<&dyn ClaimEconomy> {
        self.economy.as_deref()
    }

    pub fn register_player(&mut self, name: impl Into<String>, uuid: Uuid) {
        self.directory.register(name, uuid);
    }

    pub fn blocks_for(&self, player: Uuid) -> ClaimBlocks {
        self.blocks.get(&player).copied().unwrap_or(ClaimBlocks {
            accrued: self.config.starting_claim_blocks,
            bonus: 0,
            used: 0,
        })
    }

    fn blocks_mut(&mut self, player: Uuid) -> &mut ClaimBlocks {
        let starting = self.config.starting_claim_blocks;
        self.blocks.entry(player).or_insert(ClaimBlocks {
            accrued: starting,
            bonus: 0,
            used: 0,
        })
    }

    pub fn session_for(&self, player: Uuid) -> ClaimSession {
        self.sessions.get(&player).copied().unwrap_or_default()
    }

    fn session_mut(&mut self, player: Uuid) -> &mut ClaimSession {
        self.sessions.entry(player).or_default()
    }

    /// Set the claim tool for a player. Returns the previous mode.
    pub fn set_claim_mode(&mut self, player: Uuid, mode: ClaimMode) -> ClaimMode {
        let session = self.session_mut(player);
        let previous = session.mode;
        session.mode = mode;
        previous
    }

    /// Toggle subclaim creation. Returns the new state.
    pub fn toggle_subdivide(&mut self, player: Uuid) -> bool {
        let session = self.session_mut(player);
        session.subdivide = !session.subdivide;
        session.subdivide
    }

    /// Add claim blocks for time played. Returns the whole blocks gained.
    pub fn accrue_playtime(&mut self, player: Uuid, played: Duration) -> u64 {
        let gained = played
            .as_secs()
            .saturating_mul(self.config.claim_block_accrual_per_hour)
            / 3600;
        if gained > 0 {
            self.blocks_mut(player).accrue(gained);
        }
        gained
    }

    pub fn accrue_blocks(&mut self, player: Uuid, amount: u64) {
        self.blocks_mut(player).accrue(amount);
    }

    /// Create a claim from two corners. 2D claims are expanded to full height.
    pub fn create_claim(
        &mut self,
        actor: Uuid,
        pos1: BlockPos,
        pos2: BlockPos,
        dimension: ClaimDimension,
        admin: bool,
    ) -> Result<ClaimId, ClaimError> {
        let subdividing = self.session_for(actor).subdivide;
        let bounds = match dimension {
            ClaimDimension::TwoD => BlockBox::full_height(pos1, pos2),
            ClaimDimension::ThreeD => BlockBox::from_corners(pos1, pos2),
        };
        if !bounds.is_valid() {
            return Err(ClaimError::InvalidBounds);
        }

        let parent = if subdividing {
            let parent = self
                .store
                .claim_at(pos1)
                .ok_or(ClaimError::SubdivideWithoutParent)?;
            if !admin && !self.can_manage(parent, actor) {
                return Err(ClaimError::NotTrusted);
            }
            Some(parent.id)
        } else {
            None
        };

        let blocks = dimension.block_count(&bounds);
        let owner = if admin {
            ClaimOwner::Admin
        } else if let Some(parent_id) = parent {
            self.store
                .get(parent_id)
                .map(|claim| claim.owner)
                .unwrap_or(ClaimOwner::Player(actor))
        } else {
            ClaimOwner::Player(actor)
        };

        let chargeable = !admin && parent.is_none();
        if chargeable {
            self.check_size(blocks)?;
            self.blocks_mut(actor).spend(blocks)?;
        }

        let id = self.store.allocate_id();
        let claim = Claim::new(id, owner, parent, bounds, dimension, 0);
        if let Err(error) = self.store.insert(claim) {
            if chargeable {
                self.blocks_mut(actor).refund(blocks);
            }
            return Err(error);
        }
        Ok(id)
    }

    fn check_size(&self, blocks: u64) -> Result<(), ClaimError> {
        if blocks < self.config.min_claim_blocks {
            return Err(ClaimError::TooSmall {
                minimum: self.config.min_claim_blocks,
                actual: blocks,
            });
        }
        if let Some(maximum) = self.config.max_claim_blocks
            && blocks > maximum
        {
            return Err(ClaimError::TooLarge {
                maximum,
                actual: blocks,
            });
        }
        Ok(())
    }

    /// Run the `/claim` tool: chunk mode claims immediately, shovel mode needs
    /// two clicks and reports the pending corner in between.
    pub fn claim_with_tool(
        &mut self,
        actor: Uuid,
        pos: BlockPos,
        dimension: ClaimDimension,
    ) -> Result<ClaimOutcome, ClaimError> {
        let session = self.session_for(actor);
        match session.mode {
            ClaimMode::Chunk => {
                let chunk = pos.chunk();
                let id = self.create_claim(
                    actor,
                    chunk.min_block(),
                    chunk.max_block(),
                    ClaimDimension::TwoD,
                    false,
                )?;
                Ok(ClaimOutcome::Created(id))
            }
            ClaimMode::GoldenShovel => match session.corner {
                Some(corner) => {
                    self.session_mut(actor).corner = None;
                    let id = self.create_claim(actor, corner, pos, dimension, false)?;
                    Ok(ClaimOutcome::Created(id))
                }
                None => {
                    self.session_mut(actor).corner = Some(pos);
                    Ok(ClaimOutcome::Pending(pos))
                }
            },
        }
    }

    /// Claim a square of `radius` blocks around the player.
    pub fn claim_radius(
        &mut self,
        actor: Uuid,
        pos: BlockPos,
        radius: i32,
        dimension: ClaimDimension,
    ) -> Result<ClaimId, ClaimError> {
        let radius = radius.max(0);
        let min = BlockPos::new(
            pos.x.saturating_sub(radius),
            pos.y,
            pos.z.saturating_sub(radius),
        );
        let max = BlockPos::new(
            pos.x.saturating_add(radius),
            pos.y,
            pos.z.saturating_add(radius),
        );
        self.create_claim(actor, min, max, dimension, false)
    }

    /// Remove the claim the player is standing in and refund its blocks.
    pub fn abandon_claim(
        &mut self,
        actor: Uuid,
        pos: BlockPos,
        admin: bool,
    ) -> Result<AbandonResult, ClaimError> {
        let claim = self
            .store
            .claim_at(pos)
            .cloned()
            .ok_or(ClaimError::NoClaimHere)?;
        if !admin && !claim.owner.is_player(actor) {
            return Err(ClaimError::NotOwner);
        }
        let refunded = match (claim.owner, claim.parent) {
            (ClaimOwner::Player(owner), None) => {
                let blocks = claim.block_count();
                self.blocks_mut(owner).refund(blocks);
                blocks
            }
            _ => 0,
        };
        let removed = self
            .store
            .remove(claim.id)?
            .into_iter()
            .map(|claim| claim.id)
            .collect();
        Ok(AbandonResult { removed, refunded })
    }

    /// Grow a claim to `new_bounds`; only expansion is allowed.
    pub fn extend_claim(
        &mut self,
        actor: Uuid,
        claim_id: ClaimId,
        new_bounds: BlockBox,
        admin: bool,
    ) -> Result<(Claim, u64), ClaimError> {
        let existing = self
            .store
            .get(claim_id)
            .cloned()
            .ok_or(ClaimError::NotFound { claim: claim_id })?;
        if !admin && !existing.owner.is_player(actor) {
            return Err(ClaimError::NotOwner);
        }
        let old_blocks = existing.block_count();
        let mut prospective = new_bounds;
        if existing.dimension == ClaimDimension::TwoD {
            prospective.min.y = i32::MIN;
            prospective.max.y = i32::MAX;
        }
        if !prospective.contains_box(&existing.bounds) {
            return Err(ClaimError::CannotShrink);
        }
        let new_blocks = existing.dimension.block_count(&prospective);
        let delta = new_blocks.saturating_sub(old_blocks);
        let chargeable = !admin && existing.parent.is_none() && !existing.is_admin_claim();
        let payer = match existing.owner {
            ClaimOwner::Player(owner) => owner,
            ClaimOwner::Admin => actor,
        };
        if chargeable && delta > 0 {
            self.blocks_mut(payer).spend(delta)?;
        }
        match self.store.resize(claim_id, prospective) {
            Ok(claim) => Ok((claim, if chargeable { delta } else { 0 })),
            Err(error) => {
                if chargeable && delta > 0 {
                    self.blocks_mut(payer).refund(delta);
                }
                Err(error)
            }
        }
    }

    pub fn can_manage(&self, claim: &Claim, actor: Uuid) -> bool {
        if claim.owner.is_player(actor) {
            return true;
        }
        if claim.is_admin_claim() {
            return false;
        }
        self.store
            .effective_trust(claim, actor)
            .is_some_and(|level| level.satisfies(TrustLevel::Permission))
    }

    /// Grant or upgrade a trust level on a claim.
    pub fn trust(
        &mut self,
        claim_id: ClaimId,
        actor: Uuid,
        target: Uuid,
        level: TrustLevel,
        admin: bool,
    ) -> Result<(), ClaimError> {
        let claim = self
            .store
            .get(claim_id)
            .cloned()
            .ok_or(ClaimError::NotFound { claim: claim_id })?;
        if target == actor {
            return Err(ClaimError::CannotTrustSelf);
        }
        if claim.owner.is_player(target) {
            return Err(ClaimError::CannotTrustOwner);
        }
        if !admin && !self.can_manage(&claim, actor) {
            return Err(ClaimError::NotTrusted);
        }
        self.store
            .get_mut(claim_id)
            .ok_or(ClaimError::NotFound { claim: claim_id })?
            .trust
            .insert(target, level);
        Ok(())
    }

    pub fn untrust(
        &mut self,
        claim_id: ClaimId,
        actor: Uuid,
        target: Uuid,
        admin: bool,
    ) -> Result<bool, ClaimError> {
        let claim = self
            .store
            .get(claim_id)
            .cloned()
            .ok_or(ClaimError::NotFound { claim: claim_id })?;
        if !admin && !self.can_manage(&claim, actor) {
            return Err(ClaimError::NotTrusted);
        }
        let removed = self
            .store
            .get_mut(claim_id)
            .ok_or(ClaimError::NotFound { claim: claim_id })?
            .trust
            .remove(&target)
            .is_some();
        Ok(removed)
    }

    pub fn trust_list(&self, claim_id: ClaimId) -> Result<Vec<(Uuid, TrustLevel)>, ClaimError> {
        let claim = self
            .store
            .get(claim_id)
            .ok_or(ClaimError::NotFound { claim: claim_id })?;
        Ok(claim
            .trust
            .iter()
            .map(|(uuid, level)| (*uuid, *level))
            .collect())
    }

    pub fn update_flags(
        &mut self,
        claim_id: ClaimId,
        actor: Uuid,
        flags: ClaimFlags,
        admin: bool,
    ) -> Result<(), ClaimError> {
        let claim = self
            .store
            .get(claim_id)
            .cloned()
            .ok_or(ClaimError::NotFound { claim: claim_id })?;
        if !admin && !self.can_manage(&claim, actor) {
            return Err(ClaimError::NotTrusted);
        }
        self.store
            .get_mut(claim_id)
            .ok_or(ClaimError::NotFound { claim: claim_id })?
            .flags = flags;
        Ok(())
    }

    /// Buy claim blocks through the configured economy.
    pub fn buy_claim_blocks(
        &mut self,
        player: Uuid,
        blocks: u64,
    ) -> Result<ClaimBlocks, ClaimError> {
        if blocks == 0 {
            return Err(ClaimError::InvalidAmount);
        }
        let economy = self.economy.clone().ok_or(ClaimError::EconomyUnavailable)?;
        let purchase = EconomyClaimBlocks::buy_quote(&self.config, blocks);
        if !economy.withdraw(player, purchase.total()) {
            return Err(ClaimError::EconomyRejected);
        }
        let ledger = self.blocks_mut(player);
        ledger.add_bonus(blocks);
        Ok(*ledger)
    }

    /// Sell unused claim blocks back to the economy.
    pub fn sell_claim_blocks(
        &mut self,
        player: Uuid,
        blocks: u64,
    ) -> Result<(ClaimBlocks, f64), ClaimError> {
        if blocks == 0 {
            return Err(ClaimError::InvalidAmount);
        }
        let economy = self.economy.clone().ok_or(ClaimError::EconomyUnavailable)?;
        let available = self.blocks_for(player).available();
        if available < blocks {
            return Err(ClaimError::InsufficientOwnedBlocks {
                requested: blocks,
                owned: available,
            });
        }
        let purchase = EconomyClaimBlocks::sell_quote(&self.config, blocks);
        self.blocks_mut(player).remove_owned(blocks)?;
        if !economy.deposit(player, purchase.total()) {
            self.blocks_mut(player).add_bonus(blocks);
            return Err(ClaimError::EconomyRejected);
        }
        Ok((self.blocks_for(player), purchase.total()))
    }
}
