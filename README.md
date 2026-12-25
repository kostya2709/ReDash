# ReDASH: source code and benchmarks

Source code, benchmarks and measurements for the paper *ReDASH: A Cache-Conscious Extendible
Hash Table for DRAM* (Trudy ISP RAS / Proceedings of ISP RAS).

[DASH](https://github.com/baotonglu/dash) (Lu et al., VLDB 2020) is an extendible hash table
designed for persistent memory. ReDASH is a DRAM redesign of it: it stores bucket metadata
separately from the records as one-byte slot tags and splits segments by position. This
repository contains the paper's Rust implementations (Table 1), the benchmarks that
produced its numbers, the raw measurements, and the scripts that recompute the paper's
figures and tables from them.

## Implementations

One crate per implementation of the paper's Table 1 (DASH-Orig, the original C++ code, is not
part of this repository), plus the three intermediate steps between DASH-Naive and DASH-Base
that Table 2 measures. Each crate exports `DashExtendibleHashMap<K, V, A, S>` with `insert`,
`get` and `remove`.

| Crate | Paper | Description (Table 1) |
|---|---|---|
| `crates/dash-naive` | DASH-Naive | Straightforward Rust implementation of DASH for DRAM, without persistence operations, with C++ DASH's placement, displacement and stash-fingerprint filter: scalar fingerprint comparison, reference-counted directory, heap-allocated segments and the SipHash hash function. |
| `crates/dash-naive-simd` | Table 2, row 1 | DASH-Naive with SIMD fingerprint comparison. |
| `crates/dash-naive-simd-rawptr` | Table 2, row 2 | The previous step with a raw-pointer directory and in-place split construction, as in C++ DASH. |
| `crates/dash-naive-simd-rawptr-pool` | Table 2, row 3 | The previous step with a pre-allocated segment pool whose memory is initialised before timing (still SipHash). |
| `crates/dash-base` | DASH-Base | DASH-Naive with SIMD fingerprint comparison and a raw-pointer directory with in-place split construction, as in C++ DASH; a pre-allocated segment pool; FoldHash instead of SipHash. Builds the same table as DASH-Orig under the same hash function. The reference for all ReDASH comparisons. |
| `crates/dash-r` | DASH-R | DASH-Base with 16 cached routing bits per record and recovery of regular records' home buckets during splits, avoiding rehashing while cached routing bits remain; stash records are still rehashed. |
| `crates/dash-sep` | DASH-Sep | DASH-R with metadata stored separately from records; 14 slots. |
| `crates/dash-sep16` | DASH-Sep16 | DASH-Sep with 16 slots per bucket; each segment padded by one cache line. To fit 16 slots the bucket header is re-encoded: the allocation and membership bitmaps become the two 16-bit halves of one 32-bit word (DASH-Sep packs a 4-bit count and two 14-bit bitmaps into it), the count is the population count of the allocation bitmap, and the four stash fingerprints move from fingerprint bytes 14–17 to a field of their own. |
| `crates/redash-2b` | ReDASH-2B | DASH-Sep16 with write-intent prefetch on insertion; an empty-stash test instead of the stash-fingerprint filter; positional split with stash recompaction, overflow going directly to the stash; two-byte slot tags with presence, displacement, eight fingerprint bits and six further hash bits, and home-bucket indices in stash tags. |
| `crates/redash` | ReDASH | ReDASH-2B with one-byte slot tags (membership bit and seven-bit fingerprint), dropping the extra hash bits and stash home indices; a per-segment 64-bit stash bitmap, one bit per regular bucket, instead of the empty-stash test. The final design. |
| `crates/redash-64` | ReDASH-64 | ReDASH with full 64-bit values and no cached routing bits: every split rehashes the keys of the segment. Same segment layout and memory as ReDASH; differs from `crates/redash` only in `src/lib.rs` (`u64` uses the no-op defaults of `RoutingValue`), plus a test of full 64-bit values. |

Every crate marks its segment insert function `#[inline(never)]`: the paper measured all
implementations with this attribute, so that the compiler makes the same inlining decision
at that boundary in all of them.

`dash-base` and `redash` have two optional cargo features, off by default and used only by
the page-cost experiment of Section 5.2: `thp` (`PoolAllocator::with_options` can place the
segment pool on 2 MB transparent huge pages) and `pagetest` (segments at a chosen offset within
their 4 KB page, and `DashExtendibleHashMap::locate`, which reports where a record's slot tag
and record lie). The default build contains neither.

