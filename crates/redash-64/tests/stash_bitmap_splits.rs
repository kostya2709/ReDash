// Repeated splits, removal of everything, reinsertion; full structural validation
// (including the stash-bitmap check under the configured hash) after every phase, and
// every key's value or absence checked. FoldHash and SipHash.
use redash_64::{DashExtendibleHashMap, DefaultHashBuilder, PoolAllocator, SipHashBuilder};
fn sm(i: u64) -> u64 {
    let mut z = i.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}
fn v(k: u64) -> u64 {
    k.wrapping_mul(2654435761) & ((1u64 << 47) - 1)
}
macro_rules! phases {
    ($m:expr, $n:expr, $key:expr) => {{
        let m = &mut $m;
        let n: u64 = $n;
        for i in 0..n {
            assert!(m.insert($key(i), v($key(i))));
            if i % 4096 == 0 {
                m.debug_validate().expect("during inserts / splits");
            }
        }
        m.debug_validate().expect("after inserts");
        for i in 0..n {
            assert_eq!(m.get(&$key(i)), Some(v($key(i))));
            assert_eq!(m.get(&$key(n + i)), None);
        }
        for i in (0..n).step_by(2) {
            assert!(m.remove(&$key(i)));
        }
        m.debug_validate().expect("after removing half");
        for i in 0..n {
            assert_eq!(
                m.get(&$key(i)),
                if i % 2 == 0 { None } else { Some(v($key(i))) }
            );
        }
        for i in (1..n).step_by(2) {
            assert!(m.remove(&$key(i)));
        }
        m.debug_validate().expect("after removing all");
        assert_eq!(m.len(), 0);
        for i in 0..n {
            assert_eq!(m.get(&$key(i)), None);
        }
        for i in 0..n {
            assert!(m.insert($key(i), v($key(i))));
        }
        m.debug_validate().expect("after reinsert");
        for i in 0..n {
            assert_eq!(m.get(&$key(i)), Some(v($key(i))));
        }
    }};
}
#[test]
fn splits_remove_reinsert_foldhash_seq() {
    let mut m = DashExtendibleHashMap::<u64, u64, PoolAllocator<u64, u64>, DefaultHashBuilder>::with_pool_allocator(4096);
    phases!(m, 300_000, |i: u64| i);
}
#[test]
fn splits_remove_reinsert_foldhash_rand() {
    let mut m = DashExtendibleHashMap::<u64, u64, PoolAllocator<u64, u64>, DefaultHashBuilder>::with_pool_allocator(4096);
    phases!(m, 300_000, sm);
}
#[test]
fn splits_remove_reinsert_siphash() {
    let mut m = DashExtendibleHashMap::with_allocator_and_hasher(
        PoolAllocator::<u64, u64>::new(4096),
        SipHashBuilder::default(),
    );
    phases!(m, 200_000, sm);
}
