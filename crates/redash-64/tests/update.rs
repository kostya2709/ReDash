// update() overwrites existing values only, and updated values survive later splits and
// directory doublings (from DASH-R on, routing bits are re-packed as insert packs them).
use foldhash::fast::FixedState;
use redash_64::{DashExtendibleHashMap, PoolAllocator};
const M: u64 = (1u64 << 47) - 1;
fn sm(x: u64) -> u64 {
    let mut z = x
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(0x243F_6A88_85A3_08D3);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}
fn check(seq: bool) {
    type T = DashExtendibleHashMap<u64, u64, PoolAllocator<u64, u64>, FixedState>;
    let key = |i: u64| if seq { i } else { sm(i) };
    let (n1, n2) = (200_000u64, 600_000u64);
    let mut m =
        T::with_allocator_hasher_and_cap(PoolAllocator::new(8192), FixedState::default(), 64);
    for i in 0..n1 {
        let k = key(i);
        assert!(m.insert(k, k & M));
    }
    let newv = |k: u64| (k ^ 0x5555_5555_5555) & M;
    for i in (0..n1).step_by(3) {
        let k = key(i);
        assert!(m.update(k, newv(k)), "update of present key failed");
    }
    for i in n2..n2 + 50_000 {
        assert!(!m.update(key(i), 1), "update of absent key returned true");
    }
    assert_eq!(m.len(), n1 as usize, "update must not insert");
    for i in n1..n2 {
        let k = key(i);
        assert!(m.insert(k, k & M));
    } // splits + doublings after the updates
    for i in 0..n2 {
        let k = key(i);
        let want = if i < n1 && i % 3 == 0 { newv(k) } else { k & M };
        assert_eq!(m.get(&k), Some(want), "key {i}");
    }
    for i in n2..n2 + 50_000 {
        assert_eq!(m.get(&key(i)), None);
    }
    assert!(!m.insert(key(0), 7), "duplicate insert must be rejected");
    assert_eq!(
        m.get(&key(0)),
        Some(newv(key(0))),
        "rejected duplicate must not change the value"
    );
}
#[test]
fn update_random() {
    check(false);
}
#[test]
fn update_seq() {
    check(true);
}
