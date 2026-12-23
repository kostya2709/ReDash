#!/usr/bin/env bash
# Table 4: one growth run from an empty table to 3*10^7 keys per process, every insertion
# timed; lookups at 10^6, 10^7 and 3*10^7 keys. 3 processes per (implementation, key type).
#
#   ABSEIL_BIN=bench/insert-timeline-abseil/build/tl_abseil scripts/run_timeline.sh OUT
#
# Implementations: abseil (flat_hash_map), dash_base, redash (and hashbrown, the Rust
# standard HashMap, as a control). Without ABSEIL_BIN the Abseil rows are skipped.
# Each process writes OUT/<impl>_<keys>_s<process>.{summary.json,events.csv,cyc.u32,log};
# the .cyc.u32 per-insert cycle arrays are 120 MB each. Then
#   python3 scripts/timeline_analysis.py extract OUT OUT   # slow-insert files (needs numpy)
#   python3 scripts/timeline_analysis.py table4 OUT
set -euo pipefail
cd "$(dirname "$0")/.."
OUT="${1:?usage: scripts/run_timeline.sh OUT_DIR}"
export PIN_CPU="${PIN_CPU:-2}" CHECKPOINTS="${CHECKPOINTS:-1000000,10000000,30000000}"
[ -e "$OUT" ] && { echo "refusing: $OUT exists"; exit 1; }
mkdir -p "$OUT"
cargo build --release --locked -p redash-bench --bin tl_rust
ARMS=(dash_base redash hashbrown); [ -n "${ABSEIL_BIN:-}" ] && ARMS=(abseil "${ARMS[@]}")
for p in 1 2 3; do
  for keys in seq random; do
    for a in "${ARMS[@]}"; do
      o="$OUT/${a}_${keys}_s$p"; echo "[$(date +%H:%M:%S)] process $p, $keys, $a"
      if [ "$a" = abseil ]; then b="$ABSEIL_BIN"; else b=target/release/tl_rust; fi
      KEYS=$keys WARM=1 OUT="$o" "$b" "$a" > "$o.log" 2>&1
      if grep -q "^!!" "$o.log"; then echo "error reported, see $o.log"; exit 1; fi
    done
  done
done
