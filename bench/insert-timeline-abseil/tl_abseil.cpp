// Per-insert latency timeline, C++ side (Table 4). Protocol identical to
// ../src/insert_timeline.rs (same keys, values, timer instructions, pinning, warm-up, phases,
// output format); see the repository README.
//
// Usage: tl_abseil ARM      ARM = abseil | abseil_reserved
// Env:   KEYS=seq|random, PIN_CPU (default 2), WARM=1|0 (default 1), OUT=prefix,
//        CHECKPOINTS (default 1000000,10000000,30000000; N = the last one). One growth run.
// absl::flat_hash_map<uint64_t,uint64_t> with the default absl::Hash and std::allocator.
// "abseil" does NOT reserve (growth is what is measured); "abseil_reserved" calls reserve(n)
// before the timed loop. WARM=0 gives the default-malloc variant (Abseil's large backing
// arrays then come from fresh mmap'd pages and the page faults land inside the rehashes).
#include <absl/container/flat_hash_map.h>
#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <sched.h>
#include <sstream>
#include <string>
#include <sys/resource.h>
#include <time.h>
#include <malloc.h>
#include <vector>

static const uint64_t KEY_SEED = 0x243F6A8885A308D3ULL;
static const uint64_t VAL_MASK = (1ULL << 47) - 1;
static const uint64_t LOOKUPS = 1000000;

static inline uint64_t splitmix64(uint64_t x) {
  uint64_t z = x * 0x9E3779B97F4A7C15ULL + KEY_SEED;
  z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ULL;
  z = (z ^ (z >> 27)) * 0x94D049BB133111EBULL;
  return z ^ (z >> 31);
}
static inline uint64_t key_of(bool random, uint64_t i) { return random ? splitmix64(i) : i; }
static inline uint64_t val_of(uint64_t k) { return k & VAL_MASK; }

static std::vector<uint64_t> shuffled(const std::vector<uint64_t>& ins) {
  std::vector<uint64_t> v = ins;
  uint64_t s = 0xD6E8FEB86659FD93ULL ^ (uint64_t)ins.size();
  for (size_t i = v.size() - 1; i >= 1; --i) {
    s ^= s << 13; s ^= s >> 7; s ^= s << 17;
    std::swap(v[i], v[s % (i + 1)]);
  }
  return v;
}

// Same instruction sequences as the Rust harness (asm! without nomem == "memory" clobber).
static inline uint64_t cyc_start() {
  uint32_t lo, hi;
  asm volatile("lfence\n\trdtsc" : "=a"(lo), "=d"(hi) : : "memory");
  return ((uint64_t)hi << 32) | lo;
}
static inline uint64_t cyc_end() {
  uint32_t lo, hi;
  asm volatile("rdtscp\n\tlfence" : "=a"(lo), "=d"(hi) : : "rcx", "memory");
  return ((uint64_t)hi << 32) | lo;
}
static uint64_t time_ns() {
  timespec ts; clock_gettime(CLOCK_MONOTONIC, &ts);
  return (uint64_t)ts.tv_sec * 1000000000ULL + ts.tv_nsec;
}
static void faults(long* mn, long* mj) { rusage ru; getrusage(RUSAGE_SELF, &ru); *mn = ru.ru_minflt; *mj = ru.ru_majflt; }
static uint64_t status_kb(const char* field) {
  std::ifstream f("/proc/self/status"); std::string l;
  while (std::getline(f, l)) if (l.rfind(field, 0) == 0) { std::istringstream is(l.substr(strlen(field))); uint64_t v = 0; is >> v; return v; }
  return 0;
}

