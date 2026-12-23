// DASH-Base and ReDASH under the protocol of the Dragonfly comparison (Fig. 16, Section 5.6);
// the C++ side is bench/dragonfly/dashtable_bench.cc, which describes the protocol. Built
// only with the feature `dragonfly` (it links the system's libxxhash); run by
// scripts/run_dragonfly.sh.
//
// Usage: dragonfly_rust IMPL N
//   IMPL = dash_base_xxh3 | redash_xxh3 (XXH3_64bits from libxxhash, as Dashtable)
//        | dash_base | redash (FoldHash, as in every other experiment)
// Output: one CSV line in the format of dashtable_bench:
//   impl,prefault,n,insert_ns,hit_ns,miss_ns,segments,mem_bytes,load_factor
// mem_bytes counts the segments at the pool's slot stride (16,960 B for DASH-Base, 17,984 B
// for ReDASH) and leaves out the directory; load_factor = n / (segments x slots per segment).
// The pool's memory is initialised before timing, like Dashtable's `prefault` arena.

use std::hash::{BuildHasher, Hasher};
use std::time::Instant;

use foldhash::fast::FixedState;

extern "C" {
    fn XXH3_64bits(input: *const std::ffi::c_void, len: usize) -> u64;
}

/// XXH3 through the system's libxxhash, the call Dashtable's policy makes.
#[derive(Clone, Copy, Default)]
struct Xxh3Builder;
struct Xxh3Hasher(u64);

impl Hasher for Xxh3Hasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        self.0 = unsafe { XXH3_64bits(bytes.as_ptr() as _, bytes.len()) };
    }
    #[inline(always)]
    fn write_u64(&mut self, k: u64) {
        self.0 = unsafe { XXH3_64bits(&k as *const u64 as _, 8) };
    }
}

impl BuildHasher for Xxh3Builder {
    type Hasher = Xxh3Hasher;
    fn build_hasher(&self) -> Xxh3Hasher {
        Xxh3Hasher(0)
    }
}

const KEY_SEED: u64 = 0x243F_6A88_85A3_08D3;

fn splitmix64(x: u64) -> u64 {
    let mut z = x.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(KEY_SEED);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn val_of(k: u64) -> u64 {
    k & ((1u64 << 47) - 1)
}

/// Inserted keys, the same keys in the lookup order, and the absent keys.
fn keys(n: u64) -> (Vec<u64>, Vec<u64>, Vec<u64>) {
    let ins: Vec<u64> = (0..n).map(splitmix64).collect();
    let miss: Vec<u64> = (n..2 * n).map(splitmix64).collect();
    let mut hit = ins.clone();
    let mut s = 0xD6E8_FEB8_6659_FD93u64 ^ n;
    for i in (1..hit.len()).rev() {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        hit.swap(i, (s % (i as u64 + 1)) as usize);
    }
    (ins, hit, miss)
}

fn pool_capacity(n: u64) -> usize {
    (n as usize / 450).max(4096) + 8192
}

/// Time insertion, positive and negative lookups of one table, check it, print the CSV line.
macro_rules! bench {
    ($name:expr, $krate:ident, $hasher:expr, $n:expr, $stride:expr, $slots:expr) => {{
        type M<S> = $krate::DashExtendibleHashMap<u64, u64, $krate::PoolAllocator<u64, u64>, S>;
        let n: u64 = $n;
        let (ins, hit, miss) = keys(n);
        let mut m: M<_> = M::with_allocator_hasher_and_cap(
            $krate::PoolAllocator::new(pool_capacity(n)),
            $hasher,
            64,
        );
        let t = Instant::now();
        for &k in &ins {
            m.insert(k, val_of(k));
        }
        let insert_ns = t.elapsed().as_nanos() as f64 / n as f64;
        let mut found = 0u64;
        let t = Instant::now();
        for &k in &hit {
            found += m.get(&k).is_some() as u64;
        }
        let hit_ns = t.elapsed().as_nanos() as f64 / n as f64;
        let t = Instant::now();
        for &k in &miss {
            found += m.get(&k).is_some() as u64;
        }
        let miss_ns = t.elapsed().as_nanos() as f64 / n as f64;
        assert_eq!(found, n);
        for &k in &hit {
            assert_eq!(m.get(&k), Some(val_of(k)), "wrong value for key {k:#x}");
        }
        for &k in &miss {
            assert_eq!(m.get(&k), None, "absent key {k:#x} found");
        }
        let segments = m.bucket_count() / 66;
        println!(
            "{},prefault,{n},{insert_ns:.3},{hit_ns:.3},{miss_ns:.3},{segments},{},{:.4}",
            $name,
            segments * $stride,
            n as f64 / (segments as f64 * 66.0 * $slots as f64)
        );
    }};
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 {
        eprintln!("usage: dragonfly_rust <dash_base_xxh3|redash_xxh3|dash_base|redash> <n>");
        std::process::exit(2);
    }
    let n: u64 = args[2].parse().expect("n");
    match args[1].as_str() {
        "dash_base_xxh3" => bench!(
            "dash_base_xxh3",
            dash_base,
            Xxh3Builder,
            n,
            dash_base::segment_size_bytes().next_multiple_of(64),
            14
        ),
        "redash_xxh3" => bench!(
            "redash_xxh3",
            redash,
            Xxh3Builder,
            n,
            redash::segment_size_bytes().next_multiple_of(64),
            16
        ),
        "dash_base" => bench!(
            "dash_base",
            dash_base,
            FixedState::default(),
            n,
            dash_base::segment_size_bytes().next_multiple_of(64),
            14
        ),
        "redash" => bench!(
            "redash",
            redash,
            FixedState::default(),
            n,
            redash::segment_size_bytes().next_multiple_of(64),
            16
        ),
        other => {
            eprintln!("unknown implementation {other}");
            std::process::exit(2);
        }
    }
}