**Values must fit in 48 bits** in DASH-R, DASH-Sep, DASH-Sep16, ReDASH-2B and ReDASH, because
they keep 16 cached hash bits in the upper 16 bits of each value (paper, Section 3.3). This
covers pointers on x86-64 and ARM64 Linux and integers below 2^48. DASH-Naive to DASH-Base and
ReDASH-64 store full 64-bit values. The benchmarks use values below 2^47.

## Build and test

Requires a stable Rust toolchain (the paper used rustc 1.95.0) on x86-64 Linux: the SIMD
implementations use SSE2 intrinsics and the benchmarks read the time-stamp counter.

```sh
cargo test --release --locked     # every crate, including the shared suite in testsuite/
cargo build --release --locked    # crates and benchmarks
```

The workspace sets the build configuration of the paper's measurements: fat LTO and one
codegen unit (`Cargo.toml`), and `target-cpu=native` (`.cargo/config.toml`).

`testsuite/` is a correctness suite that every crate runs (insertion, lookup, removal,
duplicates, splits, directory doubling, sequential, random and structured keys, a randomised
comparison with a reference map, structural validation); the crates add their own tests.

## Paper results: command, data, script

`data/` holds the raw measurements of the published runs ([data/README.md](data/README.md));
the scripts recompute every value the paper reports from them:

```sh
python3 scripts/paper_numbers.py              # all numbers below (--keys seq: sequential keys)
python3 scripts/make_figures.py               # figures/fig*.png, *.pdf (needs matplotlib)
```

| Paper | Benchmark (`bench/`) | Run with | Data | Computed by |
|---|---|---|---|---|
| Fig. 1, Fig. 9 (§5.1), Fig. 10 (§5.2), Fig. 13 (§5.3), Tables 2–3 (§5.4), split time in §3.6 | `five_way_bench` | `scripts/run_grid.sh` | `chain/` | `paper_numbers.py`, `make_figures.py` |
| §5.1: ReDASH-64 (full 64-bit values, splits rehash) | `five_way_bench` (`redash_64`) | `run_grid.sh` with `VARIANTS=dash_base,redash,redash_64` | `redash64/` | `paper_numbers.py` |
| Fig. 11 (§4.3, §5.2): cache simulation | `cg_lookup` under Callgrind | `scripts/run_callgrind.py` | `callgrind/` | `paper_numbers.py`, `make_figures.py` |
| Fig. 12 (§5.2): capacity on a fine size grid | `five_way_bench` | `run_grid.sh` with `SIZES` = the twelve sizes of `finegrid/manifest.txt` | `finegrid/` | `paper_numbers.py`, `make_figures.py` |
| §4.2 (huge-page coverage), §5.2 (cross-page cost, huge pages) | `pagecost`, `five_way_bench --features thp` | `scripts/run_pagecost.sh` | `pagecost/` | `scripts/pagecost.py`, `paper_numbers.py` |
| §5.3: string keys | `strkey_bench` | `BENCH=strkey_bench scripts/run_grid.sh` | `strkey/` | `paper_numbers.py` |
| Fig. 14 (§5.5): hash functions | `five_way_bench` (`dash_base__sip`, `__murmur`, `__ahash`, `__fx`) | `run_grid.sh` with `VARIANTS` | `hashers/`, `hashers_murmur/` | `paper_numbers.py`, `make_figures.py` |
| Fig. 15 (§5.5): split time per hash function | `five_way_bench` (`dash_base__*`, `redash__*`) | `run_grid.sh` with `VARIANTS` | `hashers_split/` | `paper_numbers.py`, `make_figures.py` |
| §5.5: structured key families (FxHash: one insertion can trigger a long chain of splits) | `key_families` | see below | `key_families/` | `paper_numbers.py` |
| Fig. 16 (§5.6): Dragonfly's Dashtable | `dragonfly/dashtable_bench`, `dragonfly_rust` | `bench/dragonfly/build.sh`, `scripts/run_dragonfly.sh` | `dragonfly/` | `paper_numbers.py`, `make_figures.py` |
| Table 4 (§5.6): Abseil `flat_hash_map` | `tl_rust`, `insert-timeline-abseil/tl_abseil` | `scripts/run_timeline.sh` | `insert_timeline/` | `scripts/timeline_analysis.py`, `paper_numbers.py` |

## Benchmarks

**Workload.** Keys and values are 64-bit integers. The i-th key is SplitMix64 of i with a
fixed seed (`KEYS=random`), or i itself (`KEYS=seq`). All keys are generated before timing.
Positive lookups visit all inserted keys in a shuffled order; negative lookups use generated
keys that were never inserted. After the timed lookups, every inserted key is checked to
return exactly its value and every absent key to be absent.

