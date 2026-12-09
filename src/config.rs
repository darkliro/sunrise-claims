use serde::{Deserialize, Serialize};

use crate::geom::BlockPos;

/// Tunables for claim size, claim-block accrual and the economy hook.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClaimsConfig {
    /// Minimum billable blocks for a top-level claim (area for 2D, volume for 3D).
    pub min_claim_blocks: u64,
    /// Optional maximum billable blocks for a top-level claim.
    pub max_claim_blocks: Option<u64>,
    pub starting_claim_blocks: u64,
    pub claim_block_accrual_per_hour: u64,
    pub buy_price_per_block: f64,
    pub sell_price_per_block: f64,
    /// Whether PvP outside claims is allowed.
    pub wilderness_pvp: bool,
}

impl Default for ClaimsConfig {
    fn default() -> Self {
        Self {
            min_claim_blocks: 100,
            max_claim_blocks: None,
            starting_claim_blocks: 100,
            claim_block_accrual_per_hour: 120,
            buy_price_per_block: 1.0,
            sell_price_per_block: 0.5,
            wilderness_pvp: true,
        }
    }
}

/// How `/claim` turns a position into a claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClaimMode {
    /// Two-corner selection, matching the golden-shovel workflow.
    GoldenShovel,
    /// Claim the 16x16 chunk under the player's feet.
    Chunk,
}

impl ClaimMode {
    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "shovel" | "golden-shovel" | "golden_shovel" | "2d" => Some(Self::GoldenShovel),
            "chunk" | "chunks" => Some(Self::Chunk),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::GoldenShovel => "golden-shovel",
            Self::Chunk => "chunk",
        }
    }
}

/// Per-player claim-mode state: the pending first corner and subclaim toggle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaimSession {
    pub mode: ClaimMode,
    pub corner: Option<BlockPos>,
    pub subdivide: bool,
}

impl Default for ClaimSession {
    fn default() -> Self {
        Self {
            mode: ClaimMode::GoldenShovel,
            corner: None,
            subdivide: false,
        }
    }
}
