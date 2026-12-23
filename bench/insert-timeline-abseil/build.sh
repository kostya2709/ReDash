#!/usr/bin/env bash
# Builds tl_abseil (Table 4, Abseil side) without CMake: every non-test Abseil .cc is compiled
# into a static archive (the linker then pulls only what flat_hash_map and absl::Hash need),
# then the benchmark.
#
#   ABSL=/path/to/abseil-cpp ./build.sh
#
# The paper used abseil-cpp commit dee6c628372aca2474dcda526e69f46798dd348a, g++ 15.2 and
# -O3 -march=native -DNDEBUG -std=c++17. Output: $B/tl_abseil (B defaults to ./build).
set -euo pipefail
cd "$(dirname "$0")"
: "${ABSL:?set ABSL to an abseil-cpp checkout (git clone https://github.com/abseil/abseil-cpp)}"
CXX="${CXX:-g++}"
LDEXTRA="${LDEXTRA:-}"
FLAGS="${FLAGS:--O3 -march=native -DNDEBUG -std=c++17}"
B="${B:-build}"; mkdir -p "$B/obj"
srcs=$(cd "$ABSL" && find absl -name '*.cc' ! -name '*_test.cc' ! -name '*_benchmark.cc' ! -name '*test_*' \
        ! -name '*_testing.cc' ! -path '*/testing/*' ! -name '*mock*' ! -name 'print_hash_of.cc' ! -name '*_test_common.cc' | sort)
export CXX FLAGS ABSL B
echo "$srcs" | xargs -P "$(nproc)" -I{} sh -c 'o=$B/obj/$(echo {} | tr / _).o; $CXX $FLAGS -I"$ABSL" -c "$ABSL/{}" -o "$o" 2>/dev/null || rm -f "$o"' || true
ar rcs "$B/libabsl_all.a" "$B"/obj/*.o
$CXX $FLAGS -I"$ABSL" tl_abseil.cpp "$B/libabsl_all.a" -o "$B/tl_abseil" $LDEXTRA -lpthread
echo "built $B/tl_abseil ($(ls "$B/obj" | wc -l) abseil objects); flags: $FLAGS; compiler: $($CXX --version | head -1); abseil: $(cd "$ABSL" && git rev-parse HEAD 2>/dev/null || echo unknown)"
