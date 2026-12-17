//! Standalone land-claim engine with GriefPrevention / Lands-shaped behaviour.
//!
//! The crate owns the claim model, the protection query engine and the command
//! surface. It deliberately has no server or world dependency: callers hand it
//! block coordinates and player UUIDs, and it answers ownership, trust and
//! protection questions. `sunrise-vault` is only pulled in behind the `vault`
//! feature for the optional claim-block economy hook.

#![forbid(unsafe_code)]

pub mod claims;
pub mod commands;
pub mod config;
pub mod economy;
pub mod error;
pub mod geom;
pub mod manager;
pub mod protection;
pub mod sdk_plugin;
pub mod store;
pub mod trust;

pub use claims::{Claim, ClaimDimension, ClaimFlags, ClaimId, ClaimOwner};
pub use commands::{CommandContext, CommandOutput, dispatch};
pub use config::{ClaimMode, ClaimSession, ClaimsConfig};
pub use economy::{ClaimEconomy, ClaimPurchase, EconomyClaimBlocks};
pub use error::ClaimError;
pub use geom::{BlockBox, BlockPos, ChunkPos, Facing};
pub use manager::{ClaimBlocks, ClaimOutcome, ClaimsManager, PlayerDirectory};
pub use protection::{DenyReason, ProtectionAction, ProtectionDecision, ProtectionQuery};
pub use sdk_plugin::{ClaimsPlugin, ClaimsService};
pub use store::{ClaimSnapshot, ClaimStore};
pub use trust::TrustLevel;

pub mod prelude {
    pub use crate::claims::{Claim, ClaimDimension, ClaimFlags, ClaimId, ClaimOwner};
    pub use crate::commands::{CommandContext, CommandOutput, dispatch};
    pub use crate::config::{ClaimMode, ClaimSession, ClaimsConfig};
    pub use crate::economy::{ClaimEconomy, ClaimPurchase, EconomyClaimBlocks};
    pub use crate::error::ClaimError;
    pub use crate::geom::{BlockBox, BlockPos, ChunkPos, Facing};
    pub use crate::manager::{ClaimBlocks, ClaimOutcome, ClaimsManager, PlayerDirectory};
    pub use crate::protection::{
        DenyReason, ProtectionAction, ProtectionDecision, ProtectionQuery,
    };
    pub use crate::sdk_plugin::{ClaimsPlugin, ClaimsService};
    pub use crate::store::{ClaimSnapshot, ClaimStore};
    pub use crate::trust::TrustLevel;
}
