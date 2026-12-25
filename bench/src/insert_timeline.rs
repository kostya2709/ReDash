// Per-insert latency timeline, Rust side (Table 4). Protocol shared with
// insert-timeline-abseil/tl_abseil.cpp; see README.md. One process = one (arm, n, keys) cell.
//
// Usage: tl_rust ARM      ARM = dash_base | redash | hashbrown | hashbrown_reserved
// dash_base = crate dash-base, redash = crate redash (the implementations of the chain benchmark).
// Env:   KEYS=seq|random (default seq), PIN_CPU (default 2), WARM=1|0 (default 1),
//        CHECKPOINTS (default 1000000,10000000,30000000; N = the last one),
//        OUT=prefix (writes PREFIX.cyc.u32, PREFIX.events.csv, PREFIX.summary.json)
//
// Order inside the process:
//   1. pin + 200 ms spin; ns/cycle calibration (10 ms vs CLOCK_MONOTONIC); timer floor.
//   2. key arrays (inserts 0..N, misses N..N+1e6) + per-op u32 cycle array allocated, touched.
//   3. WARM=1: glibc heap warmed (mallopt M_MMAP_MAX=0, M_TRIM_THRESHOLD=INT_MAX, then
//      malloc(W), malloc(64) guard, memset, free(W); W = 128 B * N + 128 MiB), so later heap allocations of the
//      map (Abseil/hashbrown backing arrays, DASH directory and pool) land on faulted pages.
//   4. One growth run from empty to N, each insert bracketed alone (lfence;rdtsc .. rdtscp;lfence).
//      Event polling (capacity / segment count / global depth) is outside the bracket.
//      At each checkpoint the run pauses (outside any insert bracket): 1e6 find hit (present
//      keys of the prefix, shuffled), 1e6 find miss, each one timed pass, then untimed checks.
//      Minor faults during the inserts only (find pauses excluded) are recorded per checkpoint.
//   5. Final untimed check of all N values. Then a batch growth run (no per-op timer) with wall
//      time to each checkpoint = total build time.
use foldhash::fast::FixedState;
use std::io::Write;

const KEY_SEED: u64 = 0x243F_6A88_85A3_08D3;
const VAL_MASK: u64 = (1u64 << 47) - 1;
const LOOKUPS: u64 = 1_000_000;

#[inline(always)]
fn splitmix64(x: u64) -> u64 {
    let mut z = x.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(KEY_SEED);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}
#[inline(always)]
fn key_of(random: bool, i: u64) -> u64 {
    if random {
        splitmix64(i)
    } else {
        i
    }
}
#[inline(always)]
fn val_of(k: u64) -> u64 {
    k & VAL_MASK
}

/// Fisher-Yates over the n present keys, xorshift seeded 0xD6E8FEB86659FD93 ^ n (as five_way_bench).
fn shuffled(ins: &[u64]) -> Vec<u64> {
    let mut v = ins.to_vec();
    let mut s = 0xD6E8_FEB8_6659_FD93u64 ^ (ins.len() as u64);
    for i in (1..v.len()).rev() {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        v.swap(i, (s % (i as u64 + 1)) as usize);
    }
    v
}

#[inline(always)]
fn cyc_start() -> u64 {
    let (lo, hi): (u32, u32);
    unsafe {
        std::arch::asm!("lfence", "rdtsc", out("eax") lo, out("edx") hi, options(nostack));
    }
    ((hi as u64) << 32) | lo as u64
}
#[inline(always)]
fn cyc_end() -> u64 {
    let (lo, hi): (u32, u32);
    unsafe {
        std::arch::asm!("rdtscp", "lfence", out("eax") lo, out("edx") hi, out("ecx") _, options(nostack));
    }
    ((hi as u64) << 32) | lo as u64
}
fn time_ns() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    unsafe {
        libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts);
    }
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}
fn faults() -> (i64, i64) {
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe {
        libc::getrusage(libc::RUSAGE_SELF, &mut ru);
    }
    (ru.ru_minflt, ru.ru_majflt)
}
fn status_kb(field: &str) -> u64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    s.lines()
        .find(|l| l.starts_with(field))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}
fn cur_cpu() -> i32 {
    unsafe { libc::sched_getcpu() }
}

fn pin(cpu: usize) {
    unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        libc::CPU_SET(cpu, &mut set);
        if libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &set) != 0 {
            eprintln!("!! sched_setaffinity({cpu}) failed");
            std::process::exit(3);
        }
        let mut got: libc::cpu_set_t = std::mem::zeroed();
        libc::sched_getaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &mut got);
        if libc::CPU_COUNT(&got) != 1 || !libc::CPU_ISSET(cpu, &got) {
            eprintln!("!! affinity read-back mismatch");
            std::process::exit(3);
        }
    }
    eprintln!("PINNED cpu={cpu} now on cpu {}", cur_cpu());
    let t = std::time::Instant::now();
    let mut x = 0u64;
    while t.elapsed().as_millis() < 200 {
        x = x.wrapping_add(1);
    }
    std::hint::black_box(x);
}

