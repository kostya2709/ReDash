#!/usr/bin/env python3
"""Table 4: insertion and lookup latency while one table grows to 3*10^7 keys.

    python3 scripts/timeline_analysis.py extract TRACES OUT   # full traces -> slow-insert files
    python3 scripts/timeline_analysis.py table4 [DIR]         # Table 4 from DIR (default data/insert_timeline)

Input: the output of scripts/run_timeline.sh, one set of files per process,
`<impl>_<keys>_s<process>.*`:
  summary.json  build time (insertion without the per-insert timer) and lookup latency at each
                checkpoint, ns per cycle of the time-stamp counter, page faults
  events.csv    growth events: index of the insertion that caused them and their kind
                (split = a segment split, dir_double = directory doubling, rehash = Abseil or
                hashbrown capacity doubling)
  cyc.u32[.gz]  the latency of every insertion in cycles (little-endian u32, 120 MB per process)

`extract` (needs numpy) reduces each per-insertion trace to the insertions that matter for the
tail: every insertion slower than SLOW_NS (1 us) and every insertion that caused a growth event,
written as `<impl>_<keys>_s<process>.slow.csv.gz` with columns index, cycles, events (growth
events at that index, joined by '+'). data/insert_timeline/ holds these files for the paper's
run; the full traces (1.6 GB) are not included.

`table4` prints the rows of Table 4 for random keys at 3*10^7 keys, the median over the three
processes of:
  mean insertion       build time / N, from the growth run without per-insert timing
  longest insertion    the longest single insertion, excluding isolated stalls: an ordinary
                       insertion (no growth event at its index) slower than STALL_NS (5 us) is
                       treated as an operating-system or virtual-machine stall and excluded; an
                       insertion that caused a growth event is never excluded. The same rule
                       applies to every implementation. The longest insertion without
                       exclusions is printed alongside.
  positive / negative lookup   ns per lookup, 10^6 lookups each at the last checkpoint
Per-insertion latencies include the timer's own overhead (about 15 ns), which is not subtracted.
"""
import argparse
import csv
import gzip
import json
import re
import statistics as st
from pathlib import Path

DATA = Path(__file__).resolve().parent.parent / "data" / "insert_timeline"
SLOW_NS = 1_000
STALL_NS = 5_000
TABLE4 = (("abseil", "Abseil flat_hash_map"), ("dash_base", "DASH-Base"), ("redash", "ReDASH"))


def processes(directory, impl, keys):
    """Sorted process indices with a summary.json for (impl, keys)."""
    found = []
    for path in Path(directory).glob(f"{impl}_{keys}_s*.summary.json"):
        m = re.fullmatch(rf"{re.escape(impl)}_{keys}_s(\d+)\.summary\.json", path.name)
        if m:
            found.append(int(m.group(1)))
    return sorted(found)


def read_events(prefix):
    """{insertion index: [event kinds]} from events.csv; empty when there is none."""
    events = {}
    path = Path(str(prefix) + ".events.csv")
    if path.exists():
        with path.open(newline="") as f:
            for row in csv.DictReader(f):
                events.setdefault(int(row["index"]), []).append(row["kind"])
    return events


def extract(traces, out):
    """Write the slow-insert file of every per-insertion trace in `traces` into `out`."""
    import numpy as np

    out.mkdir(parents=True, exist_ok=True)
    for summary in sorted(Path(traces).glob("*.summary.json")):
        if not re.fullmatch(r".+_(seq|random)_s\d+\.summary\.json", summary.name):
            continue
        prefix = Path(str(summary)[: -len(".summary.json")])
        j = json.loads(summary.read_text())
        raw = None
        for path, opener in ((Path(str(prefix) + ".cyc.u32.gz"), gzip.open),
                             (Path(str(prefix) + ".cyc.u32"), open)):
            if path.exists():
                with opener(path, "rb") as f:
                    raw = np.frombuffer(f.read(), dtype="<u4")
                break
        if raw is None:
            raise FileNotFoundError(f"no cycle trace for {prefix}")
        if len(raw) != j["n"]:
            raise ValueError(f"{prefix}: {len(raw)} insertions in the trace, summary says {j['n']}")
        events = read_events(prefix)
        slow_cycles = SLOW_NS / j["ns_per_cycle"]
        keep = set(np.nonzero(raw > slow_cycles)[0].tolist()) | set(events)
        target = out / (prefix.name + ".slow.csv.gz")
        with gzip.open(target, "wt", newline="") as f:
            w = csv.writer(f)
            w.writerow(["index", "cycles", "events"])
            for i in sorted(keep):
                w.writerow([i, int(raw[i]), "+".join(events.get(i, []))])
        print(f"{target}: {len(keep)} of {len(raw)} insertions")


