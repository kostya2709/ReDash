// Chain benchmark: insertion, positive lookup, negative lookup and split time of every
// implementation in the workspace, measured in one process in a shuffled order. It produces
// the main results (Figs. 9-14, Tables 2-3), the hash-function comparison (Figs. 15-16) and
// the fine-grid capacity comparison.
//
// Per implementation and repetition (RUNS repetitions per process, implementations
// interleaved in an order shuffled per repetition; the process is pinned to PIN_CPU):
//
//   Phase 1 - insert keys 0..N_max one by one, reading the wall clock at every size boundary:
//     insert_ns = mean time per insertion in the window (previous size, size], splits included.
//
//   Phase 2 - insert again into a fresh table, timing every insertion with lfence;rdtsc ..
//     rdtscp;lfence and watching the segment count to detect splits:
//     split_p50 = median latency of the insertions that split a segment in the window.
//
//   Phase 3 - grow a third table size by size; at each size N look up all N inserted keys in
//     a shuffled order (find_hit_ns) and N keys that were never inserted (find_miss_ns), then
//     check (untimed) that every inserted key returns exactly its value and no absent key is
//     found.
//
// Keys: KEYS=random (SplitMix64 of the index with a fixed seed) or KEYS=seq (0, 1, 2, ...).
// Values are key & (2^47 - 1): values must fit in 48 bits (see README).
//
// Output (stdout): one CSV row per (implementation, N) with the minimum (_ns), maximum (_max)
// and median (_med) over the repetitions. PERRUN_OUT=path also writes every repetition's
// values; the paper's estimator (median of 21 = 3 processes x 7 repetitions) uses that file.
//
// Run:   KEYS=random RUNS=7 PROCESS=1 PERRUN_OUT=p1.perrun.csv \
//          ./target/release/five_way_bench 100000 300000 1000000 > p1.csv
// Env:   VARIANTS=a,b,c (default: the ten chain implementations), PIN_CPU (default 0),
//        PROCESS (process index; seeds the shuffled order; SWEEP is accepted as an alias),
//        DASH_STRICT_POOL=1 (abort if a segment pool runs out).

mod kpc;

use foldhash::fast::FixedState;
use kpc::Kpc;

// ---------- wall clock ----------

#[cfg(target_os = "linux")]
fn time_ns() -> u128 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    unsafe {
        libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts);
    }
    (ts.tv_sec as u128) * 1_000_000_000 + ts.tv_nsec as u128
}

#[cfg(target_os = "macos")]
fn time_ns() -> u128 {
    extern "C" {
        fn mach_absolute_time() -> u64;
        fn mach_timebase_info(info: *mut MachTimebaseInfo) -> i32;
    }
    #[repr(C)]
    struct MachTimebaseInfo {
        numer: u32,
        denom: u32,
    }
    static mut INFO: MachTimebaseInfo = MachTimebaseInfo { numer: 0, denom: 0 };
    unsafe {
        if INFO.denom == 0 {
            mach_timebase_info(&raw mut INFO);
        }
        (mach_absolute_time() as u128) * (INFO.numer as u128) / (INFO.denom as u128)
    }
}

// ---------- pin to a fast core ----------

// The CPU comes from PIN_CPU (default 0); the call's result is checked and the mask read
// back, and the process aborts unless it is pinned to exactly that CPU. Each timed region
// is bracketed by sched_getcpu() (see cpu_check!), so a migration is reported as MIGRATION.
#[cfg(target_os = "linux")]
fn pinned_cpu() -> usize {
    std::env::var("PIN_CPU")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

#[cfg(target_os = "linux")]
fn pin_to_core() {
    let cpu = pinned_cpu();
    unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        libc::CPU_ZERO(&mut set);
        libc::CPU_SET(cpu, &mut set);
        let rc = libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &set);
        if rc != 0 {
            eprintln!(
                "!! sched_setaffinity(cpu {cpu}) failed: {}",
                std::io::Error::last_os_error()
            );
            std::process::exit(3);
        }
        let mut got: libc::cpu_set_t = std::mem::zeroed();
        if libc::sched_getaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &mut got) != 0 {
            eprintln!(
                "!! sched_getaffinity failed: {}",
                std::io::Error::last_os_error()
            );
            std::process::exit(3);
        }
        let n = libc::CPU_COUNT(&got);
        if n != 1 || !libc::CPU_ISSET(cpu, &got) {
            eprintln!(
                "!! affinity read-back mismatch: {n} CPUs set, cpu {cpu} set = {}",
                libc::CPU_ISSET(cpu, &got)
            );
            std::process::exit(3);
        }
        eprintln!(
            "PINNED cpu={cpu} (affinity read back: exactly that CPU), now on cpu {}",
            libc::sched_getcpu()
        );
    }
    let start = std::time::Instant::now();
    let mut x = 0u64;
    while start.elapsed().as_millis() < 200 {
        x = x.wrapping_add(1);
    }
    std::hint::black_box(x);
}

