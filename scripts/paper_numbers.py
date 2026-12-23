#!/usr/bin/env python3
"""Recompute the paper's numbers from data/ and print them; --json PATH also writes them.

    python3 scripts/paper_numbers.py [--keys random|seq] [--json numbers.json]

Every value uses the paper's estimator (scripts/redash_data.py): the median of 21
measurements (3 processes x 7 repetitions). Covers Fig. 1, Figs. 9-16, Tables 2-4, the
string-key results of Section 5.3 and ReDASH-64 in Section 5.1.
"""
import argparse
import csv
import json
import statistics as st
from collections import defaultdict

import pagecost
import redash_data as R
import timeline_analysis

TABLE2 = [  # Table 2: DASH-Naive -> DASH-Base, one change per row
    ("SIMD fingerprint comparison", "dash_naive", "dash_naive_simd"),
    ("Raw-pointer directory and in-place split construction", "dash_naive_simd", "dash_naive_simd_rawptr"),
    ("Pre-allocated pool", "dash_naive_simd_rawptr", "dash_naive_simd_rawptr_pool"),
    ("SipHash -> FoldHash", "dash_naive_simd_rawptr_pool", "dash_base"),
    ("Total: DASH-Naive -> DASH-Base", "dash_naive", "dash_base"),
]
TABLE3 = [  # Table 3: the later implementations of Table 1
    ("DASH-Base -> DASH-R", "dash_base", "dash_r"),
    ("DASH-R -> DASH-Sep", "dash_r", "dash_sep"),
    ("DASH-Sep -> DASH-Sep16", "dash_sep", "dash_sep16"),
    ("DASH-Sep16 -> ReDASH-2B", "dash_sep16", "redash_2b"),
    ("ReDASH-2B -> ReDASH", "redash_2b", "redash"),
    ("Total: DASH-Base -> ReDASH", "dash_base", "redash"),
]
LABEL = {"insert": "insertion", "find_hit": "positive lookup", "find_miss": "negative lookup",
         "split_p50": "split time"}


def fmt(xs, d=1):
    return " ".join(f"{x:+.{d}f}" for x in xs)


def pct(x):
    """A percentage rounded to an integer as in the paper's tables (0, not -0)."""
    v = round(x)
    return "0" if v == 0 else f"{v:+d}"


def step_table(g, rows):
    """Each cell: median over the six sizes of the change relative to the preceding row."""
    out = []
    for label, prev, arm in rows:
        out.append({"step": label, "from": prev, "to": arm,
                    **{m: st.median(R.delta(g, arm, prev, n, m) for n in R.SIZES) for m in R.METRICS}})
    return out


def chain_numbers(keys):
    g = R.load_grid("chain")[keys]
    res = {}
    # Fig. 9: ReDASH vs DASH-Base, absolute medians and bands
    res["fig9_headline"] = {
        arm: {m: [R.summary(g, arm, n, m) for n in R.SIZES] for m in R.METRICS}
        for arm in ("dash_base", "redash")}
    res["fig9_delta_percent"] = {m: [R.delta(g, "redash", "dash_base", n, m) for n in R.SIZES]
                                 for m in R.METRICS}
    # Fig. 1: median over the sizes of ReDASH's latency as % of DASH-Base
    res["fig1_percent_of_dash_base"] = {
        m: st.median(100 + R.delta(g, "redash", "dash_base", n, m) for n in R.SIZES)
        for m in ("insert", "find_hit", "find_miss")}
    # Fig. 10: separation alone, DASH-R vs DASH-Sep, negative lookup
    res["fig10_separation"] = {
        "dash_r": [R.summary(g, "dash_r", n, "find_miss") for n in R.SIZES],
        "dash_sep": [R.summary(g, "dash_sep", n, "find_miss") for n in R.SIZES],
        "delta_percent": [R.delta(g, "dash_sep", "dash_r", n, "find_miss") for n in R.SIZES],
        "bands_disjoint": [R.disjoint(g, "dash_sep", "dash_r", n, "find_miss") for n in R.SIZES]}
    # Fig. 13: tag width
    res["fig13_width"] = {
        arm: {m: [R.median(g, arm, n, m) for n in R.SIZES] for m in ("insert", "find_miss")}
        for arm in ("dash_base", "redash_2b", "redash")}
    res["fig13_redash_vs_redash_2b_percent"] = {
        m: [R.delta(g, "redash", "redash_2b", n, m) for n in R.SIZES] for m in R.METRICS}
    # Tables 2 and 3
    res["table2"] = step_table(g, TABLE2)
    res["table3"] = step_table(g, TABLE3)
    # Section 3.6: split time of ReDASH-2B (positional split) vs DASH-Sep16, per size
    res["section3_6_split_redash_2b_vs_dash_sep16_percent"] = [
        R.delta(g, "redash_2b", "dash_sep16", n, "split_p50") for n in R.SIZES]
    return res


