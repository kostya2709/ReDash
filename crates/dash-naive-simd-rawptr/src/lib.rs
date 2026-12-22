// DASH-Base ladder, step M2b = M1b + M2's single change: raw `*mut Table` directory
// (no Rc/RefCell) and the in-place split construction that comes with it (bundled, as in M2).
// C++ DASH fidelity (stash filter, split-overflow displacement, unique_check, unset_hash,
// no pattern check, no count writes) is present from M0b on; see m4b_hash / m0b_hash.
// Milestone M2 (Act 2 — C++ parity CHECKPOINT) — M1 + raw-pointer/UnsafeCell directory.
// Single change vs M1: the directory now holds raw `*mut Table` (C++ `Table*`) instead
// of Rc<RefCell<Table>> — no refcount, no borrow check, interior mutability via raw
// pointers (single-threaded), Box-allocated, freed on Drop. After this milestone the
// core design matches C++ DASH (except hasher + allocator).
mod bucket;
mod directory;
mod table;
mod hash;

pub use hash::{DashExtendibleHashMap, SipHashBuilder};

/// Size of one segment, for layout-parity checks between variants.
pub fn segment_size_bytes() -> usize { std::mem::size_of::<table::Table<u64, u64>>() }
