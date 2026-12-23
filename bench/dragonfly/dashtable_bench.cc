// Dragonfly's Dashtable under the protocol of the ReDASH comparison (Fig. 16, Section 5.6).
// Built by build.sh against Dragonfly's unmodified headers (src/core/dash.h); Dragonfly's
// source is downloaded at build time and is not part of this repository.
//
// Usage: dashtable_bench <native|matched> <prefault|malloc> <n>
//   native   Dragonfly's integer-key geometry from its own benchmark: 64 buckets of 12 slots
//   matched  DASH's geometry: 64 buckets of 14 slots
//   (both: 4 stash buckets, which dash_internal.h fixes whatever the policy declares)
//   prefault the table allocates from one arena whose pages are all written before timing,
//            as the pools of the Rust implementations are; malloc: the default allocator
// Output: one CSV line arm,alloc,n,insert_ns,hit_ns,miss_ns,segments,mem_bytes,load_factor
//
// Protocol (as bench/src/dragonfly_rust.rs and five_way_bench with KEYS=random): one table
// per process with 64 initial segments; keys are SplitMix64 of 0..n with seed
// 0x243F6A8885A308D3, inserted in that order; positive lookups visit them in a shuffled order
// (xorshift Fisher-Yates, seed 0xD6E8FEB86659FD93 ^ n); negative lookups use keys n..2n of the
// generator; value = key & (2^47 - 1). Every phase is timed once with the steady clock; after
// timing, every value and the absence of every negative key are checked. The hash function
// is XXH3_64bits from the system's libxxhash, which the Rust side calls as well.
#include <sys/mman.h>

#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <string>
#include <utility>
#include <vector>

#include "core/dash.h"

extern "C" uint64_t XXH3_64bits(const void*, size_t);

template <unsigned SLOTS> struct U64Policy {
  enum { kSlotNum = SLOTS, kBucketNum = 64, kStashBucketNum = 4 };
  static constexpr bool kUseVersion = false;
  static uint64_t HashFn(uint64_t v) { return XXH3_64bits(&v, sizeof(v)); }
  template <class T> static void DestroyKey(const T&) {}
  template <class T> static void DestroyValue(const T&) {}
  template <class U, class V> static bool Equal(const U& u, const V& v) { return u == v; }
};

// Bump allocator over one anonymous mapping whose pages are all written at construction, so
// that segment allocation during insertion takes no page faults.
class PrefaultArena : public PMR_NS::memory_resource {
 public:
  explicit PrefaultArena(size_t bytes) : cap_(bytes) {
    void* p = mmap(nullptr, cap_, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (p == MAP_FAILED) { perror("mmap"); std::abort(); }
    base_ = static_cast<char*>(p);
    for (size_t i = 0; i < cap_; i += 4096) reinterpret_cast<volatile char*>(base_)[i] = 0;
  }

 private:
  void* do_allocate(size_t bytes, size_t align) override {
    size_t off = (used_ + align - 1) & ~(align - 1);
    if (off + bytes > cap_) { fprintf(stderr, "arena exhausted\n"); std::abort(); }
    used_ = off + bytes;
    return base_ + off;
  }
  void do_deallocate(void*, size_t, size_t) override {}
  bool do_is_equal(const PMR_NS::memory_resource& o) const noexcept override { return this == &o; }

  char* base_;
  size_t cap_;
  size_t used_ = 0;
};

static const uint64_t KEY_SEED = 0x243F6A8885A308D3ULL;
static inline uint64_t splitmix64(uint64_t x) {
  uint64_t z = x * 0x9E3779B97F4A7C15ULL + KEY_SEED;
  z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ULL;
  z = (z ^ (z >> 27)) * 0x94D049BB133111EBULL;
  return z ^ (z >> 31);
}
static inline uint64_t val_of(uint64_t k) { return k & ((1ULL << 47) - 1); }
static double ns_since(std::chrono::steady_clock::time_point t) {
  return std::chrono::duration<double, std::nano>(std::chrono::steady_clock::now() - t).count();
}

template <unsigned SLOTS> int run(const char* arm, bool prefault, uint64_t n) {
  using Map = dfly::DashTable<uint64_t, uint64_t, U64Policy<SLOTS>>;
  std::vector<uint64_t> ins(n), miss(n);
  for (uint64_t i = 0; i < n; i++) {
    ins[i] = splitmix64(i);
    miss[i] = splitmix64(n + i);
  }
  std::vector<uint64_t> hit(ins);
  uint64_t s = 0xD6E8FEB86659FD93ULL ^ n;
  for (uint64_t i = n - 1; i >= 1; --i) {
    s ^= s << 13;
    s ^= s >> 7;
    s ^= s << 17;
    std::swap(hit[i], hit[s % (i + 1)]);
  }
  // Arena: 2.5 times the segments a fully loaded table would need, plus room for the directory.
  size_t seg_bytes = sizeof(typename Map::Segment_t);
  size_t arena_bytes = (size_t)(2.5 * n / (SLOTS * 64.0) + 2048) * seg_bytes + (64ULL << 20);
  PrefaultArena* arena = prefault ? new PrefaultArena(arena_bytes) : nullptr;
  PMR_NS::memory_resource* mr = prefault ? arena : PMR_NS::get_default_resource();
  Map map(6, U64Policy<SLOTS>{}, mr);  // 2^6 = 64 initial segments

  auto t = std::chrono::steady_clock::now();
  for (uint64_t k : ins) map.Insert(k, val_of(k));
  double insert_ns = ns_since(t) / n;
  uint64_t found = 0;
  t = std::chrono::steady_clock::now();
  for (uint64_t k : hit) found += !map.Find(k).is_done();
  double hit_ns = ns_since(t) / n;
  t = std::chrono::steady_clock::now();
  for (uint64_t k : miss) found += !map.Find(k).is_done();
  double miss_ns = ns_since(t) / n;

  if (map.size() != n || found != n) {
    fprintf(stderr, "size %zu, found %lu, expected %lu\n", map.size(), found, n);
    return 1;
  }
  for (uint64_t k : hit) {
    auto it = map.Find(k);
    if (it.is_done() || it->second != val_of(k)) { fprintf(stderr, "wrong value %lx\n", k); return 1; }
  }
  for (uint64_t k : miss) {
    if (!map.Find(k).is_done()) { fprintf(stderr, "absent key found %lx\n", k); return 1; }
  }
  printf("%s,%s,%lu,%.3f,%.3f,%.3f,%zu,%zu,%.4f\n", arm, prefault ? "prefault" : "malloc", n,
         insert_ns, hit_ns, miss_ns, (size_t)map.unique_segments(), (size_t)map.mem_usage(),
         (double)map.size() / map.capacity());
  return 0;
}

int main(int argc, char** argv) {
  if (argc != 4) {
    fprintf(stderr, "usage: dashtable_bench <native|matched> <prefault|malloc> <n>\n");
    return 2;
  }
  std::string geometry = argv[1], alloc = argv[2];
  if (alloc != "prefault" && alloc != "malloc") return 2;
  bool prefault = alloc == "prefault";
  uint64_t n = strtoull(argv[3], nullptr, 10);
  if (geometry == "native") return run<12>("dfly_native", prefault, n);
  if (geometry == "matched") return run<14>("dfly_matched", prefault, n);
  return 2;
}
