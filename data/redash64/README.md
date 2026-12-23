# ReDASH-64 (Section 5.1)

ReDASH-64 (`crates/redash-64`, `redash_64` in these files) against ReDASH (`redash`) and
DASH-Base (`dash_base`). All rows come from one run: the three implementations were built into
one `five_way_bench` executable and measured interleaved in every repetition, on one pinned
CPU of the Intel Ice Lake virtual machine of the other timings.

- Sizes 10^5, 3·10^5, 10^6, 3·10^6, 10^7, 3·10^7; random and sequential keys.
- 3 benchmark processes × 7 repetitions per key type; every value is the median of these 21
  measurements (`scripts/redash_data.py`). File formats are those of `chain/` (see
  `data/README.md`).
- `mem_stats_random.csv`, `mem_stats_seq.csv`: segment size, segment count, directory size
  and bytes per record of the table built at each size.
- `probe_start.txt`, `probe_end.txt`: a short noise check before and after the run.
- `manifest.txt`: how the run was made.

The run measured a fourth implementation in the same executable that the paper does not use;
its rows are left out, as are the benchmark logs (`*.err`), which list it.

`python3 scripts/paper_numbers.py` prints the Section 5.1 numbers from these files.
