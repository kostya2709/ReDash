//! DASH-Naive: a straightforward Rust implementation of DASH for DRAM, without persistence
//! operations, with C++ DASH's placement, displacement and stash-fingerprint filter. It uses
//! scalar fingerprint comparison, a reference-counted directory, heap-allocated segments and
//! SipHash.

mod bucket;
mod directory;
mod table;
mod hash;

pub use hash::{DashExtendibleHashMap, SipHashBuilder};

/// Size of one segment, for layout-parity checks between variants.
pub fn segment_size_bytes() -> usize {
    std::mem::size_of::<table::Table<u64, u64>>()
}
