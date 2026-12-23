// Lookup workload for the cache simulation (Fig. 11, Sections 4.3 and 5.2), run under
// Callgrind by scripts/run_callgrind.py. It does no timing: the simulator counts the cache
// misses of one phase of one table.
//
// One process builds one table of N keys and then runs two lookup phases:
//
//   cg_insert_phase     insert keys 0..N (as in five_way_bench: KEYS=random or seq)
//   cg_find_hit_phase   MEAS lookups of present keys, visiting the inserted keys with a fixed
//                       odd stride (n / MEAS, at least 1) modulo N
//   cg_find_miss_phase  MEAS lookups of absent keys: indices N .. N + MEAS of the generator
//
// Each phase is a separate #[inline(never)] function. The driver collects events only inside
// one of them (`--collect-atstart=no --toggle-collect=*cg_<phase>_phase*`), so construction
// and the other phase run under the simulator but are not counted; the function names are
// part of that protocol. After the phases, untimed checks confirm MEAS hits, no false hits
// and exact values; the process prints a `built ...` line and an `impl=...` line, which the
// driver checks.
//
// Usage: IMPL=<dash_base|dash_r|dash_sep|redash> N=<keys> MEAS=200000 KEYS=random|seq cg_lookup
// Every implementation uses the configuration of the chain benchmark: a pool of
// max(N/450, 4096) + 8192 segments, FoldHash FixedState, 64 initial segments.

const KEY_SEED: u64 = 0x243F_6A88_85A3_08D3;
const VAL_MASK: u64 = (1u64 << 47) - 1;

#[inline(always)]
fn splitmix64(x: u64) -> u64 {
    let mut z = x.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(KEY_SEED);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Odd stride with which the positive-lookup phase walks the inserted keys. A fixed stride
/// keeps a permutation array out of the simulated phase; with random keys the visiting
/// order is still unrelated to where the records sit in the table.
fn hit_stride(n: u64, meas: u64) -> u64 {
    (n / meas).max(1) | 1
}

#[inline(never)]
fn cg_insert_phase<M>(m: &mut M, n: u64, key: &impl Fn(u64) -> u64, ins: impl Fn(&mut M, u64)) {
    for i in 0..n {
        ins(m, key(i));
    }
    std::hint::black_box(&*m);
}

#[inline(never)]
fn cg_find_hit_phase<M>(
    m: &M,
    n: u64,
    meas: u64,
    key: &impl Fn(u64) -> u64,
    get: impl Fn(&M, u64) -> bool,
) -> u64 {
    let mut hits = 0u64;
    let stride = hit_stride(n, meas);
    let mut k = 0u64;
    for _ in 0..meas {
        if get(m, key(k % n)) {
            hits += 1;
        }
        k = k.wrapping_add(stride);
    }
    std::hint::black_box(hits)
}

#[inline(never)]
fn cg_find_miss_phase<M>(
    m: &M,
    n: u64,
    meas: u64,
    key: &impl Fn(u64) -> u64,
    get: impl Fn(&M, u64) -> bool,
) -> u64 {
    let mut hits = 0u64;
    for i in n..n + meas {
        if get(m, key(i)) {
            hits += 1;
        }
    }
    std::hint::black_box(hits)
}

fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(default)
}

fn run<M>(
    new_map: impl Fn(u64) -> M,
    ins: impl Fn(&mut M, u64),
    get: impl Fn(&M, u64) -> bool,
    value_ok: impl Fn(&M, u64) -> bool,
) {
    let n = env_u64("N", 10_000_000);
    let meas = env_u64("MEAS", 200_000);
    let random = match std::env::var("KEYS").as_deref() {
        Ok("random") => true,
        Ok("seq") | Err(_) => false,
        Ok(other) => panic!("KEYS must be seq or random, got {other}"),
    };
    let key = move |i: u64| if random { splitmix64(i) } else { i };

    let mut m = new_map(n);
    cg_insert_phase(&mut m, n, &key, &ins);
    let hits = cg_find_hit_phase(&m, n, meas, &key, &get);
    let miss_hits = cg_find_miss_phase(&m, n, meas, &key, &get);

    assert_eq!(
        hits, meas,
        "positive phase: expected {meas} hits, got {hits}"
    );
    assert_eq!(
        miss_hits, 0,
        "negative phase: expected 0 hits, got {miss_hits}"
    );
    let stride = hit_stride(n, meas);
    let mut k = 0u64;
    for _ in 0..meas {
        assert!(value_ok(&m, key(k % n)), "wrong value");
        k = k.wrapping_add(stride);
    }
    println!(
        "built n={n} meas={meas} find_hits={hits} find_miss_hits={miss_hits} keys={}",
        if random { "random" } else { "seq" }
    );
}

macro_rules! run_impl {
    ($krate:ident) => {{
        type M = $krate::DashExtendibleHashMap<
            u64,
            u64,
            $krate::PoolAllocator<u64, u64>,
            foldhash::fast::FixedState,
        >;
        run(
            |n| {
                let pool = (n as usize / 450).max(4096) + 8192;
                M::with_allocator_hasher_and_cap(
                    $krate::PoolAllocator::new(pool),
                    foldhash::fast::FixedState::default(),
                    64,
                )
            },
            |m: &mut M, k| {
                m.insert(k, k & VAL_MASK);
            },
            |m: &M, k| m.get(&k).is_some(),
            |m: &M, k| m.get(&k) == Some(k & VAL_MASK),
        );
    }};
}

fn main() {
    let name = std::env::var("IMPL").expect("set IMPL to dash_base, dash_r, dash_sep or redash");
    match name.as_str() {
        "dash_base" => run_impl!(dash_base),
        "dash_r" => run_impl!(dash_r),
        "dash_sep" => run_impl!(dash_sep),
        "redash" => run_impl!(redash),
        other => panic!("unknown IMPL={other}"),
    }
    println!("impl={name}");
}
