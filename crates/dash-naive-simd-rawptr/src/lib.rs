//! DASH-Naive with SIMD fingerprint comparison and a raw-pointer directory with in-place split
//! construction, the second step from DASH-Naive to DASH-Base (Table 2).

mod bucket;
mod directory;
mod table;
mod hash;

pub use hash::{DashExtendibleHashMap, SipHashBuilder};

/// Size of one segment, for layout-parity checks between variants.
pub fn segment_size_bytes() -> usize {
    std::mem::size_of::<table::Table<u64, u64>>()
}
