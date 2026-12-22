// Milestone M4 (Act 3) — hasher selection: default hasher SipHash -> FoldHash.
// Single change vs M3: the configured BuildHasher is now threaded through split()
// (M0..M3 hardcoded DefaultHasher, only accidentally correct for SipHash), and the
// default becomes FoldHash (the comparison winner). SipHash/AHash/FxHash/RapidHash are
// swappable via with_hasher / with_allocator_and_hasher for the comparison side-table.
mod allocator;
mod bucket;
mod directory;
mod table;
mod hash;

pub use hash::{DashExtendibleHashMap, DefaultHashBuilder, SipHashBuilder};
pub use allocator::{DefaultAllocator, PoolAllocator, TableAllocator};

/// Size of one segment, for layout-parity checks between variants.
pub fn segment_size_bytes() -> usize { std::mem::size_of::<table::Table<u64, u64>>() }