#[cfg(target_os = "macos")]
fn pin_to_core() {
    extern "C" {
        fn pthread_set_qos_class_self_np(qos: u32, priority: i32) -> i32;
    }
    unsafe {
        pthread_set_qos_class_self_np(0x21, 0);
    }
    let start = std::time::Instant::now();
    let mut x = 0u64;
    while start.elapsed().as_millis() < 200 {
        x = x.wrapping_add(1);
    }
    std::hint::black_box(x);
}

// ---------- distribution stats / reducers ----------

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() as f64) * p / 100.0) as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn min_of(vals: &[f64]) -> f64 {
    vals.iter().cloned().fold(f64::INFINITY, f64::min)
}
fn max_of(vals: &[f64]) -> f64 {
    vals.iter().cloned().fold(f64::NEG_INFINITY, f64::max)
}
// The median is emitted next to the minimum and maximum, so the choice of reducer can be
// checked from the CSV.
fn med_of(vals: &[f64]) -> f64 {
    let mut v = vals.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    if v.is_empty() {
        return f64::NAN;
    }
    if v.len() % 2 == 1 {
        v[v.len() / 2]
    } else {
        0.5 * (v[v.len() / 2 - 1] + v[v.len() / 2])
    }
}
// Deterministic per-run Fisher-Yates shuffle of variant indices: variants are interleaved
// within a run in a shuffled order so none is systematically warm.
// The seed also mixes the process index (PROCESS) and the key mode, so the three processes
// and the two key modes do not repeat the same orders.
fn shuffled_order(len: usize, run: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..len).collect();
    let process: u64 = std::env::var("PROCESS")
        .or_else(|_| std::env::var("SWEEP"))
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mode: u64 = if key_mode() == KeyMode::Random {
        0x5EED_0001
    } else {
        0x5EED_0002
    };
    let mut s = 0x9E37_79B9_7F4A_7C15u64
        ^ (run as u64).wrapping_mul(0xD1B5_4A32_D192_ED03)
        ^ process.wrapping_mul(0xA24B_AED4_963E_E407)
        ^ mode.wrapping_mul(0x9FB2_1C65_1E98_DF25);
    for i in (1..len).rev() {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        order.swap(i, (s % (i as u64 + 1)) as usize);
    }
    order
}

fn min_usize(vals: &[usize]) -> usize {
    *vals.iter().min().unwrap_or(&0)
}

/// The per-run fill histograms, which must all be identical: fill is deterministic given
/// (variant, N, hasher), so a disagreement means the runs did not do the same work.
fn agreed_hist(hists: &[&[u64]], name: &str, n: u64) -> Vec<u64> {
    let first = match hists.first() {
        Some(h) => h.to_vec(),
        None => return Vec::new(),
    };
    for (i, h) in hists.iter().enumerate().skip(1) {
        if *h != first.as_slice() {
            eprintln!(
                "!! NON-DETERMINISTIC FILL variant={name} n={n} run={i}: histogram differs \
                       from run 0 -- runs are not doing the same work, timings are not comparable"
            );
            eprintln!("   run0={first:?}");
            eprintln!("   run{i}={h:?}");
        }
    }
    first
}

/// Default implementation list: Table 1 (without DASH-Orig) and the steps of Table 2.
const CHAIN: [&str; 10] = [
    "dash_naive",
    "dash_naive_simd",
    "dash_naive_simd_rawptr",
    "dash_naive_simd_rawptr_pool",
    "dash_base",
    "dash_r",
    "dash_sep",
    "dash_sep16",
    "redash_2b",
    "redash",
];

// ---------- key workload ----------
// KEYS=seq (default): keys 0..N.
// KEYS=random: uniform random 64-bit keys, as in DASH's own benchmark. Generated by the
//   splitmix64 finaliser applied to (i * GOLDEN + KEY_SEED), a bijection on u64, so keys are
//   distinct by construction.
// In both modes every key array is built before any timed region; misses are a disjoint set
// (indices N..2N of the same generator, never inserted); hits are looked up in an order
// shuffled independently of insertion (Fisher-Yates, seed fixed per size). Values are
// key & (2^47 - 1) (below 2^48, as the routing bits require) and are verified exactly in an
// untimed pass per size.
const KEY_SEED: u64 = 0x243F_6A88_85A3_08D3; // digits of pi
const VAL_MASK: u64 = (1u64 << 47) - 1;

