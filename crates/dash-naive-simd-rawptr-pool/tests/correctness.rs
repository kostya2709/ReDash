// M3 correctness: the shared suite via the POOL allocator (exercises the pre-faulted
// arena, segment reuse on split/doubling, and the owns_memory() Drop path).
use dash_naive_simd_rawptr_pool::{DashExtendibleHashMap, PoolAllocator, SipHashBuilder};

fn mk(cap: usize) -> DashExtendibleHashMap<u64, u64, PoolAllocator<u64, u64>, SipHashBuilder> {
    // ~cap/600 segments needed; oversize a bit. Exhaustion falls back to Box (correct).
    let segments = (cap / 600).max(64) + 128;
    DashExtendibleHashMap::with_pool_allocator(segments)
}

redash_testsuite::dash_correctness_suite!(mk);

// DASH-Base ladder: the stash filter lives in bytes M0..M4 already reserve, so the
// segment keeps the same size on every step.
#[test]
fn segment_size_matches_m4() {
    assert_eq!(dash_naive_simd_rawptr_pool::segment_size_bytes(), 16920, "segment size changed");
}
