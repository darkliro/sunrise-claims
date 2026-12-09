use std::fmt;

use serde::{Deserialize, Serialize};

/// Trust levels, weakest to strongest. A higher level implies every lower one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum TrustLevel {
    /// Doors, buttons, levers, pressure plates.
    Access,
    /// Access plus containers and animal interaction.
    Container,
    /// Container plus breaking and placing blocks.
    Build,
    /// Build plus granting and revoking trust.
    Permission,
}

impl TrustLevel {
    pub fn rank(self) -> u8 {
        match self {
            Self::Access => 0,
            Self::Container => 1,
            Self::Build => 2,
            Self::Permission => 3,
        }
    }

    pub fn satisfies(self, required: Self) -> bool {
        self.rank() >= required.rank()
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "access" | "a" => Some(Self::Access),
            "container" | "c" => Some(Self::Container),
            "build" | "b" => Some(Self::Build),
            "permission" | "p" | "manage" | "manager" => Some(Self::Permission),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Access => "access",
            Self::Container => "container",
            Self::Build => "build",
            Self::Permission => "permission",
        }
    }
}

impl fmt::Display for TrustLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}