**Measurement.** All implementations are built into one executable and measured in the same
benchmark process, pinned to one CPU. A process runs 7 repetitions; in each, every
implementation runs once, in an order shuffled per repetition. Insertion latency is the mean
time per insertion between two table sizes, splits included; split time is the median latency
of the insertions that split a segment. The pool-based implementations take segments from a
pre-allocated pool whose memory is initialised before timing (`DASH_STRICT_POOL=1` aborts the
run if a pool runs out). **Each latency value from this benchmark is the median of 21 measurements:
3 processes × 7 repetitions.** The other experiments (Table 4, cache simulation, page cost,
structured keys) state their own protocols below. For split time, it is the median of the per-repetition split
medians, skipping repetitions without a split. A row of Tables 2 and 3 is the median over the
six table sizes of the change relative to the preceding row.

```sh
# The paper's protocol: 3 processes x 7 repetitions, random and sequential keys, six sizes
# up to 3*10^7 keys. Takes many hours on an otherwise idle machine (the paper's had 15 GiB RAM).
scripts/run_grid.sh results/chain
# String keys
BENCH=strkey_bench scripts/run_grid.sh results/strkey
# Hash functions (Fig. 14)
VARIANTS=dash_base,dash_base__sip,dash_base__murmur,dash_base__ahash,dash_base__fx \
    KEYMODES=random scripts/run_grid.sh results/hashers
# ReDASH-64 (Section 5.1), with DASH-Base and ReDASH in the same executable
VARIANTS=dash_base,redash,redash_64 scripts/run_grid.sh results/redash64
# A quick look (about a minute): small sizes, one process, two repetitions
SIZES="100000 300000" RUNS=2 PROCESSES=1 scripts/run_grid.sh results/quick
# One process; VARIANTS selects implementations (default: the ten crates)
KEYS=random RUNS=7 PROCESS=1 PERRUN_OUT=p1.perrun.csv VARIANTS=dash_base,redash \
    ./target/release/five_way_bench 100000 1000000 > p1.csv
```

Implementation names for `VARIANTS`: the crate names with underscores (`dash_naive`, …,
`redash_2b`, `redash`, and `redash_64`, which is not in the default list); the hash-function
variants `dash_base__sip`, `dash_base__murmur` (the hash function of C++ DASH),
`dash_base__ahash`, `dash_base__fx`, `redash__sip`, `redash__murmur`; and, built with
`--features thp`, `dash_base__thp` and `redash__thp`.

**Cache simulation (Fig. 11).** `scripts/run_callgrind.py OUT` builds `cg_lookup` for
x86-64-v3 and runs one Callgrind process per size, implementation, key type and phase, with
events collected only inside the timed lookup phase (200,000 lookups) and a simulated 48 KiB
first-level data cache and 16 MiB last-level cache; the script's documentation gives the exact
Valgrind command. Positive lookups walk the inserted keys with a fixed odd stride rather than in shuffled order, so that
the simulated phase needs no permutation array; with random keys this order is still unrelated to
the table layout. It needs Valgrind (the paper used 3.22.0).

**Page cost (§4.2, §5.2).** `scripts/run_pagecost.sh OUT` times positive lookups of two groups
of keys with the same memory footprint, one whose slot tags and records share a 4 KB page and
one whose do not, on 4 KB and on transparent huge pages; measures how much of the segment pool
huge pages back; and runs the chain benchmark with and without huge pages for DASH-Base and
ReDASH. `python3 scripts/pagecost.py OUT` summarises it. Needs transparent huge pages set to
`madvise`, as measured.

**Structured key families (§5.5).** One deterministic run builds DASH-Base with FoldHash,
SipHash, MurmurHash, AHash and FxHash, and ReDASH with FoldHash, SipHash and MurmurHash, for six
key families at 10^6 and 10^7 keys, and records the table's structure (segments, splits, load
factor, bucket fill) and whether insertion succeeded. The paper's run was built for x86-64-v3:

```sh
RUSTFLAGS="-C target-cpu=x86-64-v3" cargo build --release --locked -p redash-bench \
    --bin key_families --target-dir target/x86-64-v3
target/x86-64-v3/release/key_families 1000000 10000000 > key_families.csv
```

**Dragonfly (Fig. 16).** `bench/dragonfly/build.sh` downloads Dragonfly at the commit the paper
used (`db656d4`) and builds the driver `dashtable_bench.cc` against its unmodified Dashtable
headers, together with `dragonfly_rust` (DASH-Base and ReDASH, with XXH3 and with FoldHash);
`scripts/run_dragonfly.sh OUT` runs the eight implementations as separate processes, 3 rounds ×
7 repetitions per size. Needs g++ (the paper used 15.2) and the system's xxHash library
(`libxxhash0`). Dragonfly is source-available, not open-source; no Dragonfly code is part of
this repository (see [NOTICE](NOTICE)).

