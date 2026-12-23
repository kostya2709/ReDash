// Page-cost experiment (Section 5.2): what does it cost ReDASH that a bucket's slot tags and
// its records can lie on different 4 KB pages, and how much do 2 MB transparent huge pages
// change that? Built only with the feature `pagecost` (cargo features `pagetest` and `thp` of
// dash-base and redash); run by scripts/run_pagecost.sh. One table per process.
//
// pagecost groups IMPL N ROUNDS OFFSET SET_A SET_B
//   Builds a table of N random keys whose segments start OFFSET bytes into a 4 KB page
//   (ArenaOptions::page_offset), then times positive lookups of two groups of keys stored in
//   their home bucket: group A = keys whose home bucket is in SET_A, group B = in SET_B (bucket
//   index ranges such as 54-63 and 22-31). Both groups have the same size (the smaller of the
//   two, at most 2,000,000 keys), each in its own shuffled order. The groups take turns, A then
//   B in even rounds and B then A in odd rounds, ROUNDS passes each.
//   With OFFSET 2496 the paper's sets select buckets of equal memory footprint and equal slot-tag
//   line structure that differ in one respect: in ReDASH, the slot tags and records of SET_A's
//   buckets share a page and those of SET_B's buckets do not. In DASH-Base, whose metadata is
//   inside the bucket, both groups share a page (the control).
//   Output: one line of key=value pairs: the share of each group's keys whose metadata and
//   value share a page (a_samepage, b_samepage), the group size, the fastest and the median
//   pass of each group in ns per lookup (same_ns_min, same_ns_med = group A; cross_ns_min,
//   cross_ns_med = group B), the placement of all keys (home, neighbour, stash counts and a
//   digest of every key's bucket and offset in its segment, which must not depend on the page
//   offset or the page size), and the process's AnonHugePages.
//
// pagecost thp IMPL N
//   Builds a table of N random keys and reports how much of the pool arena (the largest
//   anonymous mapping of the process) is backed by huge pages: arena_kb, anon_huge_kb.
//
// IMPL: dash_base, redash (4 KB pages) or dash_base_thp, redash_thp (the pool arena advised
// for transparent huge pages). Keys, hash function and pool as in the chain benchmark:
// SplitMix64 keys, FoldHash FixedState, 64 initial segments, a pool of max(N/450, 4096) + 8192
// segments. Run pinned to one CPU (the script uses taskset).

use std::hint::black_box;
use std::time::Instant;

const KEY_SEED: u64 = 0x243F_6A88_85A3_08D3;
const VAL_MASK: u64 = (1u64 << 47) - 1;
const GROUP_MAX: usize = 2_000_000;
const BUCKETS: usize = 64;

fn key_of(i: u64) -> u64 {
    let mut z = i.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(KEY_SEED);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn shuffle(v: &mut [u64], seed: u64) {
    let mut s = seed | 1;
    for i in (1..v.len()).rev() {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        v.swap(i, (s % (i as u64 + 1)) as usize);
    }
}

/// Parse bucket index ranges such as "54-63" or "1,3,5-7" into a membership mask.
fn parse_buckets(spec: &str) -> [bool; BUCKETS] {
    let mut mask = [false; BUCKETS];
    for part in spec.split(',').filter(|p| !p.is_empty()) {
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => (a.parse::<usize>(), b.parse::<usize>()),
            None => (part.parse(), part.parse()),
        };
        let (a, b) = (a.expect("bucket index"), b.expect("bucket index"));
        assert!(
            a <= b && b < BUCKETS,
            "bucket range {part} outside 0..{BUCKETS}"
        );
        mask[a..=b].iter_mut().for_each(|m| *m = true);
    }
    mask
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

/// AnonHugePages of the whole process, kB.
fn process_anon_huge_kb() -> i64 {
    std::fs::read_to_string("/proc/self/smaps_rollup")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("AnonHugePages:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse().ok())
        })
        .unwrap_or(-1)
}