static void pin(int cpu) {
  cpu_set_t set; CPU_ZERO(&set); CPU_SET(cpu, &set);
  if (sched_setaffinity(0, sizeof(set), &set) != 0) { fprintf(stderr, "!! sched_setaffinity(%d) failed\n", cpu); exit(3); }
  cpu_set_t got; CPU_ZERO(&got); sched_getaffinity(0, sizeof(got), &got);
  if (CPU_COUNT(&got) != 1 || !CPU_ISSET(cpu, &got)) { fprintf(stderr, "!! affinity read-back mismatch\n"); exit(3); }
  fprintf(stderr, "PINNED cpu=%d now on cpu %d\n", cpu, sched_getcpu());
  uint64_t t0 = time_ns(); volatile uint64_t x = 0;
  while (time_ns() < t0 + 200000000ULL) x = x + 1;
}

static void warm_heap(size_t bytes) {
  int ok1 = mallopt(M_MMAP_MAX, 0);
  int ok2 = mallopt(M_TRIM_THRESHOLD, 0x7fffffff);
  char* p = (char*)malloc(bytes);
  // Guard chunk: keeps the freed block off the heap top so glibc never trims it (see Rust side).
  void* guard = malloc(64);
  asm volatile("" : : "r"(guard) : "memory");
  if (!p || ok1 != 1 || ok2 != 1) { fprintf(stderr, "!! warm_heap failed\n"); exit(4); }
  memset(p, 1, bytes);
  asm volatile("" : : "r"(p) : "memory");
  free(p);
  fprintf(stderr, "WARM heap %zu MiB (M_MMAP_MAX=0, M_TRIM_THRESHOLD=INT_MAX, guard chunk)\n", bytes >> 20);
}

using Map = absl::flat_hash_map<uint64_t, uint64_t>;

static uint64_t struct_bytes(const Map& m) {
  // Backing array of a SwissTable: capacity slots (16 B) + capacity + 1 + Group::kWidth - 1
  // control bytes (+ small header); allocator slack excluded.
  uint64_t c = m.capacity();
  return c * sizeof(std::pair<const uint64_t, uint64_t>) + c + 16;
}

static std::string jl_u(const std::vector<uint64_t>& v) { std::string s = "["; for (size_t i = 0; i < v.size(); ++i) { if (i) s += ","; s += std::to_string(v[i]); } return s + "]"; }
static std::string jl_l(const std::vector<long>& v) { std::string s = "["; for (size_t i = 0; i < v.size(); ++i) { if (i) s += ","; s += std::to_string(v[i]); } return s + "]"; }
static std::string jl_d(const std::vector<double>& v) { std::string s = "["; char b[32]; for (size_t i = 0; i < v.size(); ++i) { if (i) s += ","; snprintf(b, sizeof b, "%.3f", v[i]); s += b; } return s + "]"; }

