// M4 correctness: shared suite under BOTH hashers, validating the threaded-hasher split
// is correct for FoldHash (new default) and SipHash. Uses the pool allocator.
use redash::{DashExtendibleHashMap, PoolAllocator, DefaultHashBuilder, SipHashBuilder, TableAllocator};

mod foldhash_default {
    use super::*;
    fn mk(cap: usize) -> DashExtendibleHashMap<u64, u64, PoolAllocator<u64, u64>, DefaultHashBuilder> {
        let segs = (cap / 600).max(64) + 128;
        DashExtendibleHashMap::with_pool_allocator(segs) // FoldHash
    }
    redash_testsuite::dash_correctness_suite!(mk);
}
mod siphash {
    use super::*;
    fn mk(cap: usize) -> DashExtendibleHashMap<u64, u64, PoolAllocator<u64, u64>, SipHashBuilder> {
        let segs = (cap / 600).max(64) + 128;
        DashExtendibleHashMap::with_allocator_and_hasher(PoolAllocator::new(segs), SipHashBuilder::default())
    }
    redash_testsuite::dash_correctness_suite!(mk);
}

// M4SF must keep M4's exact segment size: the overflow filter lives in bytes M4 reserves.
#[test]
fn segment_size_matches_m4() {
    // redash_sb64: u64 stash_home -> 17,984 B (redash_sb: 17,976 B); the pool stride stays 17,984 B.
    assert_eq!(redash::segment_size_bytes(), 17984, "segment size changed");
}