/// (size, AnonHugePages) in kB of the largest anonymous mapping of the process: the pool arena.
fn largest_anonymous_mapping_kb() -> (u64, u64) {
    let smaps = std::fs::read_to_string("/proc/self/smaps").unwrap_or_default();
    let (mut best_size, mut best_huge) = (0u64, 0u64);
    let (mut size, mut huge, mut anonymous) = (0u64, 0u64, false);
    for line in smaps.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        // A mapping header: "start-end perms offset dev inode [path]".
        if fields.first().is_some_and(|f| f.contains('-')) && fields.len() >= 5 {
            if anonymous && size > best_size {
                (best_size, best_huge) = (size, huge);
            }
            (size, huge) = (0, 0);
            // No backing file: no path, or a pseudo-path such as [heap].
            anonymous = fields.len() == 5 || (fields.len() == 6 && fields[5].starts_with('['));
        } else if fields.first() == Some(&"Size:") {
            size = fields[1].parse().unwrap_or(0);
        } else if fields.first() == Some(&"AnonHugePages:") {
            huge = fields[1].parse().unwrap_or(0);
        }
    }
    if anonymous && size > best_size {
        (best_size, best_huge) = (size, huge);
    }
    (best_size, best_huge)
}

macro_rules! implementation {
    ($module:ident, $krate:ident, $huge_pages:expr) => {
        mod $module {
            use super::*;
            use ::$krate::{ArenaOptions, PoolAllocator, RecordKind};
            type Map =
                ::$krate::DashExtendibleHashMap<u64, u64, PoolAllocator<u64, u64>, foldhash::fast::FixedState>;

            fn build(n: usize, page_offset: Option<usize>) -> (Map, f64) {
                let pool = (n / 450).max(4096) + 8192;
                let options = ArenaOptions { huge_pages: $huge_pages, page_offset };
                let mut m = Map::with_allocator_hasher_and_cap(
                    PoolAllocator::with_options(pool, options),
                    Default::default(),
                    64,
                );
                let t = Instant::now();
                for i in 0..n as u64 {
                    let k = key_of(i);
                    m.insert(k, k & VAL_MASK);
                }
                (m, t.elapsed().as_secs_f64() * 1e9 / n as f64)
            }

            /// One timed pass over `keys`: ns per lookup and the sum of the values found.
            fn pass(m: &Map, keys: &[u64]) -> (f64, u64) {
                let t = Instant::now();
                let mut sum = 0u64;
                for k in keys {
                    sum = sum.wrapping_add(black_box(m.get(black_box(k))).unwrap_or(0));
                }
                (t.elapsed().as_secs_f64() * 1e9 / keys.len() as f64, sum)
            }

            pub fn groups(n: usize, rounds: usize, page_offset: usize, set_a: &str, set_b: &str) {
                let (m, build_ns) = build(n, Some(page_offset));
                let (in_a, in_b) = (parse_buckets(set_a), parse_buckets(set_b));
                let mut kinds = [0usize; 3];
                let mut digest = 0xcbf2_9ce4_8422_2325u64;
                let (mut group_a, mut group_b) = (Vec::new(), Vec::new());
                let (mut a_same, mut b_same) = (0usize, 0usize);
                for i in 0..n as u64 {
                    let k = key_of(i);
                    let loc = m.locate(&k).expect("inserted key not found");
                    kinds[loc.kind as usize] += 1;
                    let offset = (loc.value_addr - loc.segment_addr) as u64;
                    for x in [loc.kind as u64, loc.home_bucket as u64, offset] {
                        digest = (digest ^ x).wrapping_mul(0x100_0000_01b3);
                    }
                    if loc.kind != RecordKind::Home {
                        continue;
                    }
                    let same_page = loc.metadata_addr >> 12 == loc.value_addr >> 12;
                    if in_a[loc.home_bucket] {
                        group_a.push(k);
                        a_same += same_page as usize;
                    } else if in_b[loc.home_bucket] {
                        group_b.push(k);
                        b_same += same_page as usize;
                    }
                }
                let a_samepage = a_same as f64 / group_a.len().max(1) as f64;
                let b_samepage = b_same as f64 / group_b.len().max(1) as f64;
                let size = group_a.len().min(group_b.len()).min(GROUP_MAX);
                assert!(size > 0, "a group is empty (A {}, B {})", group_a.len(), group_b.len());
                shuffle(&mut group_a, 0x1234_5678 ^ n as u64);
                shuffle(&mut group_b, 0x8765_4321 ^ n as u64);
                group_a.truncate(size);
                group_b.truncate(size);

                let (mut ta, mut tb, mut checksum) = (Vec::new(), Vec::new(), 0u64);
                for r in 0..rounds {
                    for first_a in [r % 2 == 0, r % 2 != 0] {
                        let (group, times) =
                            if first_a { (&group_a, &mut ta) } else { (&group_b, &mut tb) };
                        let (ns, sum) = pass(&m, group);
                        times.push(ns);
                        checksum = checksum.wrapping_add(sum);
                    }
                }
                for &k in group_a.iter().chain(&group_b) {
                    assert_eq!(m.get(&k), Some(k & VAL_MASK), "wrong value for key {k:#x}");
                }
                let (a_min, b_min) = (ta.iter().cloned().fold(f64::MAX, f64::min),
                                      tb.iter().cloned().fold(f64::MAX, f64::min));
                println!(
                    "pid={} impl={} mode=groups keys=rand n={n} page_off={page_offset} segs={} \
                     build_ns={build_ns:.1} set_a={set_a} set_b={set_b} home={} nbr={} stash={} \
                     a_samepage={a_samepage:.3} b_samepage={b_samepage:.3} group={size} \
                     same_ns_min={a_min:.2} same_ns_med={:.2} cross_ns_min={b_min:.2} \
                     cross_ns_med={:.2} cross_vs_same_pct={:+.2} placement_digest={digest:016x} \
                     anon_huge_kb={} checksum={checksum:x}",
                    std::process::id(),
                    stringify!($module),
                    m.segment_count(),
                    kinds[0],
                    kinds[1],
                    kinds[2],
                    median(&mut ta),
                    median(&mut tb),
                    100.0 * (b_min / a_min - 1.0),
                    process_anon_huge_kb(),
                );
            }

            pub fn thp(n: usize) {
                let (m, build_ns) = build(n, None);
                let (arena_kb, huge_kb) = largest_anonymous_mapping_kb();
                println!(
                    "pid={} impl={} mode=thp keys=rand n={n} segs={} build_ns={build_ns:.1} \
                     arena_kb={arena_kb} anon_huge_kb={huge_kb} huge_share={:.4}",
                    std::process::id(),
                    stringify!($module),
                    m.segment_count(),
                    huge_kb as f64 / arena_kb.max(1) as f64,
                );
            }
        }
    };
}