#[derive(Clone, Copy, PartialEq, Debug)]
enum KeyMode {
    Seq,
    Random,
}

fn key_mode() -> KeyMode {
    match std::env::var("KEYS").as_deref() {
        Ok("random") => KeyMode::Random,
        Ok("seq") | Err(_) => KeyMode::Seq,
        Ok(other) => panic!("KEYS must be seq or random, got {other}"),
    }
}

#[inline(always)]
fn splitmix64(x: u64) -> u64 {
    let mut z = x.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(KEY_SEED);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// The i-th key of the workload; indices >= N are the disjoint miss set.
#[inline(always)]
fn key_of(mode: KeyMode, i: u64) -> u64 {
    match mode {
        KeyMode::Seq => i,
        KeyMode::Random => splitmix64(i),
    }
}

#[inline(always)]
fn val_of(k: u64) -> u64 {
    k & VAL_MASK
}

/// Independent, deterministic lookup order for the n present keys.
fn shuffled_hits(ins: &[u64], n: usize) -> Vec<u64> {
    let mut v = ins[..n].to_vec();
    let mut s = 0xD6E8_FEB8_6659_FD93u64 ^ (n as u64);
    for i in (1..v.len()).rev() {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        v.swap(i, (s % (i as u64 + 1)) as usize);
    }
    v
}

// ---------- per-trial data ----------

struct TrialResult {
    // Phase 1 — Batch checkpoints in wall-clock ns. checkpoints[0] = trial start.
    // checkpoints[k+1] = time after inserting sizes[k] keys.
    batch_checkpoints: Vec<u128>,
    // Phase 2
    deltas: Vec<u64>,          // per-op rdtscp deltas, length = N_max
    split_indices: Vec<usize>, // op indices that triggered a split
    // Phase 3 (one entry per size in sizes[])
    find_hit_ns: Vec<f64>,
    find_miss_ns: Vec<f64>,
    fill_hist: Vec<Vec<u64>>,
}

#[cfg(target_os = "linux")]
#[inline(always)]
fn cur_cpu() -> i32 {
    unsafe { libc::sched_getcpu() }
}
#[cfg(not(target_os = "linux"))]
#[inline(always)]
fn cur_cpu() -> i32 {
    -1
}

/// Called right after a timed region with the CPU read right before it: reports any migration.
fn cpu_check(before: i32, what: &str, n: u64) {
    let after = cur_cpu();
    if before != after {
        eprintln!("MIGRATION during {what} n={n}: cpu {before} -> {after}");
    }
}

macro_rules! run_trial {
    ($n_max:expr, $sizes:expr, $kpc:expr,
     $new_map:expr, $insert:expr, $get:expr, $bcount:expr, $hist:expr) => {{
        let n_max: u64 = $n_max;
        let sizes: &[u64] = $sizes;
        let kpc: &Kpc = $kpc;

        // ----- Key arrays: built before any timed region -----
        let mode = key_mode();
        let ins: Vec<u64> = (0..n_max).map(|i| key_of(mode, i)).collect();
        let miss_keys: Vec<u64> = (0..n_max).map(|i| key_of(mode, n_max + i)).collect();

        // ----- Phase 1: batch insert with checkpoints -----
        let mut m1 = $new_map(n_max);
        let mut checkpoints: Vec<u128> = Vec::with_capacity(sizes.len() + 1);
        let c1 = cur_cpu();
        checkpoints.push(time_ns());
        let mut next_boundary = 0usize;
        for i in 0..n_max {
            $insert(&mut m1, ins[i as usize]);
            if next_boundary < sizes.len() && (i + 1) == sizes[next_boundary] {
                checkpoints.push(time_ns());
                next_boundary += 1;
            }
        }
        cpu_check(c1, "phase1 batch insert", n_max);
        drop(m1);

        // ----- Phase 2: per-op insert with rdtscp -----
        let mut m2 = $new_map(n_max);
        let mut deltas: Vec<u64> = Vec::with_capacity(n_max as usize);
        let mut split_indices: Vec<usize> = Vec::new();
        let mut bc = $bcount(&m2);
        let c2 = cur_cpu();
        // Each delta brackets only the insert (fenced start/end reads); the key load before, and
        // the delta push, segment-count poll and split bookkeeping after, are outside the bracket.
        for i in 0..n_max {
            let key = ins[i as usize];
            let t0 = kpc.cycles_start();
            $insert(&mut m2, key);
            let t1 = kpc.cycles_end();
            deltas.push(t1 - t0);
            let new_bc = $bcount(&m2);
            if new_bc != bc {
                split_indices.push(i as usize);
                bc = new_bc;
            }
        }
        cpu_check(c2, "phase2 per-op insert", n_max);
        drop(m2);

        // ----- Phase 3: growth find + fill histogram -----
        let mut m3 = $new_map(n_max);
        let mut filled = 0u64;
        let mut find_hit_ns = Vec::with_capacity(sizes.len());
        let mut find_miss_ns = Vec::with_capacity(sizes.len());
        let mut fill_hist = Vec::with_capacity(sizes.len());
        for &n in sizes {
            // Bring map up to size n (untimed)
            for i in filled..n {
                $insert(&mut m3, ins[i as usize]);
            }
            filled = n;
            // Lookup key sets for this size, built before timing.
            let hit_keys = shuffled_hits(&ins, n as usize);
            let miss_set = &miss_keys[..n as usize];
            // find_hit: all present keys, in an order independent of insertion
            let mut sum: u64 = 0;
            let c3 = cur_cpu();
            let t0 = time_ns();
            for &k in hit_keys.iter() {
                if let Some(v) = $get(&m3, k) {
                    sum = sum.wrapping_add(v);
                }
            }
            let t1 = time_ns();
            find_hit_ns.push((t1 - t0) as f64 / n as f64);
            cpu_check(c3, "find_hit", n);
            // find_miss: n keys never inserted (disjoint set)
            let c4 = cur_cpu();
            let t0 = time_ns();
            for &k in miss_set.iter() {
                if let Some(v) = $get(&m3, k) {
                    sum = sum.wrapping_add(v);
                }
            }
            let t1 = time_ns();
            find_miss_ns.push((t1 - t0) as f64 / n as f64);
            cpu_check(c4, "find_miss", n);
            std::hint::black_box(sum);
            // Correctness, untimed: every present key returns exactly its value, every miss
            // key returns nothing. A wrong value aborts the run rather than being timed.
            for &k in hit_keys.iter() {
                let got = $get(&m3, k);
                if got != Some(val_of(k)) {
                    panic!(
                        "WRONG VALUE n={n} key={k:#x}: got {got:?}, want {:?}",
                        Some(val_of(k))
                    );
                }
            }
            for &k in miss_set.iter() {
                if let Some(v) = $get(&m3, k) {
                    panic!("PHANTOM HIT n={n} key={k:#x} -> {v}");
                }
            }
            // Histogram snapshot
            fill_hist.push($hist(&m3));
        }
        drop(m3);

        TrialResult {
            batch_checkpoints: checkpoints,
            deltas,
            split_indices,
            find_hit_ns,
            find_miss_ns,
            fill_hist,
        }
    }};
}

// ---------- variant dispatch ----------

// FixedState gives a deterministic seed, so every phase and repetition builds an identical
// table. Pool-based implementations: a pool of max(N/450, 4096) + 8192 segments, FoldHash
// FixedState, 64 initial segments.
macro_rules! chain_trial {
    ($fname:ident, $krate:ident) => {
        fn $fname(n_max: u64, sizes: &[u64], kpc: &Kpc) -> TrialResult {
            type H = FixedState;
            type M = $krate::DashExtendibleHashMap<u64, u64, $krate::PoolAllocator<u64, u64>, H>;
            eprintln!(
                "ARM-TYPE {} {} | hasher {} | pool",
                stringify!($fname),
                std::any::type_name::<M>(),
                std::any::type_name::<H>()
            );
            run_trial!(
                n_max,
                sizes,
                kpc,
                |nn: u64| {
                    let pc = (nn as usize / 450).max(4096) + 8192;
                    M::with_allocator_hasher_and_cap(
                        $krate::PoolAllocator::new(pc),
                        FixedState::default(),
                        64,
                    )
                },
                |m: &mut M, i: u64| {
                    m.insert(i, val_of(i));
                },
                |m: &M, k: u64| m.get(&k),
                |m: &M| m.bucket_count(),
                |m: &M| m.dash_map_fill_histogram()
            )
        }
    };
}
// Heap-based steps (DASH-Naive and the first two steps of Table 2): segments on the heap,
// SipHash, 64 initial segments.
macro_rules! heap_trial {
    ($fname:ident, $krate:ident) => {
        fn $fname(n_max: u64, sizes: &[u64], kpc: &Kpc) -> TrialResult {
            type H = $krate::SipHashBuilder;
            type M = $krate::DashExtendibleHashMap<u64, u64, H>;
            eprintln!(
                "ARM-TYPE {} {} | hasher {} | heap",
                stringify!($fname),
                std::any::type_name::<M>(),
                std::any::type_name::<H>()
            );
            run_trial!(
                n_max,
                sizes,
                kpc,
                |_nn: u64| { M::with_hasher_and_cap($krate::SipHashBuilder::default(), 64) },
                |m: &mut M, i: u64| {
                    m.insert(i, val_of(i));
                },
                |m: &M, k: u64| m.get(&k),
                |m: &M| m.bucket_count(),
                |m: &M| m.dash_map_fill_histogram()
            )
        }
    };
}

// The implementations of Table 1 and the three intermediate steps of Table 2. The first three
// allocate segments on the heap and hash with SipHash; the pool step adds the pre-allocated
// pool (still SipHash); DASH-Base and every later implementation use the pool with FoldHash
// (FixedState, so every repetition builds an identical table).
heap_trial!(trial_dash_naive, dash_naive);
heap_trial!(trial_dash_naive_simd, dash_naive_simd);
heap_trial!(trial_dash_naive_simd_rawptr, dash_naive_simd_rawptr);
fn trial_dash_naive_simd_rawptr_pool(n_max: u64, sizes: &[u64], kpc: &Kpc) -> TrialResult {
    type M = dash_naive_simd_rawptr_pool::DashExtendibleHashMap<
        u64,
        u64,
        dash_naive_simd_rawptr_pool::PoolAllocator<u64, u64>,
        dash_naive_simd_rawptr_pool::SipHashBuilder,
    >;
    eprintln!(
        "ARM-TYPE trial_dash_naive_simd_rawptr_pool {} | hasher {} | pool",
        std::any::type_name::<M>(),
        std::any::type_name::<dash_naive_simd_rawptr_pool::SipHashBuilder>()
    );
    run_trial!(
        n_max,
        sizes,
        kpc,
        |nn: u64| {
            let pc = (nn as usize / 450).max(4096) + 8192;
            M::with_allocator_hasher_and_cap(
                dash_naive_simd_rawptr_pool::PoolAllocator::new(pc),
                dash_naive_simd_rawptr_pool::SipHashBuilder::default(),
                64,
            )
        },
        |m: &mut M, i: u64| {
            m.insert(i, val_of(i));
        },
        |m: &M, k: u64| m.get(&k),
        |m: &M| m.bucket_count(),
        |m: &M| m.dash_map_fill_histogram()
    )
}
chain_trial!(trial_dash_base, dash_base);
chain_trial!(trial_dash_r, dash_r);
chain_trial!(trial_dash_sep, dash_sep);
chain_trial!(trial_dash_sep16, dash_sep16);
chain_trial!(trial_redash_2b, redash_2b);
chain_trial!(trial_redash, redash);

// Hash-function arms (Figs. 15-16): the same construction as chain_trial! with another
// BuildHasher. SipHash = the crate's SipHashBuilder (std DefaultHasher, SipHash-1-3);
// MurmurHash = a port of libstdc++'s _Hash_bytes for one 64-bit key with C++ DASH's seed
// 0xc70697; AHash = ahash::RandomState with the fixed seeds below; FxHash = rustc_hash.
macro_rules! hasher_trial {
    ($fname:ident, $krate:ident, $H:ty, $mk:expr) => {
        fn $fname(n_max: u64, sizes: &[u64], kpc: &Kpc) -> TrialResult {
            type H = $H;
            type M = $krate::DashExtendibleHashMap<u64, u64, $krate::PoolAllocator<u64, u64>, H>;
            eprintln!(
                "ARM-TYPE {} {} | hasher {} | pool",
                stringify!($fname),
                std::any::type_name::<M>(),
                std::any::type_name::<H>()
            );
            run_trial!(
                n_max,
                sizes,
                kpc,
                |nn: u64| {
                    let pc = (nn as usize / 450).max(4096) + 8192;
                    M::with_allocator_hasher_and_cap($krate::PoolAllocator::new(pc), $mk, 64)
                },
                |m: &mut M, i: u64| {
                    m.insert(i, val_of(i));
                },
                |m: &M, k: u64| m.get(&k),
                |m: &M| m.bucket_count(),
                |m: &M| m.dash_map_fill_histogram()
            )
        }
    };
}

struct CppMurmurBuilder;
struct CppMurmurHasher(u64);
const CPP_MUL: u64 = (0xc6a4a793u64 << 32) + 0x5bd1e995;
#[inline(always)]
fn cpp_shift_mix(v: u64) -> u64 {
    v ^ (v >> 47)
}
#[inline(always)]
fn cpp_h(k: u64) -> u64 {
    let mut h = 0xc70697u64 ^ 8u64.wrapping_mul(CPP_MUL);
    let d = cpp_shift_mix(k.wrapping_mul(CPP_MUL)).wrapping_mul(CPP_MUL);
    h ^= d;
    h = h.wrapping_mul(CPP_MUL);
    h = cpp_shift_mix(h).wrapping_mul(CPP_MUL);
    cpp_shift_mix(h)
}
impl std::hash::Hasher for CppMurmurHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, _: &[u8]) {
        unimplemented!("u64 keys only")
    }
    #[inline(always)]
    fn write_u64(&mut self, k: u64) {
        self.0 = cpp_h(k);
    }
}
impl std::hash::BuildHasher for CppMurmurBuilder {
    type Hasher = CppMurmurHasher;
    fn build_hasher(&self) -> CppMurmurHasher {
        CppMurmurHasher(0)
    }
}
fn ahash_fixed() -> ahash::RandomState {
    ahash::RandomState::with_seeds(
        0x2545F4914F6CDD1D,
        0x9E3779B97F4A7C15,
        0xD1B54A32D192ED03,
        0xFF51AFD7ED558CCD,
    )
}
hasher_trial!(
    trial_dash_base_sip,
    dash_base,
    dash_base::SipHashBuilder,
    dash_base::SipHashBuilder::default()
);
hasher_trial!(
    trial_dash_base_murmur,
    dash_base,
    CppMurmurBuilder,
    CppMurmurBuilder
);
hasher_trial!(
    trial_dash_base_ahash,
    dash_base,
    ahash::RandomState,
    ahash_fixed()
);
hasher_trial!(
    trial_dash_base_fx,
    dash_base,
    rustc_hash::FxBuildHasher,
    rustc_hash::FxBuildHasher::default()
);
hasher_trial!(
    trial_redash_sip,
    redash,
    redash::SipHashBuilder,
    redash::SipHashBuilder::default()
);
hasher_trial!(
    trial_redash_murmur,
    redash,
    CppMurmurBuilder,
    CppMurmurBuilder
);

