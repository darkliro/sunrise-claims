use std::fmt;

use crate::claims::ClaimId;

/// Every fallible operation in the crate reports one of these.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimError {
    InvalidBounds,
    TooSmall { minimum: u64, actual: u64 },
    TooLarge { maximum: u64, actual: u64 },
    Overlap { existing: ClaimId },
    ParentMissing { parent: ClaimId },
    NotContained { parent: ClaimId },
    SubclaimNotSmaller { parent: ClaimId },
    NotFound { claim: ClaimId },
    DuplicateId { claim: ClaimId },
    NoClaimHere,
    NotOwner,
    NotTrusted,
    InsufficientClaimBlocks { required: u64, available: u64 },
    InsufficientOwnedBlocks { requested: u64, owned: u64 },
    CannotTrustSelf,
    CannotTrustOwner,
    CannotShrink,
    SubdivideWithoutParent,
    InvalidAmount,
    EconomyUnavailable,
    EconomyRejected,
}

impl fmt::Display for ClaimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidBounds => write!(f, "the claim corners are invalid"),
            Self::TooSmall { minimum, actual } => {
                write!(
                    f,
                    "claim is too small: {actual} blocks, minimum is {minimum}"
                )
            }
            Self::TooLarge { maximum, actual } => {
                write!(
                    f,
                    "claim is too large: {actual} blocks, maximum is {maximum}"
                )
            }
            Self::Overlap { existing } => {
                write!(f, "this area overlaps existing claim #{existing}")
            }
            Self::ParentMissing { parent } => {
                write!(f, "parent claim #{parent} does not exist")
            }
            Self::NotContained { parent } => {
                write!(
                    f,
                    "a subclaim must sit entirely inside parent claim #{parent}"
                )
            }
            Self::SubclaimNotSmaller { parent } => {
                write!(f, "a subclaim must be smaller than parent claim #{parent}")
            }
            Self::NotFound { claim } => write!(f, "claim #{claim} does not exist"),
            Self::DuplicateId { claim } => write!(f, "claim #{claim} already exists"),
            Self::NoClaimHere => write!(f, "there is no claim here"),
            Self::NotOwner => write!(f, "you do not own this claim"),
            Self::NotTrusted => write!(f, "you are not trusted here"),
            Self::InsufficientClaimBlocks {
                required,
                available,
            } => write!(
                f,
                "not enough claim blocks: need {required}, have {available}"
            ),
            Self::InsufficientOwnedBlocks { requested, owned } => write!(
                f,
                "you cannot remove {requested} claim blocks, you only have {owned}"
            ),
            Self::CannotTrustSelf => write!(f, "you cannot trust yourself"),
            Self::CannotTrustOwner => write!(f, "you cannot change the owner's trust"),
            Self::CannotShrink => write!(f, "claims can only be extended, never shrunk"),
            Self::SubdivideWithoutParent => {
                write!(f, "subdivision needs an existing claim here")
            }
            Self::InvalidAmount => write!(f, "the amount must be greater than zero"),
            Self::EconomyUnavailable => write!(f, "no economy is configured"),
            Self::EconomyRejected => write!(f, "the economy declined the transaction"),
        }
    }
}

impl std::error::Error for ClaimError {}
