// The shared suite with the pool allocator (exercises the arena, segment reuse on split and
// doubling, and the owns_memory() drop path).
use dash_naive_simd_rawptr_pool::{DashExtendibleHashMap, PoolAllocator, SipHashBuilder};

fn mk(cap: usize) -> DashExtendibleHashMap<u64, u64, PoolAllocator<u64, u64>, SipHashBuilder> {
    // About cap/600 segments are needed; oversize a bit. Exhaustion falls back to Box.
    let segments = (cap / 600).max(64) + 128;
    DashExtendibleHashMap::with_pool_allocator(segments)
}

redash_testsuite::dash_correctness_suite!(mk);

// Segment size of this implementation (Table<u64, u64>).
#[test]
fn segment_size_is_expected() {
    assert_eq!(
        dash_naive_simd_rawptr_pool::segment_size_bytes(),
        16920,
        "segment size changed"
    );
}
