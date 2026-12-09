use serde::{Deserialize, Serialize};

/// A block coordinate. For a 2D claim only `x` and `z` participate in the
/// footprint; `y` is still carried so callers can report where a click happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BlockPos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl BlockPos {
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }

    pub fn chunk(self) -> ChunkPos {
        ChunkPos::from_block(self)
    }

    pub fn offset(self, dx: i32, dy: i32, dz: i32) -> Self {
        Self::new(self.x + dx, self.y + dy, self.z + dz)
    }
}

/// A column coordinate in the 16x16 chunk grid (no vertical component).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ChunkPos {
    pub x: i32,
    pub z: i32,
}

impl ChunkPos {
    pub const fn new(x: i32, z: i32) -> Self {
        Self { x, z }
    }

    pub fn from_block(pos: BlockPos) -> Self {
        Self::new(pos.x.div_euclid(16), pos.z.div_euclid(16))
    }

    pub fn min_block(self) -> BlockPos {
        BlockPos::new(self.x * 16, i32::MIN, self.z * 16)
    }

    pub fn max_block(self) -> BlockPos {
        BlockPos::new(self.x * 16 + 15, i32::MAX, self.z * 16 + 15)
    }

    pub fn contains_block(self, pos: BlockPos) -> bool {
        Self::from_block(pos) == self
    }
}

/// An inclusive axis-aligned box. `min` is not required to be less than `max`
/// on construction; [`BlockBox::from_corners`] normalises it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockBox {
    pub min: BlockPos,
    pub max: BlockPos,
}

impl BlockBox {
    pub fn new(min: BlockPos, max: BlockPos) -> Self {
        Self { min, max }
    }

    /// Normalise any two corners into an inclusive box.
    pub fn from_corners(a: BlockPos, b: BlockPos) -> Self {
        Self {
            min: BlockPos::new(a.x.min(b.x), a.y.min(b.y), a.z.min(b.z)),
            max: BlockPos::new(a.x.max(b.x), a.y.max(b.y), a.z.max(b.z)),
        }
    }

    /// A box that spans the full vertical world range.
    pub fn full_height(a: BlockPos, b: BlockPos) -> Self {
        let mut corners = Self::from_corners(a, b);
        corners.min.y = i32::MIN;
        corners.max.y = i32::MAX;
        corners
    }

    pub fn single(pos: BlockPos) -> Self {
        Self::new(pos, pos)
    }

    pub fn is_valid(&self) -> bool {
        self.min.x <= self.max.x && self.min.y <= self.max.y && self.min.z <= self.max.z
    }

    pub fn contains(&self, pos: BlockPos) -> bool {
        pos.x >= self.min.x
            && pos.x <= self.max.x
            && pos.y >= self.min.y
            && pos.y <= self.max.y
            && pos.z >= self.min.z
            && pos.z <= self.max.z
    }

    pub fn contains_box(&self, other: &BlockBox) -> bool {
        self.contains(other.min) && self.contains(other.max)
    }

    pub fn intersects(&self, other: &BlockBox) -> bool {
        self.min.x <= other.max.x
            && self.max.x >= other.min.x
            && self.min.y <= other.max.y
            && self.max.y >= other.min.y
            && self.min.z <= other.max.z
            && self.max.z >= other.min.z
    }

    pub fn extend_to_include(&mut self, pos: BlockPos) {
        self.min = BlockPos::new(
            self.min.x.min(pos.x),
            self.min.y.min(pos.y),
            self.min.z.min(pos.z),
        );
        self.max = BlockPos::new(
            self.max.x.max(pos.x),
            self.max.y.max(pos.y),
            self.max.z.max(pos.z),
        );
    }

    /// Number of blocks in the box, saturated to `u64`.
    pub fn volume(&self) -> u64 {
        if !self.is_valid() {
            return 0;
        }
        let dx = (i64::from(self.max.x) - i64::from(self.min.x) + 1) as u64;
        let dy = (i64::from(self.max.y) - i64::from(self.min.y) + 1) as u64;
        let dz = (i64::from(self.max.z) - i64::from(self.min.z) + 1) as u64;
        dx.saturating_mul(dy).saturating_mul(dz)
    }

    /// Footprint area in blocks, ignoring height.
    pub fn area_2d(&self) -> u64 {
        if !self.is_valid() {
            return 0;
        }
        let dx = (i64::from(self.max.x) - i64::from(self.min.x) + 1) as u64;
        let dz = (i64::from(self.max.z) - i64::from(self.min.z) + 1) as u64;
        dx.saturating_mul(dz)
    }

    pub fn chunk_bounds(&self) -> (ChunkPos, ChunkPos) {
        (
            ChunkPos::from_block(self.min),
            ChunkPos::from_block(self.max),
        )
    }

    pub fn chunk_count(&self) -> u64 {
        let (min, max) = self.chunk_bounds();
        let dx = (i64::from(max.x) - i64::from(min.x) + 1) as u64;
        let dz = (i64::from(max.z) - i64::from(min.z) + 1) as u64;
        dx.saturating_mul(dz)
    }

    pub fn for_each_chunk(&self, mut f: impl FnMut(ChunkPos)) {
        let (min, max) = self.chunk_bounds();
        for x in min.x..=max.x {
            for z in min.z..=max.z {
                f(ChunkPos::new(x, z));
            }
        }
    }
}

/// Horizontal look direction used by `/extendclaim`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Facing {
    North,
    South,
    East,
    West,
    Up,
    Down,
}

impl Facing {
    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "north" | "n" => Some(Self::North),
            "south" | "s" => Some(Self::South),
            "east" | "e" => Some(Self::East),
            "west" | "w" => Some(Self::West),
            "up" | "u" => Some(Self::Up),
            "down" | "d" => Some(Self::Down),
            _ => None,
        }
    }
}