fn warm_heap(bytes: usize) {
    unsafe {
        // glibc: M_TRIM_THRESHOLD=-1, M_MMAP_MAX=-4.
        let ok1 = libc::mallopt(-4, 0);
        let ok2 = libc::mallopt(-1, i32::MAX);
        let p = libc::malloc(bytes) as *mut u8;
        // Guard chunk after the block: the freed block is then not the heap top, so glibc never
        // trims it (M_TRIM_THRESHOLD is an int, max 2 GiB, smaller than W at N=3e7). It goes to
        // the bins and later large allocations are carved from it.
        let guard = libc::malloc(64);
        std::hint::black_box(guard);
        if p.is_null() || ok1 != 1 || ok2 != 1 {
            eprintln!(
                "!! warm_heap failed (mallopt {ok1} {ok2}, p null {})",
                p.is_null()
            );
            std::process::exit(4);
        }
        std::ptr::write_bytes(p, 1, bytes);
        std::hint::black_box(p);
        libc::free(p as *mut libc::c_void);
    }
    eprintln!(
        "WARM heap {} MiB (M_MMAP_MAX=0, M_TRIM_THRESHOLD=INT_MAX, guard chunk)",
        bytes >> 20
    );
}

fn parse_cps() -> Vec<u64> {
    let v: Vec<u64> = std::env::var("CHECKPOINTS")
        .unwrap_or_else(|_| "1000000,10000000,30000000".into())
        .split(',')
        .map(|x| x.trim().parse().expect("CHECKPOINTS"))
        .collect();
    assert!(
        v.windows(2).all(|w| w[0] < w[1]) && !v.is_empty(),
        "CHECKPOINTS must be ascending"
    );
    v
}
fn jlist<T: std::fmt::Display>(v: &[T]) -> String {
    format!(
        "[{}]",
        v.iter()
            .map(|x| x.to_string())
            .collect::<Vec<_>>()
            .join(",")
    )
}

