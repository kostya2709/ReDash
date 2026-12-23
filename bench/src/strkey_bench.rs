// String-key benchmark (Section 5.3). Same protocol, timer, pinning, statistics and CSV as
// five_way_bench.rs; only the key type and the implementations differ.
//
// With u64 keys and FoldHash a split's rehash costs a few instructions. C++ DASH's
// variable-length mode stores keys as pointers to length-prefixed strings, and its split
// rehashes by dereferencing them. Here the key is `StrKey`, a pointer to [u64 length][L bytes]
// in one arena built before any timing.
//
// Workload (KEYLEN=16|32, default 16):
//   key i = 8-byte length L, then L bytes: first 8 = splitmix64(i) (a bijection, so keys are
//   distinct), the rest from splitmix64 of (i + w<<40). Keys 0..N are inserted in generation
//   order (sequential arena walk, as C++ GenerateWorkload); misses are keys N..2N in a second
//   arena (never inserted); hits are looked up in a shuffled order. Value of key i =
//   splitmix64(i) & (2^47-1), carried next to the pointer (not read from the key in a timed region).
//   Hash = FoldHash FixedState over the L bytes; Eq = length + byte compare (C++: length + memcmp).
//   Default = a pointer to a static zero-length sentinel; a debug build asserts that no null
//   (zeroed pool slot) or sentinel key is ever hashed or compared.
//
// Run: KEYLEN=16 RUNS=7 PROCESS=1 PERRUN_OUT=p1.perrun.csv ./target/release/strkey_bench N1 N2 ... > p1.csv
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

// ---------- string keys ----------

const KEY_SEED: u64 = 0x243F_6A88_85A3_08D3;
const VAL_MASK: u64 = (1u64 << 47) - 1;

#[inline(always)]
fn splitmix64(x: u64) -> u64 {
    let mut z = x.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(KEY_SEED);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn key_len() -> usize {
    let l: usize = std::env::var("KEYLEN")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(16);
    assert!(l >= 8 && l % 8 == 0, "KEYLEN must be a multiple of 8, >= 8");
    l
}

#[cfg(debug_assertions)]
static HASHES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(debug_assertions)]
static COMPARES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SENTINEL: u64 = 0; // a zero-length string: safe to dereference, never a real key

/// Pointer to a length-prefixed byte string ([u64 len][len bytes]), as C++ DASH's VL keys.
#[derive(Clone, Copy)]
pub struct StrKey(*const u8);

impl StrKey {
    #[inline(always)]
    fn bytes(&self) -> &[u8] {
        debug_assert!(
            !self.0.is_null(),
            "dereferenced a null key (zeroed pool slot)"
        );
        debug_assert!(
            self.0 != (&SENTINEL as *const u64 as *const u8),
            "dereferenced the Default sentinel key"
        );
        unsafe {
            let len = (self.0 as *const u64).read() as usize;
            std::slice::from_raw_parts(self.0.add(8), len)
        }
    }
}
impl Default for StrKey {
    fn default() -> Self {
        StrKey(&SENTINEL as *const u64 as *const u8)
    }
}
impl PartialEq for StrKey {
    #[inline(always)]
    fn eq(&self, other: &Self) -> bool {
        #[cfg(debug_assertions)]
        COMPARES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.bytes() == other.bytes()
    }
}
impl Eq for StrKey {}
impl std::hash::Hash for StrKey {
    #[inline(always)]
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        #[cfg(debug_assertions)]
        HASHES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        state.write(self.bytes());
    }
}
impl std::fmt::Debug for StrKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.0.is_null() {
            return write!(f, "StrKey(null)");
        }
        let b = unsafe {
            std::slice::from_raw_parts(self.0.add(8), (self.0 as *const u64).read() as usize)
        };
        write!(f, "StrKey(")?;
        for x in b {
            write!(f, "{x:02x}")?;
        }
        write!(f, ")")
    }
}

/// One arena of `count` keys starting at generator index `first`, laid out back to back in
/// generation order; returns the arena (kept alive for the whole process) and (key, value) pairs.
fn build_arena(first: u64, count: u64, l: usize) -> (Vec<u64>, Vec<(StrKey, u64)>) {
    let words = 1 + l / 8;
    let mut arena = vec![0u64; words * count as usize];
    for k in 0..count as usize {
        let i = first + k as u64;
        let rec = &mut arena[k * words..(k + 1) * words];
        rec[0] = l as u64;
        rec[1] = splitmix64(i);
        for w in 2..words {
            rec[w] = splitmix64(i.wrapping_add((w as u64) << 40));
        }
    }
    let base = arena.as_ptr() as *const u8;
    let pairs = (0..count as usize)
        .map(|k| {
            (
                StrKey(unsafe { base.add(k * words * 8) }),
                splitmix64(first + k as u64) & VAL_MASK,
            )
        })
        .collect();
    (arena, pairs)
}

