#!/usr/bin/env bash
# Runs the paper's measurement protocol with five_way_bench (u64 keys) or strkey_bench
# (string keys): 3 benchmark processes, each with 7 repetitions of every implementation in
# a shuffled order, for each key type; with two key types their order alternates per process.
# Writes OUT/<keys>_p<process>.{csv,perrun.csv,err} in the layout of data/, and OUT/manifest.txt.
#
#   scripts/run_grid.sh OUT                       # chain benchmark, the paper's six sizes
#   BENCH=strkey_bench scripts/run_grid.sh OUT    # string keys (16- and 32-byte)
#
# Arguments: OUT, the output directory (must not exist).
# Env: VARIANTS   implementations (default: the benchmark's own default list)
#      SIZES      space-separated table sizes (default: the paper's six, up to 3*10^7)
#      KEYMODES   key types (default "random seq"; "L16 L32" for strkey_bench)
#      FEATURES   cargo features of the benchmark crate (e.g. thp)
#      PIN_CPU    CPU to pin to (default 2); RUNS repetitions (default 7);
#      PROCESSES  benchmark processes (default 3)
# The paper's sizes take many hours; try SIZES="100000 300000" RUNS=2 PROCESSES=1 first. Use
# an otherwise idle machine.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT="${1:?usage: scripts/run_grid.sh OUT_DIR}"
BENCH="${BENCH:-five_way_bench}"
SIZES="${SIZES:-100000 300000 1000000 3000000 10000000 30000000}"
RUNS="${RUNS:-7}"; PROCESSES="${PROCESSES:-3}"
if [ "$BENCH" = strkey_bench ]; then DEFAULT_MODES="L16 L32"; else DEFAULT_MODES="random seq"; fi
read -r -a MODES <<< "${KEYMODES:-$DEFAULT_MODES}"
export PIN_CPU="${PIN_CPU:-2}" DASH_STRICT_POOL=1
[ -e "$OUT" ] && { echo "refusing: $OUT exists"; exit 1; }
mkdir -p "$OUT"
cargo build --release --locked -p redash-bench --bin "$BENCH" ${FEATURES:+--features "$FEATURES"}
B="target/release/$BENCH"
{ echo "bench $BENCH"; echo "features ${FEATURES:-none}"; echo "started $(date -Is)"; echo "sizes $SIZES"
  echo "processes $PROCESSES repetitions $RUNS"; echo "key types ${MODES[*]}"
  echo "variants ${VARIANTS:-default}"; echo "pinned cpu $PIN_CPU"; rustc -vV; } > "$OUT/manifest.txt"
for p in $(seq 1 "$PROCESSES"); do
  order=("${MODES[@]}")
  if [ "${#MODES[@]}" -eq 2 ] && [ $((p % 2)) -eq 0 ]; then order=("${MODES[1]}" "${MODES[0]}"); fi
  for mode in "${order[@]}"; do
    echo "[$(date +%H:%M:%S)] process $p/$PROCESSES, $mode"
    if [ "$BENCH" = strkey_bench ]; then kv="KEYLEN=${mode#L}"; else kv="KEYS=$mode"; fi
    # shellcheck disable=SC2086  # SIZES is a list of arguments
    env "$kv" PROCESS="$p" RUNS="$RUNS" PERRUN_OUT="$OUT/${mode}_p$p.perrun.csv" "$B" $SIZES \
      > "$OUT/${mode}_p$p.csv" 2> "$OUT/${mode}_p$p.err"
    if grep -qE "POOL EXHAUSTED|WRONG VALUE|PHANTOM|NON-DETERMINISTIC|MIGRATION|panicked|^!!" "$OUT/${mode}_p$p.err"; then
      echo "error reported, see $OUT/${mode}_p$p.err"; exit 1
    fi
  done
done
echo "finished $(date -Is)" >> "$OUT/manifest.txt"
