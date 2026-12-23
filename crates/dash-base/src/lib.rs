//! DASH-Base: DASH-Naive with SIMD fingerprint comparison and a raw-pointer directory with
//! in-place split construction, as in C++ DASH; a pre-allocated segment pool; FoldHash instead
//! of SipHash. It builds the same table as the original C++ DASH under the same hash function.

mod allocator;
mod bucket;
mod directory;
mod table;
mod hash;

#[cfg(any(feature = "thp", feature = "pagetest"))]
pub use allocator::ArenaOptions;
pub use allocator::{DefaultAllocator, PoolAllocator, TableAllocator};
pub use hash::{DashExtendibleHashMap, DefaultHashBuilder, SipHashBuilder};
#[cfg(feature = "pagetest")]
pub use hash::{RecordKind, RecordLocation};

/// Size of one segment, for layout-parity checks between variants.
pub fn segment_size_bytes() -> usize {
    std::mem::size_of::<table::Table<u64, u64>>()
}
