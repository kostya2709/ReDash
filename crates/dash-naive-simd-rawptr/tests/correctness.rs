// The shared suite (see testsuite/).
use dash_naive_simd_rawptr::DashExtendibleHashMap;

// No pool, so the capacity hint is ignored.
fn mk(_cap: usize) -> DashExtendibleHashMap<u64, u64> {
    DashExtendibleHashMap::new()
}

redash_testsuite::dash_correctness_suite!(mk);

// Segment size of this implementation (Table<u64, u64>).
#[test]
fn segment_size_is_expected() {
    assert_eq!(
        dash_naive_simd_rawptr::segment_size_bytes(),
        16920,
        "segment size changed"
    );
}
