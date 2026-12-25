# Published measurements

Raw output of the runs behind the paper's figures and tables. All timings come from one
Intel Ice Lake virtual machine (see the main README); the cache simulation and the
structured-key suite, which do not measure time, ran on a separate host.
`scripts/paper_numbers.py`, `scripts/make_figures.py` and `scripts/pagecost.py` read these
files.

| Directory | Paper | Benchmark | Implementations | Sizes |
|---|---|---|---|---|
| `chain/` | Figs. 1, 9, 10, 13; Tables 2, 3 | `five_way_bench` | all crates except ReDASH-64 (see `redash64/`) | 6 |
| `finegrid/` | Fig. 12 | `five_way_bench` (same executable as `chain/`) | DASH-Base, DASH-Sep, DASH-Sep16, ReDASH | 12 |
| `hashers/` | Fig. 14 (SipHash, AHash, FxHash) | `five_way_bench` | DASH-Base with four hash functions | 6 |
| `hashers_murmur/` | Fig. 14 (MurmurHash) | `five_way_bench` | DASH-Base with FoldHash and MurmurHash | 6 |
| `hashers_split/` | Fig. 15 | `five_way_bench` | DASH-Base and ReDASH with FoldHash, SipHash, MurmurHash | 6 |
| `redash64/` | Section 5.1 (ReDASH-64) | `five_way_bench` | DASH-Base, ReDASH, ReDASH-64 | 6 |
| `strkey/` | Section 5.3 | `strkey_bench` | DASH-Base, ReDASH-2B, ReDASH | 6 |
| `callgrind/` | Fig. 11 | `cg_lookup` under Callgrind (`scripts/run_callgrind.py`) | DASH-R, DASH-Sep, DASH-Base, ReDASH | 6 |
| `dragonfly/` | Fig. 16 | `bench/dragonfly/dashtable_bench`, `dragonfly_rust` (`scripts/run_dragonfly.sh`) | Dashtable, DASH-Base, ReDASH | 6 |
| `pagecost/` | Sections 4.2, 5.2 | `pagecost`, `five_way_bench --features thp` (`scripts/run_pagecost.sh`) | DASH-Base, ReDASH on 4 KB and huge pages | 3; grid 9 |
| `key_families/` | Section 5.5 | `key_families` | DASH-Base (5 hash functions), ReDASH (3) | 2 |
| `insert_timeline/` | Table 4 | `tl_rust`, `tl_abseil` | flat_hash_map, DASH-Base, ReDASH (+ Rust HashMap) | up to 3·10^7 |

## Benchmark output (`chain/` to `strkey/`, `redash64/`, `pagecost/thp_grid/`)

Each directory holds three benchmark processes per key type: `random_p1` … `seq_p3`
(`L16_p*` and `L32_p*` for 16- and 32-byte string keys). Per process:

- `*.perrun.csv`: one row per implementation, size and repetition (7 repetitions per process):
  `variant,n,run,insert_ns,find_hit_ns,find_miss_ns,split_p50_ns,split_count`. Times are ns
  per operation; `split_p50_ns` is the median split latency of that repetition. The paper's
  value for an implementation and size is the median of the 21 rows of the three processes.
- `*.csv`: the benchmark's per-process summary over the 7 repetitions (`_ns` minimum,
  `_max` maximum, `_med` median) and the bucket fill histogram, which must be identical in
  every repetition.
- `*.err`: the benchmark's log (pinning, timer calibration, implementation types, the
  shuffled order of every repetition, per-repetition run time).
- `manifest.txt`: how the run was made (source revision, sizes, toolchain, machine state).
  Manifests and logs number the benchmark processes 1–3 and the repetitions 0–6.

Implementation names in these files are the development names of the crates; the table
"Names in the published data" in the main README maps them to the paper's names and this repository's
crates, and `scripts/redash_data.py` applies that mapping. `chain/` also contains rows for
intermediate implementations measured in the same processes but not used by the paper's
figures and tables, so not included here as crates. `hashers/` and `hashers_murmur/` were
measured with an earlier build of DASH-Base that differs from `crates/dash-base` only by the
absence of the `#[inline(never)]` attribute on `Table::insert`; their rows for DASH-R and for
an earlier ReDASH variant are not used by the paper.

## Other runs

- `callgrind/summary.csv`: Callgrind cache-simulation counts per (implementation, keys, phase,
  N, repeat) for 200,000 lookups; the figures use read misses per lookup (`D1mr`, `DLmr` divided by `MEAS`).
- `dragonfly/runs.csv`: one row per process, repetition, implementation and size (`sweep` is
  the round, 1–3); the figure uses the `prefault` rows (memory initialised before timing) of
  `dfly_matched` (Dashtable with DASH's geometry) and of ReDASH with XXH3 and with FoldHash.
  The recorded manifest's `dragonfly` line gives the revision of the run scripts; the Dragonfly
  source was commit `db656d4`, the commit `bench/dragonfly/build.sh` downloads.
- `pagecost/groups.log`: one line per `pagecost groups` process (21 per implementation and
  size): the fastest of 5 passes over group A (slot tags and records in one 4 KB page) and
  group B (in different pages), `same_ns_min` and `cross_ns_min`, and the placement of both
  groups. The log also holds lines of other modes, which the paper does not use.
  `thp_coverage_{before,after}.csv`: huge-page coverage of the pool arena after the build
  (`ahp_arena_after_build_kb` of `arena_kb`), before and after the grid. `thp_grid/`: the
  chain benchmark with and without huge pages, random keys, nine sizes.
- `key_families/key_families.csv`: one row per key family, implementation, hash function and
  size: segments, splits, load factor, bucket fill, whether the segment pool ran out, wrong
  values, and `status` (`FAILED_PANIC`: insertion failed). `insert_ns_info` is informational
  only (one unpinned run).
- `insert_timeline/`: per process (`_s1` … `_s3`) a `summary.json` (build time, lookups at
  each checkpoint, page faults), a log, `events.csv` (capacity doublings) for the Abseil and
  hashbrown rows, and `slow.csv.gz`: every insertion slower than 1 µs and every insertion that
  caused a growth event (segment split, directory doubling, capacity doubling), with its
  latency in cycles. `scripts/timeline_analysis.py table4` computes Table 4 from these files.

## Left out

- The benchmark executables recorded with each run (≈2–3 MB each); `manifest.txt` gives their
  SHA-256.
- The per-insertion cycle arrays of the insert timeline (`*.cyc.u32.gz`, about 1.6 GB in
  total) and the DASH-Base/ReDASH `events.csv` (≈1.5 MB per process); `slow.csv.gz` keeps the
  part of them that Table 4 uses (`scripts/timeline_analysis.py extract` produced it).
- The raw Callgrind output files per measurement (`*.out`, `*.log`, `*.json`).
- Source snapshots and diffs recorded next to each run.
- Absolute paths and the host name are redacted in the copied manifests and logs.