def finegrid_numbers(keys):
    """Fig. 12: DASH-Sep (14 slots) and DASH-Sep16 against DASH-Base on 12 sizes."""
    g = R.load_grid("finegrid")[keys]
    sizes = sorted({n for _, n in g})
    return {"sizes": sizes, **{
        arm: {m: [R.delta(g, arm, "dash_base", n, m) for n in sizes] for m in ("find_hit", "find_miss")}
        for arm in ("dash_sep", "dash_sep16")}}


def hasher_numbers(keys):
    """Fig. 14 (DASH-Base: SipHash/AHash/FxHash from data/hashers, MurmurHash from
    data/hashers_murmur) and Fig. 15 (split time, DASH-Base and ReDASH, data/hashers_split).
    Each hash function is compared with the FoldHash arm of its own processes."""
    gC, gM, gD = (R.load_grid(n)[keys] for n in ("hashers", "hashers_murmur", "hashers_split"))
    fig14 = {}
    for label, g, arm in (("SipHash", gC, "dash_base__sip"), ("MurmurHash", gM, "dash_base__murmur"),
                          ("AHash", gC, "dash_base__ahash"), ("FxHash", gC, "dash_base__fx")):
        fig14[label] = {m: [R.delta(g, arm, "dash_base", n, m) for n in R.SIZES]
                        for m in ("insert", "find_hit", "find_miss")}
    fig15 = {}
    for label, arm, base in (("DASH-Base, SipHash", "dash_base__sip", "dash_base"),
                             ("DASH-Base, MurmurHash", "dash_base__murmur", "dash_base"),
                             ("ReDASH, SipHash", "redash__sip", "redash"),
                             ("ReDASH, MurmurHash", "redash__murmur", "redash")):
        fig15[label] = [R.delta(gD, arm, base, n, "split_p50") for n in R.SIZES]
    return {"fig14_percent_vs_foldhash": fig14, "fig15_split_percent_vs_foldhash": fig15}


def strkey_numbers():
    """Section 5.3: 16- and 32-byte string keys, DASH-Base / ReDASH-2B / ReDASH."""
    G = R.load_grid("strkey", modes=("L16", "L32"))
    out = {}
    for L, g in G.items():
        out[L] = {
            "redash_2b_vs_dash_base": {m: [R.delta(g, "redash_2b", "dash_base", n, m) for n in R.SIZES] for m in R.METRICS},
            "redash_vs_dash_base": {m: [R.delta(g, "redash", "dash_base", n, m) for n in R.SIZES] for m in R.METRICS},
            "redash_vs_redash_2b": {m: [R.delta(g, "redash", "redash_2b", n, m) for n in R.SIZES] for m in R.METRICS}}
    return out


def callgrind_numbers(keys):
    """Fig. 11: simulated read misses per lookup (median over the recorded repeats)."""
    rows = [r for r in csv.DictReader(open(R.DATA / "callgrind" / "summary.csv")) if r["keys"] == keys]
    out = {}
    for phase in ("find_miss", "find_hit"):
        for level, col in (("L1", "D1mr"), ("L3", "DLmr")):
            for arm in ("dash_r", "dash_sep"):
                # Recorded data names the arms as measured; scripts/run_callgrind.py uses
                # the public crate names.
                raw = [k for k, v in R.ARM.items() if v == arm][0]
                out[f"{phase}|{level}|{arm}"] = [
                    st.median(int(r[col]) / int(r["MEAS"]) for r in rows
                              if r["variant"] in (raw, arm) and r["phase"] == phase and int(r["N"]) == n)
                    for n in R.SIZES]
    return out


def dragonfly_numbers(path=R.DATA / "dragonfly" / "runs.csv"):
    """Fig. 16: Dashtable (Dragonfly, DASH geometry, memory initialised before timing) vs
    ReDASH with XXH3 and with FoldHash, random keys; median of 21 per point. `path` is the
    runs.csv of scripts/run_dragonfly.sh."""
    D = defaultdict(list)
    with open(path, newline="") as f:
        for r in csv.DictReader(f):
            D[R.arm_name(r["arm"]), r["alloc"], int(r["n"])].append(r)
    out = {}
    for label, name in R.DRAGONFLY.items():
        key = (name, "prefault")
        assert all(len(D[key + (n,)]) == 21 for n in R.SIZES), key
        out[label] = {m: [st.median(float(r[m]) for r in D[key + (n,)]) for n in R.SIZES]
                      for m in ("insert_ns", "hit_ns", "miss_ns")}
    return out


