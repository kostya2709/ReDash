#!/usr/bin/env bash
# Runs the paper's measurement protocol with five_way_bench (u64 keys) or strkey_bench
# (string keys): 3 benchmark processes, each with 7 repetitions of every implementation in
# a shuffled order, for both key types; the order of the key types alternates per process.
# Writes OUT/<keys>_p<process>.{csv,perrun.csv,err} in the layout of data/.
#
#   scripts/run_grid.sh OUT                       # chain benchmark, the paper's six sizes
#   BENCH=strkey_bench scripts/run_grid.sh OUT    # string keys (16- and 32-byte)
#
# Env: VARIANTS (default: the benchmark's own default list), SIZES (space-separated),
#      PIN_CPU (default 2), RUNS (default 7), PROCESSES (default 3).
# The paper's sizes run up to 3*10^7 keys and take many hours; try SIZES="100000 300000"
# RUNS=2 PROCESSES=1 first. Use an otherwise idle machine.
set -eu
cd "$(dirname "$0")/.."
OUT="${1:?usage: scripts/run_grid.sh OUT_DIR}"
BENCH="${BENCH:-five_way_bench}"
SIZES="${SIZES:-100000 300000 1000000 3000000 10000000 30000000}"
RUNS="${RUNS:-7}"; PROCESSES="${PROCESSES:-3}"
export PIN_CPU="${PIN_CPU:-2}" DASH_STRICT_POOL=1
unset DASH_HUGE DASH_SLOT_PAD
[ -e "$OUT" ] && { echo "refusing: $OUT exists"; exit 1; }
mkdir -p "$OUT"
cargo build --release --locked -p redash-bench --bin "$BENCH"
B="target/release/$BENCH"
if [ "$BENCH" = strkey_bench ]; then MODES=(L16 L32); else MODES=(random seq); fi
{ echo "bench $BENCH"; echo "started $(date -Is)"; echo "sizes $SIZES"; echo "processes $PROCESSES repetitions $RUNS"
  echo "variants ${VARIANTS:-default}"; echo "pinned cpu $PIN_CPU"; rustc -vV; } > "$OUT/manifest.txt"
for p in $(seq 1 "$PROCESSES"); do
  if [ $((p % 2)) -eq 1 ]; then order=("${MODES[0]}" "${MODES[1]}"); else order=("${MODES[1]}" "${MODES[0]}"); fi
  for mode in "${order[@]}"; do
    echo "[$(date +%H:%M:%S)] process $p/$PROCESSES, $mode"
    if [ "$BENCH" = strkey_bench ]; then kv="KEYLEN=${mode#L}"; else kv="KEYS=$mode"; fi
    env $kv PROCESS=$p RUNS=$RUNS PERRUN_OUT="$OUT/${mode}_p$p.perrun.csv" "$B" $SIZES \
      > "$OUT/${mode}_p$p.csv" 2> "$OUT/${mode}_p$p.err"
    if grep -qE "POOL EXHAUSTED|WRONG VALUE|PHANTOM|NON-DETERMINISTIC|MIGRATION|panicked|^!!" "$OUT/${mode}_p$p.err"; then
      echo "error reported, see $OUT/${mode}_p$p.err"; exit 1
    fi
  done
done
echo "finished $(date -Is)" >> "$OUT/manifest.txt"
