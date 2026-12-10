use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::claims::{Claim, ClaimDimension, ClaimId, ClaimOwner};
use crate::error::ClaimError;
use crate::geom::{BlockBox, BlockPos, ChunkPos};
use crate::trust::TrustLevel;

/// Serializable form of a [`ClaimStore`]. The chunk index is rebuilt on load.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimSnapshot {
    pub next_id: u64,
    pub claims: Vec<Claim>,
}

/// In-memory claim index. The chunk index keeps point and box lookups from
/// scanning every claim while the authoritative data stays in one ordered map.
#[derive(Debug, Default)]
pub struct ClaimStore {
    claims: BTreeMap<ClaimId, Claim>,
    chunk_index: HashMap<ChunkPos, BTreeSet<ClaimId>>,
    next_id: u64,
}

impl ClaimStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn allocate_id(&mut self) -> ClaimId {
        self.next_id = self.next_id.saturating_add(1);
        ClaimId(self.next_id)
    }

    pub fn len(&self) -> usize {
        self.claims.len()
    }

    pub fn is_empty(&self) -> bool {
        self.claims.is_empty()
    }

    pub fn get(&self, id: ClaimId) -> Option<&Claim> {
        self.claims.get(&id)
    }

    pub(crate) fn get_mut(&mut self, id: ClaimId) -> Option<&mut Claim> {
        self.claims.get_mut(&id)
    }

    pub fn claims(&self) -> impl Iterator<Item = &Claim> {
        self.claims.values()
    }

    pub fn claims_owned_by(&self, owner: ClaimOwner) -> Vec<&Claim> {
        self.claims
            .values()
            .filter(|claim| claim.owner == owner)
            .collect()
    }

    pub fn children(&self, id: ClaimId) -> Vec<&Claim> {
        self.claims
            .values()
            .filter(|claim| claim.parent == Some(id))
            .collect()
    }

    pub fn insert(&mut self, claim: Claim) -> Result<ClaimId, ClaimError> {
        if self.claims.contains_key(&claim.id) {
            return Err(ClaimError::DuplicateId { claim: claim.id });
        }
        self.validate(&claim, None)?;
        let id = claim.id;
        self.index(&claim);
        self.claims.insert(id, claim);
        Ok(id)
    }

    /// Resize an existing claim. Only growth is allowed so subclaims can never
    /// be orphaned by a shrinking parent.
    pub fn resize(&mut self, id: ClaimId, bounds: BlockBox) -> Result<Claim, ClaimError> {
        let existing = self
            .claims
            .get(&id)
            .cloned()
            .ok_or(ClaimError::NotFound { claim: id })?;
        if !bounds.contains_box(&existing.bounds) {
            return Err(ClaimError::CannotShrink);
        }
        let mut resized = existing.clone();
        resized.bounds = bounds;
        self.validate(&resized, Some(id))?;
        self.unindex(&existing);
        self.index(&resized);
        self.claims.insert(id, resized.clone());
        Ok(resized)
    }

    /// Remove a claim and every subclaim nested under it.
    pub fn remove(&mut self, id: ClaimId) -> Result<Vec<Claim>, ClaimError> {
        if !self.claims.contains_key(&id) {
            return Err(ClaimError::NotFound { claim: id });
        }
        let doomed: Vec<ClaimId> = self
            .claims
            .values()
            .filter(|claim| claim.id == id || self.chain_contains(claim.parent, id))
            .map(|claim| claim.id)
            .collect();
        let mut removed = Vec::with_capacity(doomed.len());
        for claim_id in doomed {
            if let Some(claim) = self.claims.remove(&claim_id) {
                self.unindex(&claim);
                removed.push(claim);
            }
        }
        Ok(removed)
    }

    /// The deepest claim containing `pos`, so a subclaim always wins over its
    /// parent even though both contain the point.
    pub fn claim_at(&self, pos: BlockPos) -> Option<&Claim> {
        let candidates = self.chunk_index.get(&pos.chunk())?;
        let mut best: Option<&Claim> = None;
        for id in candidates {
            let Some(claim) = self.claims.get(id) else {
                continue;
            };
            if !claim.bounds.contains(pos) {
                continue;
            }
            match best {
                None => best = Some(claim),
                Some(current) => {
                    let claim_depth = self.depth(claim.parent);
                    let current_depth = self.depth(current.parent);
                    let better_depth = claim_depth > current_depth;
                    let smaller = claim.bounds.volume() < current.bounds.volume();
                    if better_depth || (claim_depth == current_depth && smaller) {
                        best = Some(claim);
                    }
                }
            }
        }
        best
    }

    /// Highest trust a player holds on a claim, inherited from parent claims.
    pub fn effective_trust(&self, claim: &Claim, player: Uuid) -> Option<TrustLevel> {
        let mut current = Some(claim);
        while let Some(claim) = current {
            if let Some(level) = claim.trust_level(player) {
                return Some(level);
            }
            current = claim.parent.and_then(|parent| self.claims.get(&parent));
        }
        None
    }

    /// True when `needle` is `start` or one of its ancestors.
    pub fn chain_contains(&self, start: Option<ClaimId>, needle: ClaimId) -> bool {
        let mut current = start;
        let mut guard = 0usize;
        while let Some(id) = current {
            if id == needle {
                return true;
            }
            guard += 1;
            if guard > self.claims.len() {
                return false;
            }
            current = self.claims.get(&id).and_then(|claim| claim.parent);
        }
        false
    }

    fn depth(&self, start: Option<ClaimId>) -> usize {
        let mut depth = 0usize;
        let mut current = start;
        while let Some(id) = current {
            depth += 1;
            if depth > self.claims.len() {
                break;
            }
            current = self.claims.get(&id).and_then(|claim| claim.parent);
        }
        depth
    }

    fn validate(&self, claim: &Claim, ignore: Option<ClaimId>) -> Result<(), ClaimError> {
        if !claim.bounds.is_valid() {
            return Err(ClaimError::InvalidBounds);
        }
        if let Some(parent_id) = claim.parent {
            let parent = self
                .claims
                .get(&parent_id)
                .ok_or(ClaimError::ParentMissing { parent: parent_id })?;
            if !parent.bounds.contains_box(&claim.bounds) {
                return Err(ClaimError::NotContained { parent: parent_id });
            }
            if claim.block_count() >= parent.block_count() {
                return Err(ClaimError::SubclaimNotSmaller { parent: parent_id });
            }
        }
        for candidate in self.candidate_ids(&claim.bounds) {
            if Some(candidate) == ignore {
                continue;
            }
            let Some(existing) = self.claims.get(&candidate) else {
                continue;
            };
            if self.chain_contains(claim.parent, candidate) {
                continue;
            }
            if let Some(ignore_id) = ignore
                && (candidate == ignore_id || self.chain_contains(existing.parent, ignore_id))
            {
                continue;
            }
            if existing.bounds.intersects(&claim.bounds) {
                return Err(ClaimError::Overlap {
                    existing: candidate,
                });
            }
        }
        Ok(())
    }

    fn candidate_ids(&self, bounds: &BlockBox) -> BTreeSet<ClaimId> {
        let mut ids = BTreeSet::new();
        bounds.for_each_chunk(|chunk| {
            if let Some(found) = self.chunk_index.get(&chunk) {
                ids.extend(found.iter().copied());
            }
        });
        ids
    }

    fn index(&mut self, claim: &Claim) {
        claim.bounds.for_each_chunk(|chunk| {
            self.chunk_index.entry(chunk).or_default().insert(claim.id);
        });
    }

    fn unindex(&mut self, claim: &Claim) {
        claim.bounds.for_each_chunk(|chunk| {
            if let Some(ids) = self.chunk_index.get_mut(&chunk) {
                ids.remove(&claim.id);
                if ids.is_empty() {
                    self.chunk_index.remove(&chunk);
                }
            }
        });
    }

    /// Serializable snapshot that preserves the id allocator.
    pub fn snapshot(&self) -> ClaimSnapshot {
        ClaimSnapshot {
            next_id: self.next_id,
            claims: self.claims.values().cloned().collect(),
        }
    }

    /// Rebuild the store and index from a snapshot. Claims are re-validated in
    /// id order, which keeps parents ahead of their subclaims.
    pub fn from_snapshot(snapshot: ClaimSnapshot) -> Result<Self, ClaimError> {
        let mut store = Self {
            claims: BTreeMap::new(),
            chunk_index: HashMap::new(),
            next_id: snapshot.next_id,
        };
        for claim in snapshot.claims {
            store.insert(claim)?;
        }
        Ok(store)
    }

    /// Convenience constructor used by tests and embedders that already hold a
    /// dimension and owner.
    pub fn create(
        &mut self,
        owner: ClaimOwner,
        parent: Option<ClaimId>,
        bounds: BlockBox,
        dimension: ClaimDimension,
        created_at: i64,
    ) -> Result<ClaimId, ClaimError> {
        let id = self.allocate_id();
        let claim = Claim::new(id, owner, parent, bounds, dimension, created_at);
        self.insert(claim)
    }
}
