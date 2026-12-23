//! DASH-Naive with SIMD fingerprint comparison, a raw-pointer directory with in-place split
//! construction and a pre-allocated segment pool, still with SipHash; the third step from
//! DASH-Naive to DASH-Base (Table 2).

mod allocator;
mod bucket;
mod directory;
mod table;
mod hash;

pub use allocator::{DefaultAllocator, PoolAllocator, TableAllocator};
pub use hash::{DashExtendibleHashMap, SipHashBuilder};

/// Size of one segment, for layout-parity checks between variants.
pub fn segment_size_bytes() -> usize {
    std::mem::size_of::<table::Table<u64, u64>>()
}
