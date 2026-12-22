// DASH-Base ladder, step M0b (DASH-Naive) = M0 + C++ DASH's behaviour, ported from m4b_hash:
// the overflow-fingerprint stash filter (set/unset_indicator; filtered lookup, dup check and
// delete), split-overflow displacement (split_overflow), C++ unique_check as the insert dup
// check, unset_hash at the displacement sites, no segment pattern check on get/insert and no
// dup re-lookup in insert, no per-insert count writes (len computed). Everything else is M0's
// straightforward implementation: scalar fingerprints, Rc/RefCell directory, by-value split,
// heap allocation, SipHash. Its table is bit-identical to C++ DASH under the C++ hash.
// Milestone M0 — clean, bug-free, C++-faithful baseline DASH.
// Rc<RefCell> directory, SipHash, no pool, scalar fingerprint, no routing bits,
// rehash-on-split, inline uniqueness check (matches C++ DASH `unique_check`).
// This is the unoptimised-but-correct starting point of the ablation ladder.
mod bucket;
mod directory;
mod table;
mod hash;

pub use hash::{DashExtendibleHashMap, SipHashBuilder};

/// Size of one segment, for layout-parity checks between variants.
pub fn segment_size_bytes() -> usize { std::mem::size_of::<table::Table<u64, u64>>() }
