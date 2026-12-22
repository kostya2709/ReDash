// DASH-Base ladder, step M3b = M2b + M3's single change: segment memory comes from a
// pre-faulted PoolAllocator (contiguous arena, cache-line-aligned slots) instead of
// per-segment Box::into_raw, plus the pooled-split no-zeroing fix (split_in_place takes a
// pristine pool slot and does not write Table::new into it; pool_slots_are_pristine test).
// C++ DASH fidelity (stash filter, split-overflow displacement, unique_check, unset_hash,
// no pattern check, no count writes) is present from M0b on; see m4b_hash.
// Milestone M3 (Act 3 — first optimization beyond C++ core design) — M2 + pool allocator.
// Single change vs M2: segment memory comes from a pre-faulted PoolAllocator (contiguous
// arena, cache-line-aligned slots) instead of per-segment Box::into_raw, eliminating
// page faults during splits. Introduces the TableAllocator owner abstraction so the
// directory's Drop frees pointers only when the allocator does NOT own its memory.
mod allocator;
mod bucket;
mod directory;
mod table;
mod hash;

pub use hash::{DashExtendibleHashMap, SipHashBuilder};
pub use allocator::{DefaultAllocator, PoolAllocator, TableAllocator};

/// Size of one segment, for layout-parity checks between variants.
pub fn segment_size_bytes() -> usize { std::mem::size_of::<table::Table<u64, u64>>() }
