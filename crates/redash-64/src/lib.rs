//! ReDASH-64: ReDASH with full 64-bit values and no cached routing bits: every split rehashes
//! the keys of the segment. The segment layout and memory use are those of ReDASH; the only
//! difference is that `u64` implements `RoutingValue` with the trait's no-op defaults.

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

/// Trait for values that can store hash routing bits in their upper bits.
/// Enables the split optimization: at insert time, store routing bits from the hash;
/// during split, read them to decide stay/migrate without rehashing.
///
/// The default implementation is a no-op (no bits stored, always falls back to rehash);
/// `u64` uses it too (below).
pub trait RoutingValue: Copy + Default {
    /// Pack routing bits from `key_hash` into the value's upper bits. Called at insert time.
    fn pack_routing(self, _key_hash: u64, _initial_depth: usize) -> Self {
        self
    }
    /// Return the original value with routing bits cleared. Called at get time.
    fn unpack_routing(self) -> Self {
        self
    }
    /// Whether this entry migrates when a segment at `old_depth` splits to `old_depth+1`.
    /// `Some(true)`=migrate, `Some(false)`=stay, `None` if the depth is beyond the stored bits (the caller rehashes).
    fn should_migrate(&self, _old_depth: usize, _initial_depth: usize) -> Option<bool> {
        None
    }
}

/// `u64` caches no routing bits: values keep all 64 bits, and every split rehashes each record
/// (the trait's defaults: packing and unpacking are identities, `should_migrate` is `None`, which
/// the split answers by rehashing).
impl RoutingValue for u64 {}

#[cfg(test)]
mod routing_tests {
    use super::*;

    #[test]
    fn u64_caches_nothing() {
        for &v in &[0u64, 1, u64::MAX, 0xFFFF_0000_0000_0001] {
            assert_eq!(v.pack_routing(0xDEAD_BEEF_CAFE_1234, 1).unpack_routing(), v);
            for d in 0..64 {
                assert_eq!(v.should_migrate(d, 1), None);
            }
        }
    }
}