def table4_numbers():
    """Table 4 (random keys, 3*10^7 keys inserted one by one, median of 3 processes); see
    timeline_analysis.py for the definitions, including the longest insertion's exclusion of
    isolated stalls."""
    return timeline_analysis.table4()


def key_family_numbers():
    """Section 5.5: which (hash function, key family, size) cells of the structured-key suite
    failed (insertion panicked or the segment pool ran out), and the hash functions that
    handled every key family. One deterministic run; see bench/src/key_families.rs."""
    failed, hashers = [], {}
    with open(R.DATA / "key_families" / "key_families.csv", newline="") as f:
        for r in csv.DictReader(f):
            ok = r["status"] == "ok" and r["pool_exhausted"] == "0" and r["wrong_values"] == "0"
            name = f"{R.arm_name(r['arm'])}/{r['hasher']}"
            hashers[name] = hashers.get(name, True) and ok
            if not ok:
                failed.append(f"{name} {r['family']} n={r['n']} ({r['status']})")
    return {"failed": failed, "handled_every_family": sorted(h for h, ok in hashers.items() if ok)}


def redash64_numbers():
    """Section 5.1, ReDASH-64 (data/redash64/, one run with DASH-Base and ReDASH): changes
    relative to ReDASH and, for split time, DASH-Base, per key type and size; and whether the
    tables of ReDASH-64 and ReDASH occupy the same memory. Both key types, whatever --keys."""
    gg = R.load_grid("redash64")
    res = {"vs_redash_percent": {}, "split_vs_dash_base_percent": {}, "range_vs_redash_percent": {}}
    for keys, g in gg.items():
        res["vs_redash_percent"][keys] = {
            m: [R.delta(g, "redash_64", "redash", n, m) for n in R.SIZES] for m in R.METRICS}
        res["split_vs_dash_base_percent"][keys] = [
            R.delta(g, "redash_64", "dash_base", n, "split_p50") for n in R.SIZES]
    for m in R.METRICS:
        v = [x for keys in gg for x in res["vs_redash_percent"][keys][m]]
        res["range_vs_redash_percent"][m] = [min(v), max(v)]
    v = [x for keys in gg for x in res["split_vs_dash_base_percent"][keys]]
    res["range_split_vs_dash_base_percent"] = [min(v), max(v)]
    cols = ("seg_bytes", "segments", "dir_entries", "B_per_rec_all")
    same = {}
    for keys in gg:
        with open(R.DATA / "redash64" / f"mem_stats_{keys}.csv", newline="") as f:
            rows = {(r["variant"], int(r["n"])): r for r in csv.DictReader(f)}
        same[keys] = all(rows["redash_64", n][c] == rows["redash", n][c] for n in R.SIZES for c in cols)
    res["same_memory_as_redash"] = same
    return res


