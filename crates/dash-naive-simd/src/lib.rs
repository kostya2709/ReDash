// DASH-Base ladder, step M1b = M0b + M1's single change: SIMD fingerprint comparison
// (SSE2 on x86_64, scalar fallback elsewhere), matching C++ DASH's SSE_CMP8.
// C++ DASH fidelity (stash filter, split-overflow displacement, unique_check, unset_hash,
// no pattern check, no count writes) is present from M0b on; see m0b_hash / m4b_hash.
// Milestone M1 (Act 2 — C++ parity) — M0 + SIMD fingerprint comparison.
// The only change vs M0: the bucket fingerprint scan in get()/remove() uses an SSE2
// 16-way compare (matching C++ DASH's SSE_CMP8) instead of a scalar loop. Everything
// else (Rc<RefCell> directory, SipHash, no pool, rehash-on-split) is unchanged.
// This is a PARITY fix (C++ uses SIMD by default), not a novel optimization.
mod bucket;
mod directory;
mod table;
mod hash;

pub use hash::{DashExtendibleHashMap, SipHashBuilder};

/// Size of one segment, for layout-parity checks between variants.
pub fn segment_size_bytes() -> usize { std::mem::size_of::<table::Table<u64, u64>>() }
