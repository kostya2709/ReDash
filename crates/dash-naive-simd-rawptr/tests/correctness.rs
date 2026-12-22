// M1 (SIMD) correctness: the shared suite, instantiated with M1's constructor.
// Identical suite runs on every milestone — see testsuite/.
use dash_naive_simd_rawptr::DashExtendibleHashMap;

// M0 has no pool, so the capacity hint is ignored.
fn mk(_cap: usize) -> DashExtendibleHashMap<u64, u64> {
    DashExtendibleHashMap::new()
}

redash_testsuite::dash_correctness_suite!(mk);

// DASH-Base ladder: the stash filter lives in bytes M0..M4 already reserve, so the
// segment keeps the same size on every step.
#[test]
fn segment_size_matches_m4() {
    assert_eq!(dash_naive_simd_rawptr::segment_size_bytes(), 16920, "segment size changed");
}