def main():
    ap = argparse.ArgumentParser(description="Print the values the paper reports, from data/.")
    ap.add_argument("--keys", default="random", choices=["random", "seq"])
    ap.add_argument("--json")
    a = ap.parse_args()
    res = {"keys": a.keys, "sizes": R.SIZES, **chain_numbers(a.keys),
           "fig12_capacity": finegrid_numbers(a.keys), **hasher_numbers(a.keys),
           "fig11_callgrind_read_misses_per_lookup": callgrind_numbers(a.keys)}
    if a.keys == "random":
        res["fig16_dragonfly"] = dragonfly_numbers()
        res["table4"] = table4_numbers()
        res["section5_2_page_cost"] = pagecost.numbers()
        res["section5_5_key_families"] = key_family_numbers()
    res["section5_3_string_keys"] = strkey_numbers()
    res["section5_1_redash_64"] = redash64_numbers()

    print(f"keys = {a.keys}; sizes = {' / '.join(map(str, R.SIZES))}; estimator = median of 21\n")
    print("Fig. 9: ReDASH vs DASH-Base, %")
    for m in R.METRICS:
        print(f"  {LABEL[m]:16s} {fmt(res['fig9_delta_percent'][m])}")
    print("Fig. 1: ReDASH latency, % of DASH-Base (median over sizes): " +
          ", ".join(f"{LABEL[m]} {v:.1f}" for m, v in res["fig1_percent_of_dash_base"].items()))
    for t in ("table2", "table3"):
        print(f"\n{t.capitalize()}: median over the six sizes of the change from the preceding row, %")
        for r in res[t]:
            print(f"  {r['step']:55s} " + "  ".join(f"{pct(r[m]):>5s}" for m in R.METRICS)
                  + "   (" + " / ".join(f"{r[m]:+.1f}" for m in R.METRICS) + ")")
    print("Section 3.6: split time, ReDASH-2B vs DASH-Sep16, per size, %: "
          + fmt(res["section3_6_split_redash_2b_vs_dash_sep16_percent"]))
    s = res["fig10_separation"]
    print(f"\nFig. 10: DASH-Sep vs DASH-R, negative lookup, %: {fmt(s['delta_percent'])}  bands disjoint: {s['bands_disjoint']}")
    print("Fig. 12 (fine grid, vs DASH-Base, %), sizes " + " / ".join(map(str, res["fig12_capacity"]["sizes"])))
    for arm in ("dash_sep", "dash_sep16"):
        for m in ("find_miss", "find_hit"):
            print(f"  {R.PAPER[arm]:10s} {LABEL[m]:16s} {fmt(res['fig12_capacity'][arm][m])}")
    print("Fig. 13: ReDASH vs ReDASH-2B, %")
    for m in R.METRICS:
        print(f"  {LABEL[m]:16s} {fmt(res['fig13_redash_vs_redash_2b_percent'][m])}")
    print("Fig. 14: DASH-Base, % vs FoldHash")
    for h, d in res["fig14_percent_vs_foldhash"].items():
        print(f"  {h:10s} " + "; ".join(f"{LABEL[m]} {fmt(v)}" for m, v in d.items()))
    print("Fig. 15: split time, % vs FoldHash")
    for h, v in res["fig15_split_percent_vs_foldhash"].items():
        print(f"  {h:22s} {fmt(v)}")
    print("Fig. 11: simulated read misses per lookup")
    for k, v in res["fig11_callgrind_read_misses_per_lookup"].items():
        print(f"  {k:24s} " + " ".join(f"{x:.3f}" for x in v))
    if "fig16_dragonfly" in res:
        print("Fig. 16: ns per operation")
        for k, d in res["fig16_dragonfly"].items():
            print(f"  {k:17s} " + "; ".join(f"{m} " + " ".join(f"{x:.1f}" for x in v) for m, v in d.items()))
        print("Table 4 (3*10^7 random keys): " + "; ".join(
            f"{arm}: " + ", ".join(f"{k} {d[k]:.1f}" for k in ("mean_insertion_ns", "longest_insertion_us",
                                                             "positive_lookup_ns", "negative_lookup_ns"))
            for arm, d in res["table4"].items()))
    if "section5_2_page_cost" in res:
        pc = res["section5_2_page_cost"]
        print("Section 5.2: positive lookups, cross-page vs same-page groups, %: " + ", ".join(
            f"{k} {v:+.1f}" for k, v in pc["cross_page_penalty_percent"].items()))
        print("  share of ReDASH's penalty removed by huge pages, %: " + ", ".join(
            f"{n} {v:.0f}" for n, v in pc["redash_penalty_removed_by_thp_percent"].items()))
        t = pc["thp_vs_4k_find_hit_percent"]
        print("  positive lookup with huge pages vs 4 KB, %, sizes " + " / ".join(map(str, t["sizes"])))
        for impl in ("dash_base", "redash"):
            print(f"    {impl:10s} {fmt(t[impl])}")
        print("  huge-page coverage of the pool arena, %: " + ", ".join(
            f"{k} {v:.1f}" for k, v in pc["thp_coverage_percent"]["before"].items() if "thp" in k))
    if "section5_5_key_families" in res:
        kf = res["section5_5_key_families"]
        print("Section 5.5: structured-key suite, failed cells: " + "; ".join(kf["failed"]))
        print("  handled every key family: " + ", ".join(kf["handled_every_family"]))
    print("Section 5.3: string keys, %")
    for L, d in res["section5_3_string_keys"].items():
        for cmp_, dd in d.items():
            print(f"  {L} {cmp_:24s} " + "; ".join(f"{LABEL[m]} {fmt(v, 0)}" for m, v in dd.items()))
    r64 = res["section5_1_redash_64"]
    print("Section 5.1: ReDASH-64 vs ReDASH, %, both key types (data/redash64/)")
    for m in R.METRICS:
        lo, hi = r64["range_vs_redash_percent"][m]
        print(f"  {LABEL[m]:16s} " + "; ".join(
            f"{keys} {fmt(r64['vs_redash_percent'][keys][m])}" for keys in r64["vs_redash_percent"])
            + f"   range {lo:+.1f}..{hi:+.1f}")
    lo, hi = r64["range_split_vs_dash_base_percent"]
    print("  split time vs DASH-Base " + "; ".join(
        f"{keys} {fmt(v)}" for keys, v in r64["split_vs_dash_base_percent"].items())
        + f"   range {lo:+.1f}..{hi:+.1f}")
    print("  same memory as ReDASH (segment size, segments, directory, bytes per record): " + ", ".join(
        f"{keys} {v}" for keys, v in r64["same_memory_as_redash"].items()))
    if a.json:
        with open(a.json, "w") as f:
            json.dump(res, f, indent=1)
            f.write("\n")


if __name__ == "__main__":
    main()