/// One growth run from empty to N = last checkpoint. `state` is polled after every insert,
/// outside the timed bracket; a change in .0 is event kinds.0, a change in .1 is kinds.1.
// One generic driver for every map type; its parameters are the map's operations.
#[allow(clippy::too_many_arguments)]
fn run<M>(
    random: bool,
    cpu: usize,
    warm: bool,
    prefix: &str,
    arm: &str,
    new_map: &dyn Fn(u64) -> M,
    insert: &dyn Fn(&mut M, u64, u64),
    get: &dyn Fn(&M, u64) -> Option<u64>,
    state: &dyn Fn(&M) -> (u64, u64),
    kinds: (&'static str, &'static str),
    struct_bytes: &dyn Fn(&M) -> u64,
    len: &dyn Fn(&M) -> u64,
) {
    let cps = parse_cps();
    let n = *cps.last().unwrap();
    pin(cpu);
    let nspc = {
        let w0 = time_ns();
        let c0 = cyc_start();
        while time_ns() < w0 + 10_000_000 {
            std::hint::spin_loop();
        }
        let c1 = cyc_end();
        let w1 = time_ns();
        (w1 - w0) as f64 / (c1 - c0) as f64
    };
    let mut fl: Vec<u64> = (0..100_000)
        .map(|_| {
            let a = cyc_start();
            let b = cyc_end();
            b - a
        })
        .collect();
    fl.sort_unstable();
    let floor = (fl[0], fl[fl.len() / 2], fl[fl.len() * 99 / 100]);
    eprintln!(
        "ns/cycle {nspc:.4}; TIMER-FLOOR cycles min={} median={} p99={}",
        floor.0, floor.1, floor.2
    );

    let ins: Vec<u64> = (0..n).map(|i| key_of(random, i)).collect();
    // Misses: indices N..N+1e6, never inserted at any checkpoint.
    let misses: Vec<u64> = (0..LOOKUPS).map(|i| key_of(random, n + i)).collect();
    let mut d: Vec<u32> = vec![0u32; n as usize];
    for x in d.iter_mut() {
        unsafe { std::ptr::write_volatile(x, 0) }
    }
    let key_xor = ins
        .iter()
        .fold(0u64, |a, &k| a ^ k.rotate_left((k & 63) as u32));
    let rss_before_warm = status_kb("VmRSS:");
    let warm_bytes = (128 * n as usize) + (128 << 20);
    if warm {
        warm_heap(warm_bytes);
    }

    // ---- per-op timed growth run, paused at each checkpoint for finds ----
    let mut events: Vec<(u64, &'static str, u64, u64)> = Vec::new();
    let (mut hit_ns, mut miss_ns, mut sbytes, mut minflt) = (vec![], vec![], vec![], vec![]);
    let mut m = new_map(n);
    let mut st = state(&m);
    let c0 = cur_cpu();
    let mut migrated = false;
    let mut errors = 0u64;
    let mut flt_ins = 0i64;
    let mut majflt_ins = 0i64;
    let (mut fa, mut ma) = faults();
    let mut ci = 0usize;
    for i in 0..n {
        let k = ins[i as usize];
        let t0 = cyc_start();
        insert(&mut m, k, val_of(k));
        let t1 = cyc_end();
        d[i as usize] = (t1 - t0).min(u32::MAX as u64) as u32;
        let s = state(&m);
        if s.0 != st.0 {
            events.push((i, kinds.0, st.0, s.0));
        }
        if s.1 != st.1 {
            events.push((i, kinds.1, st.1, s.1));
        }
        st = s;
        if i + 1 == cps[ci] {
            let (fb, mb) = faults();
            flt_ins += fb - fa;
            majflt_ins += mb - ma;
            minflt.push(flt_ins);
            let c = i + 1;
            let look = LOOKUPS.min(c) as usize;
            let hits: Vec<u64> = shuffled(&ins[..c as usize])[..look].to_vec();
            let mut sum = 0u64;
            let w0 = time_ns();
            for &k in &hits {
                if let Some(v) = get(&m, k) {
                    sum = sum.wrapping_add(v);
                }
            }
            hit_ns.push((time_ns() - w0) as f64 / look as f64);
            let w0 = time_ns();
            for &k in &misses {
                if let Some(v) = get(&m, k) {
                    sum = sum.wrapping_add(v);
                }
            }
            miss_ns.push((time_ns() - w0) as f64 / LOOKUPS as f64);
            std::hint::black_box(sum);
            for &k in &hits {
                if get(&m, k) != Some(val_of(k)) {
                    errors += 1;
                }
            }
            for &k in &misses {
                if get(&m, k).is_some() {
                    errors += 1;
                }
            }
            if len(&m) != c {
                errors += 1;
            }
            sbytes.push(struct_bytes(&m));
            eprintln!(
                "CHECKPOINT n={c} hit {:.1} ns miss {:.1} ns minflt(inserts so far) {flt_ins}",
                hit_ns[ci], miss_ns[ci]
            );
            ci += 1;
            let f = faults();
            fa = f.0;
            ma = f.1;
        }
    }
    if cur_cpu() != c0 {
        migrated = true;
    }
    for &k in &ins {
        if get(&m, k) != Some(val_of(k)) {
            errors += 1;
        }
    }
    drop(m);

    // ---- batch growth run (no per-op timer): wall time to each checkpoint ----
    let mut m = new_map(n);
    let c1 = cur_cpu();
    let (g0, _) = faults();
    let mut build_ns = vec![];
    let mut ci = 0usize;
    let w0 = time_ns();
    for i in 0..n {
        let k = ins[i as usize];
        insert(&mut m, k, val_of(k));
        if i + 1 == cps[ci] {
            build_ns.push(time_ns() - w0);
            ci += 1;
        }
    }
    let (g1, _) = faults();
    if cur_cpu() != c1 {
        migrated = true;
    }
    if len(&m) != n {
        errors += 1;
    }
    drop(m);
    if errors > 0 {
        eprintln!("!! WRONG VALUE / PHANTOM / LEN errors={errors}");
    }
    if migrated {
        eprintln!("!! MIGRATION");
    }
    let hwm = status_kb("VmHWM:");

    let mut f = std::fs::File::create(format!("{prefix}.cyc.u32")).unwrap();
    let bytes: &[u8] = unsafe { std::slice::from_raw_parts(d.as_ptr() as *const u8, d.len() * 4) };
    f.write_all(bytes).unwrap();
    let mut e = String::from("index,kind,before,after\n");
    for (i, k, a, b) in &events {
        e += &format!("{i},{k},{a},{b}\n");
    }
    std::fs::write(format!("{prefix}.events.csv"), e).unwrap();
    let j = format!(
        "{{\"arm\":\"{arm}\",\"lang\":\"rust\",\"n\":{n},\"keys\":\"{}\",\"warm\":{warm},\"warm_bytes\":{},\
\"ns_per_cycle\":{nspc:.6},\"timer_floor_cycles\":[{},{},{}],\"cpu\":{cpu},\"checkpoints\":{},\
\"insert_minflt_cum\":{},\"insert_majflt\":{majflt_ins},\"batch_minflt\":{},\"build_ns\":{},\
\"find_hit_ns\":{},\"find_miss_ns\":{},\"lookups\":{LOOKUPS},\"struct_bytes\":{},\
\"vmhwm_kb\":{hwm},\"rss_before_warm_kb\":{rss_before_warm},\"errors\":{errors},\
\"migrated\":{migrated},\"key_xor\":{key_xor},\"n_events\":{}}}\n",
        if random { "random" } else { "seq" }, if warm { warm_bytes } else { 0 },
        floor.0, floor.1, floor.2, jlist(&cps), jlist(&minflt), g1 - g0, jlist(&build_ns),
        jlist(&hit_ns.iter().map(|x| format!("{x:.3}")).collect::<Vec<_>>()),
        jlist(&miss_ns.iter().map(|x| format!("{x:.3}")).collect::<Vec<_>>()),
        jlist(&sbytes), events.len());
    std::fs::write(format!("{prefix}.summary.json"), &j).unwrap();
    eprint!("SUMMARY {j}");
    if errors > 0 || migrated {
        std::process::exit(2);
    }
}

macro_rules! dash_arm {
    ($krate:ident, $random:expr, $cpu:expr, $warm:expr, $prefix:expr, $arm:expr) => {{
        type M =
            $krate::DashExtendibleHashMap<u64, u64, $krate::PoolAllocator<u64, u64>, FixedState>;
        let seg = $krate::segment_size_bytes() as u64;
        run::<M>(
            $random,
            $cpu,
            $warm,
            $prefix,
            $arm,
            // Pool and initial directory exactly as five_way_bench chain_trial.
            &|nn| {
                let pc = (nn as usize / 450).max(4096) + 8192;
                M::with_allocator_hasher_and_cap(
                    $krate::PoolAllocator::new(pc),
                    FixedState::default(),
                    64,
                )
            },
            &|m, k, v| {
                m.insert(k, v);
            },
            &|m, k| m.get(&k),
            &|m| (m.segment_count() as u64, m.global_depth() as u64),
            ("split", "dir_double"),
            // Logical bytes: segments * segment size + directory pointers (pool slack excluded).
            &|m| m.segment_count() as u64 * seg + m.directory_size() as u64 * 8,
            &|m| m.len() as u64,
        )
    }};
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() != 2 {
        eprintln!("usage: tl_rust ARM   (env CHECKPOINTS, default 1e6,1e7,3e7)");
        std::process::exit(1);
    }
    let arm = a[1].as_str();
    let random = match std::env::var("KEYS").as_deref() {
        Ok("random") => true,
        Ok("seq") | Err(_) => false,
        Ok(o) => panic!("KEYS={o}"),
    };
    let cpu: usize = std::env::var("PIN_CPU")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2);
    let warm = std::env::var("WARM").map(|v| v != "0").unwrap_or(true);
    let prefix = std::env::var("OUT").unwrap_or_else(|_| arm.to_string());
    eprintln!(
        "ARM {arm} keys={} warm={warm} out={prefix}",
        if random { "random" } else { "seq" }
    );
    type HB = std::collections::HashMap<u64, u64, FixedState>;
    // hashbrown bucket count for a given item capacity (hashbrown's capacity_to_buckets).
    let hb_bytes = |m: &HB| {
        let c = m.capacity() as u64;
        let b = if c < 8 {
            if c < 4 {
                4
            } else {
                8
            }
        } else {
            (c * 8 / 7).next_power_of_two()
        };
        b * 16 + b + 16
    };
    match arm {
        "dash_base" => dash_arm!(dash_base, random, cpu, warm, &prefix, arm),
        "redash" => dash_arm!(redash, random, cpu, warm, &prefix, arm),
        "hashbrown" | "hashbrown_reserved" => {
            let reserve = arm == "hashbrown_reserved";
            run::<HB>(
                random,
                cpu,
                warm,
                &prefix,
                arm,
                &|nn| {
                    if reserve {
                        HB::with_capacity_and_hasher(nn as usize, FixedState::default())
                    } else {
                        HB::with_hasher(FixedState::default())
                    }
                },
                &|m, k, v| {
                    m.insert(k, v);
                },
                &|m, k| m.get(&k).copied(),
                &|m| (m.capacity() as u64, 0),
                ("rehash", "none"),
                &hb_bytes,
                &|m| m.len() as u64,
            )
        }
        _ => {
            eprintln!("unknown arm {arm}");
            std::process::exit(1);
        }
    }
}