**Abseil (Table 4).** Clone [abseil-cpp](https://github.com/abseil/abseil-cpp) (the paper used
commit `dee6c628`), then

```sh
ABSL=/path/to/abseil-cpp bench/insert-timeline-abseil/build.sh
ABSEIL_BIN=bench/insert-timeline-abseil/build/tl_abseil scripts/run_timeline.sh results/timeline
python3 scripts/timeline_analysis.py extract results/timeline results/timeline   # needs numpy
python3 scripts/timeline_analysis.py table4 results/timeline
```

The longest insertion of Table 4 excludes isolated operating-system stalls: an insertion that
causes no growth event and takes over 5 µs (`timeline_analysis.py` documents the rule).

**Fresh runs are not the published runs.** Results depend on the processor, the memory
system, the virtualisation layer and the build; neither the direction nor the size of a
difference is guaranteed to match the paper on other hardware. Rebuilt timings can differ from
the paper by a few percent with the compiler version and code placement.

## Measurement machine

| | |
|---|---|
| CPU | Intel Xeon Processor (Ice Lake), KVM guest; 8 vCPUs (4 cores × 2 threads); benchmark pinned to one, no other workload started on its sibling |
| Caches | L1d 256 KiB (8×), L2 16 MiB (4×), L3 16 MiB, as reported by the guest |
| RAM | 15 GiB |
| OS | Ubuntu 26.04.1, Linux 7.0.0-44 |
| Toolchain | rustc 1.95.0; release, fat LTO, one codegen unit, `target-cpu=native`; C++: g++ 15.2, `-O3 -march=native -DNDEBUG` |

The cache simulation (Fig. 11) and the structured-key suite (§5.5), which do not measure time,
ran on a separate x86-64 host (Linux under WSL2; rustc 1.94.0 for the key-family run).

## Names in the published data

The data files use development names; `scripts/redash_data.py` maps them to the crate names:

| Paper | Crate | Name in `data/` |
|---|---|---|
| DASH-Naive | `dash-naive` | `dash_naive_tn` |
| Table 2, row 1 | `dash-naive-simd` | `dash_naive_simd_tn` |
| Table 2, row 2 | `dash-naive-simd-rawptr` | `dash_naive_simd_rawptr_tn` |
| Table 2, row 3 | `dash-naive-simd-rawptr-pool` | `dash_naive_simd_rawptr_pool_tn` |
| DASH-Base | `dash-base` | `dash_base_tn`; `dash_base` in `hashers/`, `hashers_murmur/` (see data/README.md), `insert_timeline/` and `redash64/`; `dash_base_tn_xxh3` (with XXH3) in `dragonfly/`; `dash_base_tn_thp` (huge pages) in `pagecost/thp_grid/`; `base`, `base_thp` in `pagecost/groups.log` |
| DASH-R | `dash-r` | `dash_r_tn` |
| DASH-Sep | `dash-sep` | `dash_sep_tn` |
| DASH-Sep16 | `dash-sep16` | `dash_sep16_tn` |
| ReDASH-2B | `redash-2b` | `redash_2b_tn` |
| ReDASH | `redash` | `redash_sb64_tn`; `redash` in `insert_timeline/` and `redash64/`; `redash_sb64_tn_xxh3` (with XXH3) in `dragonfly/`; `redash_sb64_tn_thp` (huge pages) in `pagecost/thp_grid/`; `redash`, `redash_thp` in `pagecost/groups.log` |
| ReDASH-64 | `redash-64` | `redash_64` (in `redash64/`) |

## Repository layout

```
crates/      one crate per implementation
testsuite/   shared correctness suite
bench/       benchmarks (x86-64 Linux); insert-timeline-abseil/ is the C++ side of Table 4,
             dragonfly/ the C++ side of Fig. 16
data/        measurements of the published runs
scripts/     analysis, figures and run scripts
```

## License

MIT; see [LICENSE](LICENSE). To cite this repository, use [CITATION.cff](CITATION.cff)
(GitHub's "Cite this repository" button).

## Attribution

The implementations are a Rust reimplementation of the DASH design and follow the structure
of the original C++ implementation (MIT License, © 2019 Baotong Lu, Xiangpeng Hao, Tianzheng
Wang); see [NOTICE](NOTICE).
