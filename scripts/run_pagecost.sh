#!/usr/bin/env bash
# The page-cost experiment of Section 5.2, in three parts; data/pagecost/ holds the paper's run.
#
#   groups  bench/src/pagecost.rs `groups` for DASH-Base and ReDASH on 4 KB pages and on
#           transparent huge pages at 10^6, 10^7 and 3*10^7 random keys: segments start 2496 B
#           into their page, group A = home buckets 54-63, group B = 22-31, 5 rounds per
#           group. One process per (implementation, size), REPS repetitions, the processes of
#           a repetition in a shuffled order. -> OUT/groups.log
#   thp     the share of each pool arena backed by huge pages (pagecost `thp`) at 10^7 and
#           3*10^7 keys, before and after the grid -> OUT/thp_coverage_{before,after}.log
#   grid    five_way_bench built with the feature thp: DASH-Base and ReDASH with and without
#           huge pages, random keys, nine sizes, 3 processes x 7 repetitions
#           (scripts/run_grid.sh) -> OUT/thp_grid/
#
#   scripts/run_pagecost.sh OUT
#   python3 scripts/pagecost.py OUT
#
# Arguments: OUT, the output directory (must not exist).
# Env: PIN_CPU (default 2), REPS (default 21). Needs transparent huge pages in "madvise" mode
# (/sys/kernel/mm/transparent_hugepage/enabled), as measured: only the huge-page pools request
# huge pages, so the 4 KB controls stay on 4 KB pages. The grid takes hours.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT="${1:?usage: scripts/run_pagecost.sh OUT_DIR}"
PIN_CPU="${PIN_CPU:-2}"; REPS="${REPS:-21}"
IMPLS=(redash dash_base redash_thp dash_base_thp)
[ -e "$OUT" ] && { echo "refusing: $OUT exists"; exit 1; }
grep -q '\[madvise\]' /sys/kernel/mm/transparent_hugepage/enabled ||
    { echo "transparent huge pages must be in madvise mode"; exit 1; }
mkdir -p "$OUT"
cargo build --release --locked -p redash-bench --bin pagecost --features pagecost
B=target/release/pagecost
{ echo "started $(date -Is)"; echo "pinned cpu $PIN_CPU; repetitions $REPS"
  echo "THP enabled: $(cat /sys/kernel/mm/transparent_hugepage/enabled)"
  echo "THP defrag: $(cat /sys/kernel/mm/transparent_hugepage/defrag)"
  lscpu | grep -E 'Model name|L3'; rustc -V; sha256sum "$B"; } > "$OUT/manifest.txt"

# Part 1: cross-page vs same-page groups.
for r in $(seq 1 "$REPS"); do
  for n in 1000000 10000000 30000000; do
    for impl in "${IMPLS[@]}"; do echo "$impl $n"; done
  done | shuf --random-source=<(yes "$r") | while read -r impl n; do
    taskset -c "$PIN_CPU" "$B" groups "$impl" "$n" 5 2496 54-63 22-31 >> "$OUT/groups.log" 2>> "$OUT/groups.err"
  done
done
echo "groups finished $(date -Is)" >> "$OUT/manifest.txt"

# Parts 2 and 3: huge-page coverage around the grid.
coverage() {
  for impl in "${IMPLS[@]}"; do
    for n in 10000000 30000000; do taskset -c "$PIN_CPU" "$B" thp "$impl" "$n"; done
  done > "$OUT/thp_coverage_$1.log"
}
coverage before
VARIANTS=dash_base,redash,dash_base__thp,redash__thp FEATURES=thp KEYMODES=random PIN_CPU="$PIN_CPU" \
  SIZES="100000 300000 600000 1000000 3000000 10000000 13000000 16000000 30000000" \
  scripts/run_grid.sh "$OUT/thp_grid"
coverage after
echo "finished $(date -Is)" >> "$OUT/manifest.txt"