// ---------- post-processing: per-window stats from one trial ----------

struct WindowStats {
    insert_ns: f64, // (split + non-split) avg in window — from checkpoints
    p50: f64,
    p90: f64,
    p99: f64,       // non-split distribution in window
    split_p50: f64, // p50 of split timings in window (rdtscp; uncorrected)
    split_count: usize,
    find_hit: f64,
    find_miss: f64,
    fill_hist: Vec<u64>,
}

fn window_stats(
    trial: &TrialResult,
    size_idx: usize,
    prev_n: u64,
    n: u64,
    ns_per_cycle: f64,
) -> WindowStats {
    // Per-window batch from checkpoints
    let dt_ns = (trial.batch_checkpoints[size_idx + 1] - trial.batch_checkpoints[size_idx]) as f64;
    let insert_ns = dt_ns / (n - prev_n) as f64;

    // Per-window overhead: mean per-op delta in window minus batch insert ns
    let lo = prev_n as usize;
    let hi = n as usize;
    let window_deltas = &trial.deltas[lo..hi];
    let mean_per_op_ns: f64 = window_deltas
        .iter()
        .map(|&d| d as f64 * ns_per_cycle)
        .sum::<f64>()
        / window_deltas.len() as f64;
    let overhead = mean_per_op_ns - insert_ns;

    // Mask the ±5 neighborhood of every split index (cache disturbance bleed).
    let mut split_mask = std::collections::HashSet::new();
    for &s in &trial.split_indices {
        for j in s.saturating_sub(2)..=(s + 5) {
            split_mask.insert(j);
        }
    }
    let split_set: std::collections::HashSet<usize> = trial.split_indices.iter().copied().collect();

    let mut non_split_ns: Vec<f64> = Vec::with_capacity(hi - lo);
    let mut split_ns: Vec<f64> = Vec::new();
    let mut split_count = 0usize;
    for i in lo..hi {
        let raw_ns = trial.deltas[i] as f64 * ns_per_cycle;
        let ns = raw_ns - overhead;
        if split_mask.contains(&i) {
            if split_set.contains(&i) {
                // Splits aren't overhead-corrected — splits are 7000+ ns; the
                // overhead estimate is in the 10s and is anyway not a great
                // model for the cycles spent inside the heavy split path.
                split_ns.push(raw_ns);
                split_count += 1;
            }
        } else {
            non_split_ns.push(ns);
        }
    }
    non_split_ns.sort_by(|a, b| a.partial_cmp(b).unwrap());
    split_ns.sort_by(|a, b| a.partial_cmp(b).unwrap());

    WindowStats {
        insert_ns,
        p50: percentile(&non_split_ns, 50.0),
        p90: percentile(&non_split_ns, 90.0),
        p99: percentile(&non_split_ns, 99.0),
        split_p50: percentile(&split_ns, 50.0),
        split_count,
        find_hit: trial.find_hit_ns[size_idx],
        find_miss: trial.find_miss_ns[size_idx],
        fill_hist: trial.fill_hist[size_idx].clone(),
    }
}