struct Workload {
    _a: Vec<u64>,
    _b: Vec<u64>,
    ins: Vec<(StrKey, u64)>,
    miss: Vec<(StrKey, u64)>,
}
unsafe impl Sync for Workload {}
unsafe impl Send for Workload {}
static WORKLOAD: std::sync::OnceLock<Workload> = std::sync::OnceLock::new();

/// Built once per process before the first trial (like C++ GenerateWorkload); every arm and
/// run uses the same key objects at the same addresses.
fn workload(n_max: u64) -> &'static Workload {
    WORKLOAD.get_or_init(|| {
        let l = key_len();
        let (a, ins) = build_arena(0, n_max, l);
        let (b, miss) = build_arena(n_max, n_max, l);
        eprintln!(
            "WORKLOAD keys={n_max} len={l} B record={} B arenas={:.0} MB",
            8 + l,
            ((a.len() + b.len()) * 8) as f64 / 1e6
        );
        Workload {
            _a: a,
            _b: b,
            ins,
            miss,
        }
    })
}

/// Independent, deterministic lookup order for the n present keys.
fn shuffled_hits(ins: &[(StrKey, u64)], n: usize) -> Vec<(StrKey, u64)> {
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

// The order shuffle below mixes the key mode; here the mode is the key length.
#[derive(Clone, Copy, PartialEq, Debug)]
enum KeyMode {
    Seq,
    Random,
}
fn key_mode() -> KeyMode {
    if key_len() == 16 {
        KeyMode::Random
    } else {
        KeyMode::Seq
    }
}

struct TrialResult {
    batch_checkpoints: Vec<u128>,
    deltas: Vec<u64>,
    split_indices: Vec<usize>,
    find_hit_ns: Vec<f64>,
    find_miss_ns: Vec<f64>,
    fill_hist: Vec<Vec<u64>>,
}

#[cfg(target_os = "linux")]
#[inline(always)]
fn cur_cpu() -> i32 {
    unsafe { libc::sched_getcpu() }
}

fn cpu_check(before: i32, what: &str, n: u64) {
    let after = cur_cpu();
    if before != after {
        eprintln!("MIGRATION during {what} n={n}: cpu {before} -> {after}");
    }
}

// five_way_bench's run_trial!, with (key, value) pairs instead of u64 keys.
macro_rules! run_trial {
    ($n_max:expr, $sizes:expr, $kpc:expr,
     $new_map:expr, $insert:expr, $get:expr, $bcount:expr, $hist:expr) => {{
        let n_max: u64 = $n_max;
        let sizes: &[u64] = $sizes;
        let kpc: &Kpc = $kpc;
        let wl = workload(n_max);
        let ins = &wl.ins;
        let miss_keys = &wl.miss;

        // ----- Phase 1: batch insert with checkpoints -----
        let mut m1 = $new_map(n_max);
        let mut checkpoints: Vec<u128> = Vec::with_capacity(sizes.len() + 1);
        let c1 = cur_cpu();
        checkpoints.push(time_ns());
        let mut next_boundary = 0usize;
        for i in 0..n_max {
            let (k, v) = ins[i as usize];
            $insert(&mut m1, k, v);
            if next_boundary < sizes.len() && (i + 1) == sizes[next_boundary] {
                checkpoints.push(time_ns());
                next_boundary += 1;
            }
        }
        cpu_check(c1, "phase1 batch insert", n_max);
        drop(m1);

        // ----- Phase 2: per-op insert, fenced rdtsc around the insert only -----
        let mut m2 = $new_map(n_max);
        let mut deltas: Vec<u64> = Vec::with_capacity(n_max as usize);
        let mut split_indices: Vec<usize> = Vec::new();
        let mut bc = $bcount(&m2);
        let c2 = cur_cpu();
        for i in 0..n_max {
            let (k, v) = ins[i as usize];
            let t0 = kpc.cycles_start();
            $insert(&mut m2, k, v);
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
            for i in filled..n {
                let (k, v) = ins[i as usize];
                $insert(&mut m3, k, v);
            }
            filled = n;
            let hit_keys = shuffled_hits(ins, n as usize);
            let miss_set = &miss_keys[..n as usize];
            let mut sum: u64 = 0;
            let c3 = cur_cpu();
            let t0 = time_ns();
            for &(k, _) in hit_keys.iter() {
                if let Some(v) = $get(&m3, k) {
                    sum = sum.wrapping_add(v);
                }
            }
            let t1 = time_ns();
            find_hit_ns.push((t1 - t0) as f64 / n as f64);
            cpu_check(c3, "find_hit", n);
            let c4 = cur_cpu();
            let t0 = time_ns();
            for &(k, _) in miss_set.iter() {
                if let Some(v) = $get(&m3, k) {
                    sum = sum.wrapping_add(v);
                }
            }
            let t1 = time_ns();
            find_miss_ns.push((t1 - t0) as f64 / n as f64);
            cpu_check(c4, "find_miss", n);
            std::hint::black_box(sum);
            // Untimed: every present key returns exactly its value, no miss key is found.
            for &(k, want) in hit_keys.iter() {
                let got = $get(&m3, k);
                if got != Some(want) {
                    panic!("WRONG VALUE n={n} key={k:?}: got {got:?}, want {want}");
                }
            }
            for &(k, _) in miss_set.iter() {
                if let Some(v) = $get(&m3, k) {
                    panic!("PHANTOM HIT n={n} key={k:?} -> {v}");
                }
            }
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

// Constructed exactly like five_way_bench's chain_trial (pool divisor 450, FixedState, 64
// initial segments), with K = StrKey.
macro_rules! str_trial {
    ($fname:ident, $krate:ident) => {
        fn $fname(n_max: u64, sizes: &[u64], kpc: &Kpc) -> TrialResult {
            type H = FixedState;
            type M =
                $krate::DashExtendibleHashMap<StrKey, u64, $krate::PoolAllocator<StrKey, u64>, H>;
            eprintln!(
                "ARM-TYPE {} {} | hasher {} | pool",
                stringify!($fname),
                std::any::type_name::<M>(),
                std::any::type_name::<H>()
            );
            // DEBUG builds only: key hashes and compares while inserting n_max keys once (an
            // untimed extra pass), so the split's rehash count is visible per arm.
            #[cfg(debug_assertions)]
            {
                use std::sync::atomic::Ordering::Relaxed;
                let wl = workload(n_max);
                let pc = (n_max as usize / 450).max(4096) + 8192;
                let mut m = M::with_allocator_hasher_and_cap(
                    $krate::PoolAllocator::new(pc),
                    FixedState::default(),
                    64,
                );
                let (h0, c0) = (HASHES.load(Relaxed), COMPARES.load(Relaxed));
                for &(k, v) in &wl.ins {
                    m.insert(k, v);
                }
                eprintln!(
                    "KEY-OPS {} insert {} keys: hashes {} (extra over 1/insert: {}), compares {}",
                    stringify!($krate),
                    n_max,
                    HASHES.load(Relaxed) - h0,
                    (HASHES.load(Relaxed) - h0) as i64 - n_max as i64,
                    COMPARES.load(Relaxed) - c0
                );
            }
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
                |m: &mut M, k: StrKey, v: u64| {
                    m.insert(k, v);
                },
                |m: &M, k: StrKey| m.get(&k),
                |m: &M| m.bucket_count(),
                |m: &M| m.dash_map_fill_histogram()
            )
        }
    };
}
// The paper's string-key comparison (Section 5.3): DASH-Base, ReDASH-2B and ReDASH.
str_trial!(trial_dash_base, dash_base);
str_trial!(trial_redash_2b, redash_2b);
str_trial!(trial_redash, redash);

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
    // Which implementations to run, e.g. VARIANTS=dash_base,redash. Unset = all three.
    let allowed: Vec<String> = std::env::var("VARIANTS")
        .map(|s| s.split(',').map(|v| v.trim().to_string()).collect())
        .unwrap_or_else(|_| {
            vec!["dash_base", "redash_2b", "redash"]
                .into_iter()
                .map(String::from)
                .collect()
        });
    eprintln!(
        "sizes = {:?}, runs = {}, n_max = {}, variants = {:?}, keys = StrKey len {} B (seed {:#x})",
        sizes,
        runs,
        n_max,
        allowed,
        key_len(),
        KEY_SEED
    );
    workload(n_max); // build the arenas before any trial

    // Per-repetition rows, long format, written only when PERRUN_OUT is set. Implementations are
    // interleaved inside a repetition, so comparisons can be paired per repetition.
    let perrun_path = std::env::var("PERRUN_OUT").ok();
    let mut perrun: Vec<String> = Vec::new();

    let print_header = std::env::var("NO_HEADER").is_err();
    if print_header {
        // _ns = min over runs, _max = max over runs, _med = median over runs.
        println!("variant,n,insert_ns,insert_max,find_hit_ns,find_hit_max,find_miss_ns,find_miss_max,split_p50_ns,split_p50_spread,split_count,fill_histogram,insert_med,find_hit_med,find_miss_med,split_p50_med");
    }

    let variants: [(&str, fn(u64, &[u64], &Kpc) -> TrialResult); 3] = [
        ("dash_base", trial_dash_base),
        ("redash_2b", trial_redash_2b),
        ("redash", trial_redash),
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
                "[strkey_bench] per-run rows -> {path} ({} rows)",
                perrun.len()
            ),
            Err(e) => eprintln!("!! could not write PERRUN_OUT={path}: {e}"),
        }
    }
}
