#!/usr/bin/env bash
# Builds the Dragonfly comparison (Fig. 16, Section 5.6): the C++ driver dashtable_bench.cc
# against Dragonfly's Dashtable, and the Rust side (bench/src/dragonfly_rust.rs).
#
#   bench/dragonfly/build.sh            # -> bench/dragonfly/build/dashtable_bench,
#                                       #    target/release/dragonfly_rust
#
# Dragonfly is distributed under the Dragonfly Source-Available License, not an open-source
# license, so this repository contains none of its code: the script clones Dragonfly at the
# commit the paper used, with its helio submodule, and fetches the Abseil release that
# Dragonfly's build uses, patched as Dragonfly's build patches it. The driver includes only
# Dragonfly's headers, unmodified.
#
# Env: DEPS   where to put the downloaded sources (default bench/dragonfly/build/deps)
# Needs git, curl, patch, g++ (the paper used g++ 15.2) and libxxhash (Debian/Ubuntu package
# libxxhash0), whose XXH3_64bits both sides call.
set -euo pipefail
cd "$(dirname "$0")"
HERE=$(pwd)
BUILD="$HERE/build"
DEPS="${DEPS:-$BUILD/deps}"
DRAGONFLY_COMMIT=db656d412ad3c8800f87dbadd78843e3370a8875
ABSEIL=abseil-cpp-20250512.1
ABSEIL_SHA256=9b7a064305e9fd94d124ffa6cc358592eb42b5da588fb4e07d09254aa40086db
mkdir -p "$BUILD" "$DEPS"

D="$DEPS/dragonfly"
if [ ! -d "$D/.git" ]; then
  git clone --quiet https://github.com/dragonflydb/dragonfly.git "$D"
fi
git -C "$D" checkout --quiet "$DRAGONFLY_COMMIT"
git -C "$D" submodule update --quiet --init helio

A="$DEPS/$ABSEIL"
if [ ! -d "$A" ]; then
  curl -sSfL -o "$DEPS/$ABSEIL.tar.gz" \
    "https://github.com/abseil/abseil-cpp/releases/download/20250512.1/$ABSEIL.tar.gz"
  echo "$ABSEIL_SHA256  $DEPS/$ABSEIL.tar.gz" | sha256sum --check --quiet
  tar -xzf "$DEPS/$ABSEIL.tar.gz" -C "$DEPS"
  # The patches Dragonfly's build applies (helio/cmake/third_party.cmake).
  (cd "$A" && patch --quiet -p1 < "$D/helio/patches/abseil-20250512.1.patch" \
           && patch --quiet -p1 < "$D/helio/patches/abseil-gcc-undefined-sanitizer-compilation-fix.patch")
fi

# Both sides are compiled for the measuring machine's CPU, as every benchmark of the paper.
CXXFLAGS="-std=c++20 -O3 -march=native -DNDEBUG"
# shellcheck disable=SC2086  # CXXFLAGS is a list of flags
g++ $CXXFLAGS -I "$D/src" -I "$D/helio" -I "$A" -o "$BUILD/dashtable_bench" dashtable_bench.cc \
    -l:libxxhash.so.0
(cd "$HERE/../.." && cargo build --release --locked -p redash-bench --bin dragonfly_rust --features dragonfly)

{ echo "dragonfly $DRAGONFLY_COMMIT (helio $(git -C "$D/helio" rev-parse HEAD)); $ABSEIL with Dragonfly's patches"
  echo "c++: g++ $CXXFLAGS ($(g++ --version | head -1))"
  echo "rust: release, fat LTO, one codegen unit, target-cpu=native ($(rustc -V))"; } > "$BUILD/flags.txt"
(cd "$HERE/../.." && sha256sum bench/dragonfly/build/dashtable_bench target/release/dragonfly_rust) \
  > "$BUILD/binaries.sha256"
cat "$BUILD/flags.txt"