// ---------- driver ----------

fn main() {
    pin_to_core();

    let kpc = match Kpc::new() {
        Ok(k) => k,
        Err(e) => {
            eprintln!("kpc init failed: {}", e);
            std::process::exit(1);
        }
    };

    // Calibrate cycles/ns.
    let ns_per_cycle = {
        let wall_start = time_ns();
        let cyc_start = kpc.cycles_start();
        let target = wall_start + 10_000_000;
        while time_ns() < target {
            std::hint::spin_loop();
        }
        let cyc_end = kpc.cycles_end();
        let wall_end = time_ns();
        (wall_end - wall_start) as f64 / (cyc_end - cyc_start) as f64
    };
    eprintln!(
        "ns/cycle = {:.4}  (~{:.0} MHz)",
        ns_per_cycle,
        1000.0 / ns_per_cycle
    );
    // Per-op timer floor: an empty fenced start/end bracket, 100k times. Every phase-2 delta (and
    // so every split latency) includes this floor; recorded, not subtracted.
    {
        let mut v: Vec<u64> = (0..100_000)
            .map(|_| {
                let t0 = kpc.cycles_start();
                let t1 = kpc.cycles_end();
                t1 - t0
            })
            .collect();
        v.sort_unstable();
        eprintln!(
            "TIMER-FLOOR cycles min={} median={} p99={} (ns/cycle {:.4})",
            v[0],
            v[v.len() / 2],
            v[v.len() * 99 / 100],
            ns_per_cycle
        );
    }

    let args: Vec<String> = std::env::args().collect();
    let mut sizes: Vec<u64> = if args.len() > 1 {
        args[1..].iter().filter_map(|s| s.parse().ok()).collect()
    } else {
        vec![10_000, 100_000, 1_000_000, 10_000_000]
    };
    sizes.sort();
    let n_max = *sizes.last().expect("need at least one size");
    let runs: usize = std::env::var("RUNS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(5);
    // Which implementations to run, e.g. VARIANTS=dash_base,redash. Unset = CHAIN.
    let allowed: Vec<String> = std::env::var("VARIANTS")
        .map(|s| s.split(',').map(|v| v.trim().to_string()).collect())
        .unwrap_or_else(|_| CHAIN.iter().map(|s| s.to_string()).collect());
    eprintln!(
        "sizes = {:?}, runs = {}, n_max = {}, variants = {:?}, keys = {:?} (seed {:#x})",
        sizes,
        runs,
        n_max,
        allowed,
        key_mode(),
        KEY_SEED
    );

    // Per-repetition rows, long format, written only when PERRUN_OUT is set. Implementations are
    // interleaved inside a repetition, so comparisons can be paired per repetition.
    let perrun_path = std::env::var("PERRUN_OUT").ok();
    let mut perrun: Vec<String> = Vec::new();

    let print_header = std::env::var("NO_HEADER").is_err();
    if print_header {
        // _ns = min over runs, _max = max over runs, _med = median over runs.
        println!("variant,n,insert_ns,insert_max,find_hit_ns,find_hit_max,find_miss_ns,find_miss_max,split_p50_ns,split_p50_spread,split_count,fill_histogram,insert_med,find_hit_med,find_miss_med,split_p50_med");
    }

    let variants: [(&str, fn(u64, &[u64], &Kpc) -> TrialResult); 16] = [
        ("dash_naive", trial_dash_naive),
        ("dash_naive_simd", trial_dash_naive_simd),
        ("dash_naive_simd_rawptr", trial_dash_naive_simd_rawptr),
        (
            "dash_naive_simd_rawptr_pool",
            trial_dash_naive_simd_rawptr_pool,
        ),
        ("dash_base", trial_dash_base),
        ("dash_r", trial_dash_r),
        ("dash_sep", trial_dash_sep),
        ("dash_sep16", trial_dash_sep16),
        ("redash_2b", trial_redash_2b),
        ("redash", trial_redash),
        ("dash_base__sip", trial_dash_base_sip),
        ("dash_base__murmur", trial_dash_base_murmur),
        ("dash_base__ahash", trial_dash_base_ahash),
        ("dash_base__fx", trial_dash_base_fx),
        ("redash__sip", trial_redash_sip),
        ("redash__murmur", trial_redash_murmur),
    ];
    for a in &allowed {
        if !variants.iter().any(|(n, _)| n == a) {
            eprintln!(
                "!! unknown variant {a}; known: {:?}",
                variants.iter().map(|(n, _)| *n).collect::<Vec<_>>()
            );
            std::process::exit(2);
        }
    }
    // Active (filtered) variants, measured interleaved within each run in a per-run shuffled
    // order, so no variant is systematically warm or cold.
    let active: Vec<(&str, fn(u64, &[u64], &Kpc) -> TrialResult)> = variants
        .iter()
        .cloned()
        .filter(|(n, _)| allowed.iter().any(|v| v == n))
        .collect();
    eprintln!(
        "INTERLEAVED variants = {:?}, runs = {}",
        active.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
        runs
    );
    // results[variant_idx][size_idx] = per-run WindowStats.
    let mut results: Vec<Vec<Vec<WindowStats>>> = active
        .iter()
        .map(|_| (0..sizes.len()).map(|_| Vec::with_capacity(runs)).collect())
        .collect();

    for r in 0..runs {
        let order = shuffled_order(active.len(), r);
        eprintln!(
            "ORDER run {} {:?}",
            r + 1,
            order.iter().map(|&i| active[i].0).collect::<Vec<_>>()
        );
        for &vi in &order {
            let (name, runner) = active[vi];
            let t0 = std::time::Instant::now();
            let trial = runner(n_max, &sizes, &kpc);
            eprintln!(
                "  run {}/{} {}: {:.1}s splits={}",
                r + 1,
                runs,
                name,
                t0.elapsed().as_secs_f64(),
                trial.split_indices.len()
            );
            let mut prev = 0u64;
            for (i, &n) in sizes.iter().enumerate() {
                results[vi][i].push(window_stats(&trial, i, prev, n, ns_per_cycle));
                prev = n;
            }
        }
    }

    for (vi, (name, _)) in active.iter().enumerate() {
        for (i, &n) in sizes.iter().enumerate() {
            let ws = &results[vi][i];
            let g = |f: fn(&WindowStats) -> f64| ws.iter().map(f).collect::<Vec<_>>();
            let (ins, fh, fm, sp) = (
                g(|w| w.insert_ns),
                g(|w| w.find_hit),
                g(|w| w.find_miss),
                g(|w| w.split_p50),
            );
            let split_cnt = min_usize(&ws.iter().map(|w| w.split_count).collect::<Vec<_>>());
            // Pool check: if a variant needs more segments than its pool holds, every further split
            // falls back to a heap allocation and the results are invalid. Segments live ~=
            // split_count + initial directory.
            {
                let pool = (n as usize / 450).max(4096) + 8192;
                if split_cnt + 64 > pool {
                    eprintln!(
                        "!! POOL EXHAUSTED variant={} n={} splits={} pool={} -- results INVALID",
                        name, n, split_cnt, pool
                    );
                }
            }
            let hist_refs: Vec<&[u64]> = ws.iter().map(|w| w.fill_hist.as_slice()).collect();
            let hist_str = agreed_hist(&hist_refs, name, n)
                .iter()
                .map(|c| c.to_string())
                .collect::<Vec<_>>()
                .join(" ");
            if perrun_path.is_some() {
                for (ri, w) in ws.iter().enumerate() {
                    perrun.push(format!(
                        "{},{},{},{:.3},{:.3},{:.3},{:.1},{}",
                        name,
                        n,
                        ri,
                        w.insert_ns,
                        w.find_hit,
                        w.find_miss,
                        w.split_p50,
                        w.split_count
                    ));
                }
            }
            println!("{},{},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.1},{:.1},{},\"{}\",{:.3},{:.3},{:.3},{:.1}",
                name, n, min_of(&ins), max_of(&ins), min_of(&fh), max_of(&fh),
                min_of(&fm), max_of(&fm), min_of(&sp), max_of(&sp) - min_of(&sp),
                split_cnt, hist_str,
                med_of(&ins), med_of(&fh), med_of(&fm), med_of(&sp));
        }
    }

    if let Some(path) = perrun_path {
        let mut out = String::from(
            "variant,n,run,insert_ns,find_hit_ns,find_miss_ns,split_p50_ns,split_count\n",
        );
        for row in &perrun {
            out.push_str(row);
            out.push('\n');
        }
        match std::fs::write(&path, out) {
            Ok(()) => eprintln!(
                "[five_way_bench] per-run rows -> {path} ({} rows)",
                perrun.len()
            ),
            Err(e) => eprintln!("!! could not write PERRUN_OUT={path}: {e}"),
        }
    }
}