def longest_insertion(prefix, ns_per_cycle):
    """(longest insertion, longest excluding isolated stalls, stalls excluded), in ns, from a
    slow-insert file."""
    longest = longest_kept = 0.0
    stalls = 0
    with gzip.open(Path(str(prefix) + ".slow.csv.gz"), "rt", newline="") as f:
        for row in csv.DictReader(f):
            ns = int(row["cycles"]) * ns_per_cycle
            longest = max(longest, ns)
            if not row["events"] and ns > STALL_NS:
                stalls += 1
            else:
                longest_kept = max(longest_kept, ns)
    if longest_kept <= SLOW_NS:
        # The file holds only insertions above SLOW_NS; below it the maximum is not recorded.
        raise ValueError(f"{prefix}: no kept insertion above {SLOW_NS} ns")
    return longest, longest_kept, stalls


def table4(directory=DATA, keys="random"):
    """The rows of Table 4: {impl: {quantity: median over processes}}."""
    out = {}
    for impl, _ in TABLE4:
        rows = []
        for p in processes(directory, impl, keys):
            prefix = Path(directory) / f"{impl}_{keys}_s{p}"
            j = json.loads(Path(str(prefix) + ".summary.json").read_text())
            longest, kept, stalls = longest_insertion(prefix, j["ns_per_cycle"])
            rows.append({"mean_insertion_ns": j["build_ns"][-1] / j["n"],
                         "longest_insertion_us": kept / 1e3,
                         "longest_insertion_with_stalls_us": longest / 1e3,
                         "stalls_excluded": stalls,
                         "positive_lookup_ns": j["find_hit_ns"][-1],
                         "negative_lookup_ns": j["find_miss_ns"][-1]})
        if not rows:
            raise FileNotFoundError(f"no {impl}_{keys}_s*.summary.json in {directory}")
        out[impl] = {k: st.median(r[k] for r in rows) for k in rows[0]}
        out[impl]["processes"] = len(rows)
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="command", required=True)
    e = sub.add_parser("extract", help="reduce full per-insertion traces to slow-insert files")
    e.add_argument("traces", type=Path)
    e.add_argument("out", type=Path)
    t = sub.add_parser("table4", help="print Table 4")
    t.add_argument("directory", type=Path, nargs="?", default=DATA)
    t.add_argument("--keys", default="random", choices=["random", "seq"])
    a = ap.parse_args()
    if a.command == "extract":
        extract(a.traces, a.out)
        return
    res = table4(a.directory, a.keys)
    print(f"Table 4 ({a.keys} keys, 3*10^7 keys, median of {res['abseil']['processes']} processes)")
    print(f"  {'':34s}" + "".join(f"{label:>22s}" for _, label in TABLE4))
    for key, label, fmt in (("mean_insertion_ns", "Mean insertion, ns", "{:.1f}"),
                            ("longest_insertion_us", "Longest insertion, us", "{:,.0f}"),
                            ("positive_lookup_ns", "Positive lookup, ns", "{:.1f}"),
                            ("negative_lookup_ns", "Negative lookup, ns", "{:.1f}"),
                            ("longest_insertion_with_stalls_us", "(longest incl. stalls, us)", "{:,.1f}"),
                            ("stalls_excluded", "(stalls excluded)", "{:.0f}")):
        print(f"  {label:34s}" + "".join(f"{fmt.format(res[i][key]):>22s}" for i, _ in TABLE4))


if __name__ == "__main__":
    main()
