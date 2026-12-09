use uuid::Uuid;

use crate::claims::{Claim, ClaimOwner};
use crate::config::ClaimsConfig;
use crate::geom::BlockPos;
use crate::store::ClaimStore;
use crate::trust::TrustLevel;

/// The four protection questions a claim answers. Each maps to a trust level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtectionAction {
    Access,
    Container,
    Build,
    Manage,
}

impl ProtectionAction {
    pub fn required_trust(self) -> TrustLevel {
        match self {
            Self::Access => TrustLevel::Access,
            Self::Container => TrustLevel::Container,
            Self::Build => TrustLevel::Build,
            Self::Manage => TrustLevel::Permission,
        }
    }
}

/// Why a protection query denied an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DenyReason {
    NotTrusted,
    AdminClaim,
    PvpDisabled,
    WildernessPvpDisabled,
    ExplosionsDisabled,
    ExplosionSourceUntrusted,
    SiegeProtected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtectionDecision {
    Allow,
    Deny(DenyReason),
}

impl ProtectionDecision {
    pub fn is_allowed(self) -> bool {
        matches!(self, Self::Allow)
    }

    pub fn deny_reason(self) -> Option<DenyReason> {
        match self {
            Self::Allow => None,
            Self::Deny(reason) => Some(reason),
        }
    }
}

/// Read-only view over a store and a config that answers protection questions.
pub struct ProtectionQuery<'a> {
    store: &'a ClaimStore,
    config: &'a ClaimsConfig,
}

impl<'a> ProtectionQuery<'a> {
    pub fn new(store: &'a ClaimStore, config: &'a ClaimsConfig) -> Self {
        Self { store, config }
    }

    pub fn check(
        &self,
        player: Uuid,
        action: ProtectionAction,
        pos: BlockPos,
    ) -> ProtectionDecision {
        self.check_with_bypass(player, action, pos, false)
    }

    /// `bypass` is for operator tooling and must be resolved server-side.
    pub fn check_with_bypass(
        &self,
        player: Uuid,
        action: ProtectionAction,
        pos: BlockPos,
        bypass: bool,
    ) -> ProtectionDecision {
        if bypass {
            return ProtectionDecision::Allow;
        }
        let Some(claim) = self.store.claim_at(pos) else {
            return ProtectionDecision::Allow;
        };
        if claim.owner.is_player(player) {
            return ProtectionDecision::Allow;
        }
        if claim.owner.is_admin() {
            return ProtectionDecision::Deny(DenyReason::AdminClaim);
        }
        if action == ProtectionAction::Access && claim.flags.public_access {
            return ProtectionDecision::Allow;
        }
        match self.store.effective_trust(claim, player) {
            Some(level) if level.satisfies(action.required_trust()) => ProtectionDecision::Allow,
            _ => ProtectionDecision::Deny(DenyReason::NotTrusted),
        }
    }

    /// PvP needs both players to hold build trust inside a claim.
    pub fn check_pvp(&self, attacker: Uuid, victim: Uuid, pos: BlockPos) -> ProtectionDecision {
        self.check_pvp_with_bypass(attacker, victim, pos, false)
    }

    pub fn check_pvp_with_bypass(
        &self,
        attacker: Uuid,
        victim: Uuid,
        pos: BlockPos,
        bypass: bool,
    ) -> ProtectionDecision {
        if bypass {
            return ProtectionDecision::Allow;
        }
        let Some(claim) = self.store.claim_at(pos) else {
            return if self.config.wilderness_pvp {
                ProtectionDecision::Allow
            } else {
                ProtectionDecision::Deny(DenyReason::WildernessPvpDisabled)
            };
        };
        if !claim.flags.pvp {
            return ProtectionDecision::Deny(DenyReason::PvpDisabled);
        }
        if claim.owner.is_admin() {
            return ProtectionDecision::Deny(DenyReason::AdminClaim);
        }
        if self.can_build(claim, attacker) && self.can_build(claim, victim) {
            ProtectionDecision::Allow
        } else {
            ProtectionDecision::Deny(DenyReason::NotTrusted)
        }
    }

    /// Explosions from an untrusted source never damage claim blocks. A trusted
    /// builder may detonate only when the claim allows explosions.
    pub fn check_explosion(&self, pos: BlockPos, source: Option<Uuid>) -> ProtectionDecision {
        let Some(claim) = self.store.claim_at(pos) else {
            return ProtectionDecision::Allow;
        };
        if !claim.flags.explosions {
            return ProtectionDecision::Deny(DenyReason::ExplosionsDisabled);
        }
        match source {
            Some(player) if self.can_build(claim, player) => ProtectionDecision::Allow,
            Some(_) => ProtectionDecision::Deny(DenyReason::ExplosionSourceUntrusted),
            None => ProtectionDecision::Deny(DenyReason::ExplosionSourceUntrusted),
        }
    }

    /// Siege damage (cannons, trebuchets) is blocked outright on siege-safe land.
    pub fn check_siege(&self, pos: BlockPos) -> ProtectionDecision {
        match self.store.claim_at(pos) {
            Some(claim) if claim.flags.siege_safe => {
                ProtectionDecision::Deny(DenyReason::SiegeProtected)
            }
            _ => ProtectionDecision::Allow,
        }
    }

    /// Whether the player may build on this claim, owner included.
    pub fn can_build(&self, claim: &Claim, player: Uuid) -> bool {
        if claim.owner.is_player(player) {
            return true;
        }
        if matches!(claim.owner, ClaimOwner::Admin) {
            return false;
        }
        self.store
            .effective_trust(claim, player)
            .is_some_and(|level| level.satisfies(TrustLevel::Build))
    }
}