implementation!(dash_base, dash_base, false);
implementation!(dash_base_thp, dash_base, true);
implementation!(redash, redash, false);
implementation!(redash_thp, redash, true);

fn usage() -> ! {
    eprintln!(
        "usage: pagecost groups IMPL N ROUNDS OFFSET SET_A SET_B\n       pagecost thp IMPL N\n\
         IMPL: dash_base, dash_base_thp, redash, redash_thp"
    );
    std::process::exit(2)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| args.get(i).map(String::as_str).unwrap_or_else(|| usage());
    let number = |i: usize| arg(i).parse::<usize>().unwrap_or_else(|_| usage());
    match (arg(0), arg(1)) {
        ("groups", name) => {
            let (n, rounds, offset, a, b) = (number(2), number(3), number(4), arg(5), arg(6));
            match name {
                "dash_base" => dash_base::groups(n, rounds, offset, a, b),
                "dash_base_thp" => dash_base_thp::groups(n, rounds, offset, a, b),
                "redash" => redash::groups(n, rounds, offset, a, b),
                "redash_thp" => redash_thp::groups(n, rounds, offset, a, b),
                _ => usage(),
            }
        }
        ("thp", name) => match name {
            "dash_base" => dash_base::thp(number(2)),
            "dash_base_thp" => dash_base_thp::thp(number(2)),
            "redash" => redash::thp(number(2)),
            "redash_thp" => redash_thp::thp(number(2)),
            _ => usage(),
        },
        _ => usage(),
    }
}