int main(int argc, char** argv) {
  if (argc != 2) { fprintf(stderr, "usage: tl_abseil ARM   (env CHECKPOINTS, default 1e6,1e7,3e7)\n"); return 1; }
  std::string arm = argv[1];
  std::vector<uint64_t> cps;
  { std::string c = getenv("CHECKPOINTS") ? getenv("CHECKPOINTS") : "1000000,10000000,30000000";
    std::stringstream ss(c); std::string t; while (std::getline(ss, t, ',')) cps.push_back(strtoull(t.c_str(), nullptr, 10));
    for (size_t i = 1; i < cps.size(); ++i) if (cps[i] <= cps[i - 1]) { fprintf(stderr, "CHECKPOINTS must be ascending\n"); return 1; } }
  uint64_t n = cps.back();
  const char* ke = getenv("KEYS");
  std::string keys = ke ? ke : "seq";
  if (keys != "seq" && keys != "random") { fprintf(stderr, "KEYS=%s\n", keys.c_str()); return 1; }
  bool random = keys == "random";
  int cpu = getenv("PIN_CPU") ? atoi(getenv("PIN_CPU")) : 2;
  bool warm = !(getenv("WARM") && std::string(getenv("WARM")) == "0");
  std::string prefix = getenv("OUT") ? getenv("OUT") : arm;
  bool reserve;
  if (arm == "abseil") reserve = false; else if (arm == "abseil_reserved") reserve = true;
  else { fprintf(stderr, "unknown arm %s\n", arm.c_str()); return 1; }
  fprintf(stderr, "ARM %s keys=%s warm=%d out=%s\n", arm.c_str(), keys.c_str(), warm, prefix.c_str());

  pin(cpu);
  double nspc;
  { uint64_t w0 = time_ns(), c0 = cyc_start();
    while (time_ns() < w0 + 10000000ULL) __builtin_ia32_pause();
    uint64_t c1 = cyc_end(), w1 = time_ns();
    nspc = (double)(w1 - w0) / (double)(c1 - c0); }
  std::vector<uint64_t> fl(100000);
  for (auto& x : fl) { uint64_t a = cyc_start(); uint64_t b = cyc_end(); x = b - a; }
  std::sort(fl.begin(), fl.end());
  uint64_t fmin = fl[0], fmed = fl[fl.size() / 2], fp99 = fl[fl.size() * 99 / 100];
  fprintf(stderr, "ns/cycle %.4f; TIMER-FLOOR cycles min=%lu median=%lu p99=%lu\n", nspc, fmin, fmed, fp99);

  std::vector<uint64_t> ins(n);
  for (uint64_t i = 0; i < n; ++i) ins[i] = key_of(random, i);
  std::vector<uint64_t> misses(LOOKUPS);
  for (uint64_t i = 0; i < LOOKUPS; ++i) misses[i] = key_of(random, n + i);
  std::vector<uint32_t> d(n, 0);
  uint64_t key_xor = 0;
  for (auto k : ins) { unsigned r = k & 63; key_xor ^= r ? (k << r) | (k >> (64 - r)) : k; }
  uint64_t rss_before_warm = status_kb("VmRSS:");
  size_t warm_bytes = 128 * (size_t)n + (128ULL << 20);
  if (warm) warm_heap(warm_bytes);

  struct Ev { uint64_t i, a, b; };
  std::vector<Ev> events; events.reserve(64);
  std::vector<double> hit_ns, miss_ns;
  std::vector<uint64_t> sbytes, build_ns;
  std::vector<long> minflt;
  uint64_t errors = 0;
  bool migrated = false;
  long flt_ins = 0, majflt_ins = 0, fa, ma, fb, mb, g0, g1, tmp;
  {
    Map m;
    if (reserve) m.reserve(n);
    uint64_t cap = m.capacity();
    int c0 = sched_getcpu();
    faults(&fa, &ma);
    size_t ci = 0;
    for (uint64_t i = 0; i < n; ++i) {
      uint64_t k = ins[i];
      uint64_t t0 = cyc_start();
      m.insert({k, val_of(k)});
      uint64_t t1 = cyc_end();
      uint64_t dt = t1 - t0;
      d[i] = dt > 0xffffffffULL ? 0xffffffffU : (uint32_t)dt;
      uint64_t c = m.capacity();
      if (c != cap) { events.push_back({i, cap, c}); cap = c; }
      if (i + 1 == cps[ci]) {
        faults(&fb, &mb); flt_ins += fb - fa; majflt_ins += mb - ma;
        minflt.push_back(flt_ins);
        uint64_t cc = i + 1;
        uint64_t look = std::min(LOOKUPS, cc);
        std::vector<uint64_t> pre(ins.begin(), ins.begin() + cc);
        std::vector<uint64_t> hits = shuffled(pre); hits.resize(look);
        std::vector<uint64_t>().swap(pre);
        uint64_t sum = 0;
        uint64_t w0 = time_ns();
        for (auto kk : hits) { auto it = m.find(kk); if (it != m.end()) sum += it->second; }
        hit_ns.push_back((double)(time_ns() - w0) / look);
        w0 = time_ns();
        for (auto kk : misses) { auto it = m.find(kk); if (it != m.end()) sum += it->second; }
        miss_ns.push_back((double)(time_ns() - w0) / LOOKUPS);
        asm volatile("" : : "r"(sum) : "memory");
        for (auto kk : hits) { auto it = m.find(kk); if (it == m.end() || it->second != val_of(kk)) ++errors; }
        for (auto kk : misses) if (m.find(kk) != m.end()) ++errors;
        if (m.size() != cc) ++errors;
        sbytes.push_back(struct_bytes(m));
        fprintf(stderr, "CHECKPOINT n=%lu hit %.1f ns miss %.1f ns minflt(inserts so far) %ld\n", cc, hit_ns[ci], miss_ns[ci], flt_ins);
        ++ci;
        faults(&fa, &ma);
      }
    }
    if (sched_getcpu() != c0) migrated = true;
    for (auto k : ins) { auto it = m.find(k); if (it == m.end() || it->second != val_of(k)) ++errors; }
  }
  {
    Map m;
    if (reserve) m.reserve(n);
    int c1 = sched_getcpu();
    faults(&g0, &tmp);
    size_t ci = 0;
    uint64_t w0 = time_ns();
    for (uint64_t i = 0; i < n; ++i) {
      uint64_t k = ins[i]; m.insert({k, val_of(k)});
      if (i + 1 == cps[ci]) { build_ns.push_back(time_ns() - w0); ++ci; }
    }
    faults(&g1, &tmp);
    if (sched_getcpu() != c1) migrated = true;
    if (m.size() != n) ++errors;
  }
  if (errors) fprintf(stderr, "!! WRONG VALUE / PHANTOM / LEN errors=%lu\n", errors);
  if (migrated) fprintf(stderr, "!! MIGRATION\n");
  uint64_t hwm = status_kb("VmHWM:");

  { FILE* f = fopen((prefix + ".cyc.u32").c_str(), "wb"); fwrite(d.data(), 4, n, f); fclose(f); }
  { FILE* f = fopen((prefix + ".events.csv").c_str(), "w");
    fprintf(f, "index,kind,before,after\n");
    for (auto& e : events) fprintf(f, "%lu,rehash,%lu,%lu\n", e.i, e.a, e.b);
    fclose(f); }
  char j[4096];
  snprintf(j, sizeof j,
    "{\"arm\":\"%s\",\"lang\":\"cpp\",\"n\":%lu,\"keys\":\"%s\",\"warm\":%s,\"warm_bytes\":%zu,"
    "\"ns_per_cycle\":%.6f,\"timer_floor_cycles\":[%lu,%lu,%lu],\"cpu\":%d,\"checkpoints\":%s,"
    "\"insert_minflt_cum\":%s,\"insert_majflt\":%ld,\"batch_minflt\":%ld,\"build_ns\":%s,"
    "\"find_hit_ns\":%s,\"find_miss_ns\":%s,\"lookups\":%lu,\"struct_bytes\":%s,"
    "\"vmhwm_kb\":%lu,\"rss_before_warm_kb\":%lu,\"errors\":%lu,"
    "\"migrated\":%s,\"key_xor\":%lu,\"n_events\":%zu}\n",
    arm.c_str(), n, keys.c_str(), warm ? "true" : "false", warm ? warm_bytes : (size_t)0,
    nspc, fmin, fmed, fp99, cpu, jl_u(cps).c_str(), jl_l(minflt).c_str(), majflt_ins, g1 - g0, jl_u(build_ns).c_str(),
    jl_d(hit_ns).c_str(), jl_d(miss_ns).c_str(), LOOKUPS, jl_u(sbytes).c_str(), hwm, rss_before_warm, errors,
    migrated ? "true" : "false", key_xor, events.size());
  { FILE* f = fopen((prefix + ".summary.json").c_str(), "w"); fputs(j, f); fclose(f); }
  fprintf(stderr, "SUMMARY %s", j);
  return (errors || migrated) ? 2 : 0;
}
