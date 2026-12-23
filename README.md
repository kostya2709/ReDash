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

The crates are the measured sources after a cleanup that does not change behaviour: comments
rewritten, code formatted with rustfmt, and unused code, unused imports and debug-only switches
removed. Package and crate names differ from the measured ones. For every implementation, 10^5
and 10^6 sequential and random keys produce the same table with these crates as with the
measured sources: the same splits and directory doublings, the same bucket fill, the same
bucket for every sampled key and the same lookup results (for ReDASH-2B and ReDASH, the same
contents of every slot).
Every crate marks its segment insert function
`#[inline(never)]`: the paper measured all implementations with this attribute, so that the
compiler makes the same inlining decision at that boundary in all of them.

**Values must fit in 48 bits** in DASH-R and every later implementation, because they keep 16
cached hash bits in the upper 16 bits of each value (paper, Section 3.3). This covers pointers
on x86-64 and ARM64 Linux and integers below 2^48. DASH-Naive to DASH-Base store full 64-bit
values. The benchmarks use values below 2^47.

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

## Benchmarks (`bench/`)

| Executable | Paper | Measures |
|---|---|---|
| `five_way_bench` | Figs. 1, 9, 10, 13–16; Tables 2, 3 | insertion, positive lookup, negative lookup and split time of every crate with 64-bit integer keys; DASH-Base and ReDASH with other hash functions |
| `strkey_bench` | Section 5.3 | the same for DASH-Base, ReDASH-2B and ReDASH with 16- and 32-byte string keys stored outside the table |
| `tl_rust`, `insert-timeline-abseil/tl_abseil` | Table 4 | the latency of every insertion while one table grows to 3·10^7 keys, and lookups at 10^6, 10^7 and 3·10^7 keys, for DASH-Base, ReDASH and Abseil's `flat_hash_map` |

These executables differ from the ones that produced `data/` in the list of implementations
they contain (the published executables also contained development variants) and in reading
the process index from `PROCESS`; the measurement code is the same. The AHash and FxHash
variants of DASH-Base (`hashers/`) were measured with an earlier build of `five_way_bench`;
the ones here use the same seeds.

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
run if a pool runs out). **Each value in the paper is the median of 21 measurements:
3 processes × 7 repetitions.**

```sh
# The paper's protocol: 3 processes x 7 repetitions, random and sequential keys, six sizes
# up to 3*10^7 keys. Takes many hours on an otherwise idle machine (the paper's had 15 GiB RAM).
scripts/run_grid.sh results/chain
# String keys
BENCH=strkey_bench scripts/run_grid.sh results/strkey
# A quick look (about a minute): small sizes, one process, two repetitions
SIZES="100000 300000" RUNS=2 PROCESSES=1 scripts/run_grid.sh results/quick
# One process; VARIANTS selects implementations (default: the ten crates)
KEYS=random RUNS=7 PROCESS=1 PERRUN_OUT=p1.perrun.csv VARIANTS=dash_base,redash \
    ./target/release/five_way_bench 100000 1000000 > p1.csv
```

Implementation names for `VARIANTS`: the crate names with underscores (`dash_naive`, …,
`redash_2b`, `redash`), and the hash-function variants `dash_base__sip`, `dash_base__murmur`
(the hash function of C++ DASH), `dash_base__ahash`, `dash_base__fx`, `redash__sip`,
`redash__murmur`.

Table 4 also needs the Abseil side: clone [abseil-cpp](https://github.com/abseil/abseil-cpp)
(the paper used commit `dee6c628`), then

```sh
ABSL=/path/to/abseil-cpp bench/insert-timeline-abseil/build.sh
ABSEIL_BIN=bench/insert-timeline-abseil/build/tl_abseil scripts/run_timeline.sh results/timeline
```

**Fresh runs are not the published runs.** Results depend on the processor, the memory
system, the virtualisation layer and the build; neither the direction nor the size of a
difference is guaranteed to match the paper on other hardware.

## Measurement machine

| | |
|---|---|
| CPU | Intel Xeon Processor (Ice Lake), KVM guest; 8 vCPUs (4 cores × 2 threads); benchmark pinned to one, no other workload started on its sibling |
| Caches | L1d 256 KiB (8×), L2 16 MiB (4×), L3 16 MiB, as reported by the guest |
| RAM | 15 GiB |
| OS | Ubuntu 26.04.1, Linux 7.0.0-44 |
| Toolchain | rustc 1.95.0; release, fat LTO, one codegen unit, `target-cpu=native`; Abseil side: g++ 15.2, `-O3 -march=native -DNDEBUG` |

The cache simulation (Figs. 11–12) ran under Cachegrind on a separate x86-64 host.

## Regenerating the paper's numbers and figures

`data/` holds the raw measurements of the published runs (see [data/README.md](data/README.md)).

```sh
python3 scripts/paper_numbers.py                 # Figs. 1, 9-17, Tables 2-4, Section 5.3
python3 scripts/paper_numbers.py --keys seq      # the same with sequential keys
python3 scripts/make_figures.py                  # figures/*.png, *.pdf (needs matplotlib)
```

`paper_numbers.py` prints the values the paper reports from these runs, using the paper's
estimator (`scripts/redash_data.py`): the median of the 21 measurements of an implementation
and size; for split time, the median of the per-repetition split medians, skipping
repetitions without a split. A row of Tables 2 and 3 gives the median over the six table
sizes of the change relative to the preceding row. The longest-insertion row of Table 4 needs
the per-insertion traces, which are not included (see data/README.md).

## Names in the published data

The data files use development names:

| Paper | Crate | Name in `data/` |
|---|---|---|
| DASH-Naive | `dash-naive` | `dash_naive_tn` |
| Table 2, row 1 | `dash-naive-simd` | `dash_naive_simd_tn` |
| Table 2, row 2 | `dash-naive-simd-rawptr` | `dash_naive_simd_rawptr_tn` |
| Table 2, row 3 | `dash-naive-simd-rawptr-pool` | `dash_naive_simd_rawptr_pool_tn` |
| DASH-Base | `dash-base` | `dash_base_tn`; `dash_base` in `hashers/`, `hashers_murmur/` (see data/README.md) and `insert_timeline/` |
| DASH-R | `dash-r` | `dash_r_tn` |
| DASH-Sep | `dash-sep` | `dash_sep_tn` |
| DASH-Sep16 | `dash-sep16` | `dash_sep16_tn` |
| ReDASH-2B | `redash-2b` | `redash_2b_tn` |
| ReDASH | `redash` | `redash_sb64_tn`; `redash` in `insert_timeline/`; `redash_sb64_tn_xxh3` (with XXH3) in `dragonfly/` |

## Repository layout

```
crates/      one crate per implementation
testsuite/   shared correctness suite
bench/       benchmarks (x86-64 Linux); insert-timeline-abseil/ is the C++ side of Table 4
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
