use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::geom::BlockBox;
use crate::trust::TrustLevel;

/// Stable identifier for a claim. Never reused within one store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ClaimId(pub u64);

impl fmt::Display for ClaimId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Who a claim belongs to. Admin claims exist so operators can protect land
/// that never belongs to a player and never consumes claim blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClaimOwner {
    Player(Uuid),
    Admin,
}

impl ClaimOwner {
    pub fn player(uuid: Uuid) -> Self {
        Self::Player(uuid)
    }

    pub fn is_player(&self, uuid: Uuid) -> bool {
        matches!(self, Self::Player(owner) if *owner == uuid)
    }

    pub fn is_admin(&self) -> bool {
        matches!(self, Self::Admin)
    }
}

/// A 2D claim runs from the bottom to the top of the world; a 3D claim is
/// bounded vertically as well.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClaimDimension {
    TwoD,
    ThreeD,
}

impl ClaimDimension {
    /// How many claim blocks this shape consumes.
    pub fn block_count(self, bounds: &BlockBox) -> u64 {
        match self {
            Self::TwoD => bounds.area_2d(),
            Self::ThreeD => bounds.volume(),
        }
    }
}

/// Per-claim switches mirrored from GriefPrevention's claim flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaimFlags {
    pub pvp: bool,
    pub explosions: bool,
    pub siege_safe: bool,
    pub public_access: bool,
}

impl Default for ClaimFlags {
    fn default() -> Self {
        Self {
            pvp: true,
            explosions: false,
            siege_safe: true,
            public_access: false,
        }
    }
}

/// A single claim, optionally nested inside another claim.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claim {
    pub id: ClaimId,
    pub owner: ClaimOwner,
    pub parent: Option<ClaimId>,
    pub bounds: BlockBox,
    pub dimension: ClaimDimension,
    pub name: Option<String>,
    pub flags: ClaimFlags,
    pub trust: BTreeMap<Uuid, TrustLevel>,
    pub created_at: i64,
}

impl Claim {
    pub fn new(
        id: ClaimId,
        owner: ClaimOwner,
        parent: Option<ClaimId>,
        bounds: BlockBox,
        dimension: ClaimDimension,
        created_at: i64,
    ) -> Self {
        Self {
            id,
            owner,
            parent,
            bounds,
            dimension,
            name: None,
            flags: ClaimFlags::default(),
            trust: BTreeMap::new(),
            created_at,
        }
    }

    pub fn is_subclaim(&self) -> bool {
        self.parent.is_some()
    }

    pub fn is_admin_claim(&self) -> bool {
        self.owner.is_admin()
    }

    /// Blocks this claim costs, in the units the claim-block ledger uses.
    pub fn block_count(&self) -> u64 {
        self.dimension.block_count(&self.bounds)
    }

    pub fn trust_level(&self, player: Uuid) -> Option<TrustLevel> {
        self.trust.get(&player).copied()
    }
}
