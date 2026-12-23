//! Full 64-bit values (all ones, high bits only, random) through inserts, displacements, stash
//! re-homing at splits, updates, removals and reinsertion, checked against
//! `std::collections::HashMap` with `debug_validate` at every stage, including splits past the
//! depths ReDASH covers with cached routing bits.
use foldhash::fast::FixedState;
use redash_64::{DashExtendibleHashMap, PoolAllocator, SipHashBuilder};
use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};

fn sm(x: u64) -> u64 {
    let mut z = x
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(0x243F_6A88_85A3_08D3);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}
/// Values that do not fit in 48 bits: every one has bits above bit 47 set.
fn val(k: u64, round: u64) -> u64 {
    match k % 4 {
        0 => u64::MAX,
        1 => 0xFFFF_0000_0000_0001,
        2 => sm(k ^ round) | (1 << 63),
        _ => !k,
    }
}

fn check<A, S>(
    m: &DashExtendibleHashMap<u64, u64, A, S>,
    model: &HashMap<u64, u64>,
    absent: impl Iterator<Item = u64>,
    what: &str,
) where
    A: redash_64::TableAllocator<u64, u64>,
    S: BuildHasher,
{
    m.debug_validate().unwrap_or_else(|e| panic!("{what}: {e}"));
    assert_eq!(m.len(), model.len(), "{what}: len");
    for (&k, &v) in model {
        assert_eq!(m.get(&k), Some(v), "{what}: key {k:#x}");
    }
    for k in absent {
        if !model.contains_key(&k) {
            assert_eq!(m.get(&k), None, "{what}: phantom {k:#x}");
        }
    }
}

/// Returns the final global depth.
fn run<A, S>(
    mut m: DashExtendibleHashMap<u64, u64, A, S>,
    n: u64,
    key: impl Fn(u64) -> u64,
) -> usize
where
    A: redash_64::TableAllocator<u64, u64>,
    S: BuildHasher,
{
    let mut model = HashMap::new();
    for i in 0..n {
        let k = key(i);
        assert!(m.insert(k, val(k, 0)));
        model.insert(k, val(k, 0));
        if i % 65_536 == 0 {
            m.debug_validate().expect("during inserts");
        }
    }
    check(&m, &model, (n..n + 50_000).map(&key), "after inserts");
    let segments = m.segment_count();

    for i in (0..n).step_by(3) {
        let k = key(i);
        assert!(m.update(k, val(k, 1)));
        model.insert(k, val(k, 1));
    }
    assert!(!m.update(key(n), 1), "update of an absent key");
    assert!(!m.insert(key(0), 7), "duplicate insert must be rejected");
    check(&m, &model, std::iter::empty(), "after updates");

    for i in (0..n).step_by(2) {
        let k = key(i);
        assert!(m.remove(&k));
        model.remove(&k);
    }
    check(
        &m,
        &model,
        (0..n).step_by(2).map(&key),
        "after removing half",
    );

    // Reinsert the removed keys with new values, then grow further: more splits after updates
    // and removals, which move updated and reinserted records.
    for i in (0..n).step_by(2).chain(n..2 * n) {
        let k = key(i);
        assert!(m.insert(k, val(k, 2)));
        model.insert(k, val(k, 2));
    }
    assert!(m.segment_count() > segments, "no splits after the updates");
    check(
        &m,
        &model,
        (2 * n..2 * n + 50_000).map(&key),
        "after reinsertion and growth",
    );
    m.global_depth()
}

fn pool(n: u64) -> PoolAllocator<u64, u64> {
    PoolAllocator::new((n as usize / 300).max(4096))
}

#[test]
fn full_values_random_keys_cap64() {
    let n = 1_000_000;
    run(
        DashExtendibleHashMap::with_allocator_hasher_and_cap(
            pool(2 * n),
            FixedState::default(),
            64,
        ),
        n,
        sm,
    );
}

#[test]
fn full_values_seq_keys_cap64() {
    let n = 1_000_000;
    run(
        DashExtendibleHashMap::with_allocator_hasher_and_cap(
            pool(2 * n),
            FixedState::default(),
            64,
        ),
        n,
        |i| i,
    );
}

#[test]
fn full_values_siphash_initial_depth_1() {
    let n = 300_000;
    run(
        DashExtendibleHashMap::with_allocator_and_hasher(pool(2 * n), SipHashBuilder::default()),
        n,
        sm,
    );
}

/// FoldHash with the top 9 bits cleared: the first splits move nothing, and the map reaches
/// local depths past initial_depth + 16 (the range ReDASH covers with cached routing bits).
#[derive(Default)]
struct Top9Zero(FixedState);
struct Top9ZeroHasher(<FixedState as BuildHasher>::Hasher);
impl Hasher for Top9ZeroHasher {
    fn write(&mut self, b: &[u8]) {
        self.0.write(b)
    }
    fn write_u64(&mut self, x: u64) {
        self.0.write_u64(x)
    }
    fn finish(&self) -> u64 {
        self.0.finish() >> 9
    }
}
impl BuildHasher for Top9Zero {
    type Hasher = Top9ZeroHasher;
    fn build_hasher(&self) -> Top9ZeroHasher {
        Top9ZeroHasher(self.0.build_hasher())
    }
}

#[test]
fn full_values_past_the_cached_bits() {
    let n = 600_000;
    let depth = run(
        DashExtendibleHashMap::with_allocator_and_hasher(pool(2 * n), Top9Zero::default()),
        n,
        sm,
    );
    assert!(
        depth > 1 + 16,
        "depth {depth} does not pass the cached bits"
    );
}
