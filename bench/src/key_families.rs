// Structured-key suite (Section 5.5): does a hash function spread structured integer keys
// evenly over DASH-Base's and ReDASH's segments and buckets?
//
// For every key family, table size and (implementation, hash function) pair, one table is
// built by inserting keys 0..N of the family; the program then records the table's structure,
// which is deterministic: the number of segments and splits, the load factor, the bucket fill
// (share of empty and of full regular buckets, largest fill) and pool exhaustion, and it checks
// that every key returns its value. A hash function that distributes a family badly shows up
// as more splits and a lower load factor than the uniform control (`random`), or as a failed
// insertion: when a key's segment still has no room after 10 consecutive splits, insert
// panics, and the row is recorded with status FAILED_PANIC.
//
// Key families (i = 0..N):
//   seq        i
//   shift      i << 16                         (low 16 bits always zero)
//   stride     i * 1,000,003
//   composite  ((i mod 2^20) << 32) | (i >> 20) (keys differ mainly in their upper bits)
//   aligned    i * 64
//   random     SplitMix64 of i (uniform control)
// Implementations and hash functions: DASH-Base with FoldHash, SipHash, MurmurHash (C++ DASH's),
// AHash and FxHash; ReDASH with FoldHash, SipHash and MurmurHash. Configuration as in the chain
// benchmark: a pool of max(N/450, 4096) + 8192 segments, 64 initial segments.
//
// Usage: key_families [N ...]       (default 1000000 10000000)
// Output (stdout): CSV, one row per (family, implementation, hash function, N). The insertion
// time column (insert_ns_info) is informational only; the run does not pin or repeat.

mod hashers;

use hashers::{ahash_fixed, CppMurmurBuilder};

const VAL_MASK: u64 = (1u64 << 47) - 1;
const FAMILIES: [&str; 6] = ["seq", "shift", "stride", "composite", "aligned", "random"];

fn key_of(family: &str, i: u64) -> u64 {
    match family {
        "seq" => i,
        "shift" => i << 16,
        "stride" => i.wrapping_mul(1_000_003),
        "composite" => ((i & 0xF_FFFF) << 32) | (i >> 20),
        "aligned" => i.wrapping_mul(64),
        "random" => {
            let mut z = i.wrapping_add(0x9E37_79B9_7F4A_7C15);
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }
        _ => panic!("unknown key family {family}"),
    }
}

/// Build one table and print its CSV row. `$slots` is the number of slots per bucket.
macro_rules! cell {
    ($krate:ident, $H:ty, $make_hasher:expr, $name:expr, $hasher:expr, $slots:expr, $family:expr, $n:expr) => {{
        let family: &str = $family;
        let n: u64 = $n;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            type M = $krate::DashExtendibleHashMap<u64, u64, $krate::PoolAllocator<u64, u64>, $H>;
            let pool = (n as usize / 450).max(4096) + 8192;
            let mut m =
                M::with_allocator_hasher_and_cap($krate::PoolAllocator::new(pool), $make_hasher, 64);
            let t = std::time::Instant::now();
            for i in 0..n {
                let k = key_of(family, i);
                m.insert(k, k & VAL_MASK);
            }
            let insert_ns = t.elapsed().as_nanos() as f64 / n as f64;
            let wrong = (0..n)
                .filter(|&i| {
                    let k = key_of(family, i);
                    m.get(&k) != Some(k & VAL_MASK)
                })
                .count();
            let segments = m.segment_count() as u64;
            let hist = m.dash_map_fill_histogram();
            let buckets: u64 = hist.iter().sum();
            let max_fill = hist.iter().rposition(|&c| c > 0).unwrap_or(0);
            let full = hist.get($slots).copied().unwrap_or(0);
            let load_factor = n as f64 / (segments as f64 * 66.0 * $slots as f64);
            // Segments beyond the pool's capacity were allocated on the heap.
            let exhausted = (segments as usize).saturating_sub(pool);
            if wrong > 0 || exhausted > 0 {
                eprintln!(
                    "!! {} {} {family} n={n}: wrong values {wrong}, pool exhausted {exhausted}",
                    $name, $hasher
                );
            }
            println!(
                "{family},{},{},{n},{segments},{},{load_factor:.4},{:.2},{:.2},{max_fill},{exhausted},{wrong},{insert_ns:.1},ok",
                $name,
                $hasher,
                segments - 64,
                100.0 * hist[0] as f64 / buckets as f64,
                100.0 * full as f64 / buckets as f64,
            );
        }));
        if result.is_err() {
            println!("{family},{},{},{n},,,,,,,,,,FAILED_PANIC", $name, $hasher);
        }
    }};
}

fn main() {
    let args: Vec<u64> = std::env::args()
        .skip(1)
        .filter_map(|s| s.parse().ok())
        .collect();
    let sizes = if args.is_empty() {
        vec![1_000_000, 10_000_000]
    } else {
        args
    };
    println!("family,arm,hasher,n,segments,splits,load_factor,empty_pct,full_pct,maxfill,pool_exhausted,wrong_values,insert_ns_info,status");
    type Fold = foldhash::fast::FixedState;
    type Fx = rustc_hash::FxBuildHasher;
    for &n in &sizes {
        for family in FAMILIES {
            cell!(
                dash_base,
                Fold,
                Fold::default(),
                "dash_base",
                "fold",
                14,
                family,
                n
            );
            cell!(
                dash_base,
                dash_base::SipHashBuilder,
                Default::default(),
                "dash_base",
                "sip",
                14,
                family,
                n
            );
            cell!(
                dash_base,
                CppMurmurBuilder,
                CppMurmurBuilder,
                "dash_base",
                "murmur",
                14,
                family,
                n
            );
            cell!(
                dash_base,
                ahash::RandomState,
                ahash_fixed(),
                "dash_base",
                "ahash",
                14,
                family,
                n
            );
            cell!(
                dash_base,
                Fx,
                Fx::default(),
                "dash_base",
                "fx",
                14,
                family,
                n
            );
            cell!(
                redash,
                Fold,
                Fold::default(),
                "redash",
                "fold",
                16,
                family,
                n
            );
            cell!(
                redash,
                redash::SipHashBuilder,
                Default::default(),
                "redash",
                "sip",
                16,
                family,
                n
            );
            cell!(
                redash,
                CppMurmurBuilder,
                CppMurmurBuilder,
                "redash",
                "murmur",
                16,
                family,
                n
            );
        }
    }
}
