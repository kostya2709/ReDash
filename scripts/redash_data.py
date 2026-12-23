"""Loading and the paper's estimator, shared by paper_numbers.py and make_figures.py.

Estimator (paper, Section 4.2): every value is the median of 21 measurements, i.e. of the
per-repetition values of 3 benchmark processes x 7 repetitions each, read from the
`*.perrun.csv` files. Split time is the median of the per-repetition split medians, skipping
repetitions in which no split happened. The band of a value is the fastest..slowest of the 21.
"""
import csv
import statistics as st
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DATA = ROOT / "data"
SIZES = [100000, 300000, 1000000, 3000000, 10000000, 30000000]
METRICS = ["insert", "find_hit", "find_miss", "split_p50"]

# Implementation names in the published data -> crate names in this repository. Arms that
# are not listed (intermediate steps measured in the same processes, see data/README.md)
# keep their recorded names.
ARM = {
    "dash_naive_tn": "dash_naive",
    "dash_naive_simd_tn": "dash_naive_simd",
    "dash_naive_simd_rawptr_tn": "dash_naive_simd_rawptr",
    "dash_naive_simd_rawptr_pool_tn": "dash_naive_simd_rawptr_pool",
    "dash_base_tn": "dash_base",
    "dash_r_tn": "dash_r",
    "dash_sep_tn": "dash_sep",
    "dash_sep16_tn": "dash_sep16",
    "redash_2b_tn": "redash_2b",
    "redash_sb64_tn": "redash",
    "dash_base_tn__sip": "dash_base__sip",
    "dash_base_tn__murmur": "dash_base__murmur",
    "redash_sb64_tn__sip": "redash__sip",
    "redash_sb64_tn__murmur": "redash__murmur",
    "dash_base_tn_thp": "dash_base__thp",
    "redash_sb64_tn_thp": "redash__thp",
}
# Fig. 16 rows in data/dragonfly/runs.csv.
DRAGONFLY = {
    "Dashtable, XXH3": "dfly_matched",
    "ReDASH, XXH3": "redash_xxh3",
    "ReDASH, FoldHash": "redash",
}


def arm_name(recorded):
    """The repository's name of an implementation recorded under `recorded`."""
    for suffix in ("_xxh3", ""):
        stem = recorded[:len(recorded) - len(suffix)]
        if recorded.endswith(suffix) and stem in ARM:
            return ARM[stem] + suffix
    return recorded
PAPER = {
    "dash_naive": "DASH-Naive", "dash_naive_simd": "+ SIMD",
    "dash_naive_simd_rawptr": "+ raw-pointer directory", "dash_naive_simd_rawptr_pool": "+ pool",
    "dash_base": "DASH-Base", "dash_r": "DASH-R", "dash_sep": "DASH-Sep", "dash_sep16": "DASH-Sep16",
    "redash_2b": "ReDASH-2B", "redash": "ReDASH",
}


def load_grid(name, modes=("random", "seq")):
    """data/<name>/<mode>_p{1,2,3}.perrun.csv -> {mode: {(arm, n): [[7 rows] per process]}}.
    `name` may also be the path of a directory in the same layout."""
    base = DATA / name
    out = {}
    for mode in modes:
        g = defaultdict(list)
        for p in (1, 2, 3):
            rows = defaultdict(list)
            with open(base / f"{mode}_p{p}.perrun.csv", newline="") as f:
                for r in csv.DictReader(f):
                    rows[ARM.get(r["variant"], r["variant"]), int(r["n"])].append(r)
            for k, v in rows.items():
                assert len(v) == 7, (name, mode, p, k, len(v))
                g[k].append(v)
        for k, v in g.items():
            assert len(v) == 3, (name, mode, k, len(v))
        out[mode] = g
    return out


def values(g, arm, n, metric):
    """The 21 measurements of one (implementation, size, metric)."""
    procs = g[arm, n]
    if metric == "split_p50":
        return [float(r["split_p50_ns"]) for proc in procs for r in proc if int(r["split_count"]) > 0]
    return [float(r[metric + "_ns"]) for proc in procs for r in proc]


def summary(g, arm, n, metric):
    v = values(g, arm, n, metric)
    if not v:
        raise ValueError(f"no measurement: {arm} {n} {metric}")
    return {"median": st.median(v), "low": min(v), "high": max(v), "measurements": len(v)}


def median(g, arm, n, metric):
    return summary(g, arm, n, metric)["median"]


def delta(g, arm, base, n, metric):
    """Change of `arm` relative to `base`, percent."""
    return 100 * (median(g, arm, n, metric) / median(g, base, n, metric) - 1)


def disjoint(g, a, b, n, metric):
    """True if the fastest..slowest bands of the two implementations do not overlap."""
    A, B = summary(g, a, n, metric), summary(g, b, n, metric)
    return A["high"] < B["low"] or B["high"] < A["low"]
