// The shared suite under both hashers (FoldHash and SipHash), with the pool allocator.
use redash_64::{DashExtendibleHashMap, DefaultHashBuilder, PoolAllocator, SipHashBuilder};

mod foldhash_default {
    use super::*;
    fn mk(
        cap: usize,
    ) -> DashExtendibleHashMap<u64, u64, PoolAllocator<u64, u64>, DefaultHashBuilder> {
        let segs = (cap / 600).max(64) + 128;
        DashExtendibleHashMap::with_pool_allocator(segs) // FoldHash
    }
    redash_testsuite::dash_correctness_suite!(mk);
}
mod siphash {
    use super::*;
    fn mk(cap: usize) -> DashExtendibleHashMap<u64, u64, PoolAllocator<u64, u64>, SipHashBuilder> {
        let segs = (cap / 600).max(64) + 128;
        DashExtendibleHashMap::with_allocator_and_hasher(
            PoolAllocator::new(segs),
            SipHashBuilder::default(),
        )
    }
    redash_testsuite::dash_correctness_suite!(mk);
}

// Segment size of this implementation (Table<u64, u64>).
#[test]
fn segment_size_is_expected() {
    // u64 stash_home: the segment is 17,984 B.
    assert_eq!(
        redash_64::segment_size_bytes(),
        17984,
        "segment size changed"
    );
}
