# Published measurements

Raw output of the runs behind the paper's figures and tables. All timings come from one
Intel Ice Lake virtual machine (see the main README); `scripts/paper_numbers.py` and
`scripts/make_figures.py` read these files.

| Directory | Paper | Benchmark | Implementations | Sizes |
|---|---|---|---|---|
| `chain/` | Figs. 1, 9, 10, 14; Tables 2, 3 | `five_way_bench` | all crates of this repository | 6 |
| `finegrid/` | Fig. 13 | `five_way_bench` (same executable as `chain/`) | DASH-Base, DASH-Sep, DASH-Sep16, ReDASH | 12 |
| `hashers/` | Fig. 15 (SipHash, AHash, FxHash) | `five_way_bench` | DASH-Base with four hash functions | 6 |
| `hashers_murmur/` | Fig. 15 (MurmurHash) | `five_way_bench` | DASH-Base with FoldHash and MurmurHash | 6 |
| `hashers_split/` | Fig. 16 | `five_way_bench` | DASH-Base and ReDASH with FoldHash, SipHash, MurmurHash | 6 |
| `strkey/` | Section 5.3 | `strkey_bench` | DASH-Base, ReDASH-2B, ReDASH | 6 |
| `callgrind/` | Fig. 11 | `cg_lookup` under Callgrind (`scripts/run_callgrind.py`) | DASH-R, DASH-Sep, DASH-Base, ReDASH | 6 |
| `dragonfly/` | Fig. 17 | Dragonfly comparison (harness not included) | Dashtable, ReDASH | 6 |
| `insert_timeline/` | Table 4 | `tl_rust`, `tl_abseil` | flat_hash_map, DASH-Base, ReDASH (+ Rust HashMap) | up to 3·10^7 |

## Benchmark output (`chain/` to `strkey/`)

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
"Implementations" in the main README maps them to the paper's names and this repository's
crates, and `scripts/redash_data.py` applies that mapping. `chain/` also contains rows for
intermediate implementations measured in the same processes but not used by the paper's
figures and tables, so not included here as crates. `hashers/` and `hashers_murmur/` were
measured with an earlier build of DASH-Base that differs from `crates/dash-base` only by the
absence of the `#[inline(never)]` attribute on `Table::insert`; their rows for DASH-R and for
an earlier ReDASH variant are not used by the paper.

## Other runs

- `callgrind/summary.csv`: Callgrind cache-simulation counts per (implementation, keys, phase, N, repeat) for
  200,000 lookups; the figures use read misses per lookup (`D1mr`, `DLmr` divided by `MEAS`).
- `dragonfly/runs.csv`: one row per process, repetition, implementation and size; the figure
  uses the `prefault` rows (memory initialised before timing) of `dfly_matched` (Dashtable with
  DASH's geometry) and of ReDASH with XXH3 and with FoldHash.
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
- Source snapshots and diffs recorded next to each run; how the crates here relate to the
  measured sources is described in the main README.
- Absolute paths and the host name are redacted in the copied manifests and logs.
