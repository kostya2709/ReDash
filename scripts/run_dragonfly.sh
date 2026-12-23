#!/usr/bin/env bash
# The Dragonfly comparison of Fig. 16 (Section 5.6): Dragonfly's Dashtable in Dragonfly's own
# geometry (native, 12 slots) and in DASH's (matched, 14 slots), each with a pre-initialised
# arena (prefault) and with the default allocator (malloc), against DASH-Base and ReDASH with
# XXH3 and with FoldHash; random keys, six sizes. Every measurement is a separate process:
# per round, size and repetition, the eight implementations run in a seeded shuffled order,
# pinned to one CPU. The paper reports, per implementation and size, the median of the 21
# measurements of 3 rounds x 7 repetitions. Writes OUT/runs.csv, OUT/manifest.txt.
#
#   bench/dragonfly/build.sh                  # once: downloads Dragonfly, builds both sides
#   scripts/run_dragonfly.sh OUT
#
# Arguments: OUT, the output directory (must not exist).
# Env: SIZES (default the paper's six), ROUNDS (default 3), RUNS (default 7), PIN_CPU (default 2).
set -euo pipefail
cd "$(dirname "$0")/.."
OUT="${1:?usage: scripts/run_dragonfly.sh OUT_DIR}"
SIZES="${SIZES:-100000 300000 1000000 3000000 10000000 30000000}"
ROUNDS="${ROUNDS:-3}"; RUNS="${RUNS:-7}"; PIN_CPU="${PIN_CPU:-2}"
CXX_BIN=bench/dragonfly/build/dashtable_bench
RUST_BIN=target/release/dragonfly_rust
for b in "$CXX_BIN" "$RUST_BIN"; do
  [ -x "$b" ] || { echo "$b missing: run bench/dragonfly/build.sh"; exit 1; }
done
[ -e "$OUT" ] && { echo "refusing: $OUT exists"; exit 1; }
mkdir -p "$OUT"
export DASH_STRICT_POOL=1
IMPLS=("dfly native prefault" "dfly matched prefault" "dfly native malloc" "dfly matched malloc"
       "rust dash_base_xxh3" "rust redash_xxh3" "rust dash_base" "rust redash")
measure() {  # IMPL N: one measurement of one implementation, prints its CSV line
  local side args
  read -r side args <<< "$1"
  # shellcheck disable=SC2086  # args is a list of arguments
  if [ "$side" = dfly ]; then taskset -c "$PIN_CPU" "$CXX_BIN" $args "$2"
  else taskset -c "$PIN_CPU" "$RUST_BIN" $args "$2"; fi
}
{ echo "started $(date -Is)"; lscpu | grep 'Model name'
  echo "sizes $SIZES; rounds $ROUNDS; repetitions $RUNS; pinned cpu $PIN_CPU"
  echo "hash XXH3_64bits, system libxxhash $(dpkg-query -W -f='${Version}' libxxhash0 2>/dev/null || echo unknown)"
  cat bench/dragonfly/build/flags.txt bench/dragonfly/build/binaries.sha256; } > "$OUT/manifest.txt"

# Pre-flight: every implementation once at 10^4 keys, with an empty error stream.
for impl in "${IMPLS[@]}"; do measure "$impl" 10000 > /dev/null 2>> "$OUT/err.log"; done
[ -s "$OUT/err.log" ] && { echo "pre-flight wrote to stderr, see $OUT/err.log"; exit 1; }

echo "round,run,arm,alloc,n,insert_ns,hit_ns,miss_ns,segments,mem_bytes,load_factor" > "$OUT/runs.csv"
for round in $(seq 1 "$ROUNDS"); do
  for n in $SIZES; do
    for r in $(seq 1 "$RUNS"); do
      order=$(python3 -c "import random; l = list(range(${#IMPLS[@]})); random.Random('dfly-$round-$n-$r').shuffle(l); print(*l)")
      for i in $order; do
        line=$(measure "${IMPLS[$i]}" "$n" 2>> "$OUT/err.log") \
          || { echo "failed: ${IMPLS[$i]} n=$n, see $OUT/err.log"; exit 1; }
        echo "$round,$r,$line" >> "$OUT/runs.csv"
      done
    done
  done
done
[ -s "$OUT/err.log" ] && { echo "a run wrote to stderr, see $OUT/err.log"; exit 1; }
echo "finished $(date -Is)" >> "$OUT/manifest.txt"
