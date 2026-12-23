#!/usr/bin/env python3
"""Page cost of separated metadata and the effect of huge pages (Section 5.2).

    python3 scripts/pagecost.py [DIR]      # default data/pagecost (the paper's run)

DIR is the output of scripts/run_pagecost.sh:
  groups.log           one line per `pagecost groups` process: positive-lookup time of two
                       groups of home-bucket keys of equal memory footprint; in ReDASH the
                       group A keys' slot tags and records share a 4 KB page, the group B keys'
                       do not (in DASH-Base both share it)
  thp_coverage_*       how much of each pool arena is backed by huge pages, before and after
                       the grid (pagecost thp lines in *.log, or CSV with the columns arm, n,
                       ahp_arena_after_build_kb, arena_kb)
  thp_grid/            five_way_bench with DASH-Base and ReDASH on 4 KB and on huge pages,
                       random keys, nine sizes, 3 processes x 7 repetitions

Printed:
  cross-page penalty   per implementation and size: median over processes of each process's
                       fastest group-B pass, divided by the same for group A, minus 1
  removed by THP       1 - (ReDASH's penalty with huge pages) / (its penalty with 4 KB pages)
  THP vs 4 KB          change of the positive-lookup latency (median of 21) with huge pages
  coverage             AnonHugePages / size of the pool arena after the table is built
"""
import argparse
import csv
import re
import statistics as st
from collections import defaultdict
from pathlib import Path

import redash_data as R

DATA = R.DATA / "pagecost"
# Implementation names in the paper's groups log (`arm=`) -> the names of bench/src/pagecost.rs.
NAMES = {"base": "dash_base", "base_thp": "dash_base_thp"}
IMPLS = ("dash_base", "dash_base_thp", "redash", "redash_thp")
GRID_SIZES = [100000, 300000, 600000, 1000000, 3000000, 10000000, 13000000, 16000000, 30000000]


def key_values(path):
    """The key=value lines of a pagecost log, one dict per process."""
    rows = []
    for line in Path(path).read_text(encoding="latin-1").splitlines():
        if line.startswith("pid="):
            row = dict(re.findall(r"(\w+)=(\S+)", line))
            name = row.get("impl", row.get("arm"))
            row["impl"] = NAMES.get(name, name)
            rows.append(row)
    return rows


def groups(directory=DATA):
    """{(impl, n): {"same_ns", "cross_ns", "penalty_percent", "processes", ...}}."""
    cells = defaultdict(list)
    for r in key_values(Path(directory) / "groups.log"):
        # The paper's log also holds runs of other modes and of an address-based split.
        if r["mode"] == "groups" and r.get("split", "idxsets") == "idxsets":
            cells[r["impl"], int(r["n"])].append(r)
    out = {}
    for (impl, n), rows in cells.items():
        same = st.median(float(r["same_ns_min"]) for r in rows)
        cross = st.median(float(r["cross_ns_min"]) for r in rows)
        out[impl, n] = {"same_ns": same, "cross_ns": cross, "penalty_percent": 100 * (cross / same - 1),
                        "processes": len(rows),
                        "a_samepage": sorted({r["a_samepage"] for r in rows}),
                        "b_samepage": sorted({r["b_samepage"] for r in rows}),
                        "placement_digests": sorted({r["placement_digest"] for r in rows})}
    return out


def thp_removed(g):
    """{n: share (%) of ReDASH's cross-page penalty that huge pages remove}."""
    sizes = sorted(n for impl, n in g if impl == "redash")
    return {n: 100 * (1 - g["redash_thp", n]["penalty_percent"] / g["redash", n]["penalty_percent"])
            for n in sizes}


def coverage(path):
    """{(impl, n): share (%) of the pool arena backed by huge pages after the build}."""
    path = Path(path)
    out = {}
    if path.suffix == ".csv":
        for r in csv.DictReader(path.open()):
            impl = R.ARM.get(r["arm"], r["arm"]).replace("__", "_")
            out[impl, int(r["n"])] = 100 * int(r["ahp_arena_after_build_kb"]) / int(r["arena_kb"])
    else:
        for r in key_values(path):
            out[r["impl"], int(r["n"])] = 100 * int(r["anon_huge_kb"]) / int(r["arena_kb"])
    return out


def thp_grid(directory=DATA):
    """Positive-lookup change with huge pages, %, per size: {impl: [...]} and the sizes."""
    g = R.load_grid(Path(directory) / "thp_grid", modes=("random",))["random"]
    sizes = sorted({n for _, n in g})
    return sizes, {impl: [R.delta(g, f"{impl}__thp", impl, n, "find_hit") for n in sizes]
                   for impl in ("dash_base", "redash")}


def numbers(directory=DATA):
    """Everything Section 5.2 quotes from the page-cost experiment."""
    g = groups(directory)
    sizes, grid = thp_grid(directory)
    cov = {}
    for stage in ("before", "after"):
        for path in sorted(Path(directory).glob(f"thp_coverage_{stage}.*")):
            cov[stage] = coverage(path)
    return {"cross_page_penalty_percent": {f"{impl} {n}": v["penalty_percent"] for (impl, n), v in sorted(g.items())},
            "redash_penalty_removed_by_thp_percent": thp_removed(g),
            "thp_vs_4k_find_hit_percent": {"sizes": sizes, **grid},
            "thp_coverage_percent": {stage: {f"{impl} {n}": v for (impl, n), v in sorted(c.items())}
                                     for stage, c in cov.items()}}


def main():
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("directory", type=Path, nargs="?", default=DATA)
    d = ap.parse_args().directory.resolve()
    g = groups(d)
    print("Cross-page penalty of positive lookups (group B vs group A), %")
    for n in sorted({n for _, n in g}):
        print(f"  n={n:>9,}  " + "  ".join(f"{impl} {g[impl, n]['penalty_percent']:+5.1f}"
                                         for impl in IMPLS if (impl, n) in g))
    print("Share of ReDASH's penalty removed by huge pages, %: "
          + ", ".join(f"n={n:,} {v:.0f}" for n, v in thp_removed(g).items()))
    for (impl, n), v in sorted(g.items()):
        if len(v["placement_digests"]) != 1:
            print(f"  !! {impl} n={n}: placement differs between processes")
    for impl in ("dash_base", "redash"):
        for n in sorted({n for i, n in g if i == impl}):
            if (impl + "_thp", n) in g and g[impl, n]["placement_digests"] != g[impl + "_thp", n]["placement_digests"]:
                print(f"  !! {impl} n={n}: placement differs between 4 KB and huge pages")
    sizes, grid = thp_grid(d)
    print("Positive lookup with huge pages vs 4 KB pages, % (sizes " + " / ".join(str(n) for n in sizes) + ")")
    for impl, v in grid.items():
        print(f"  {impl:10s} " + " ".join(f"{x:+.1f}" for x in v))
    for stage in ("before", "after"):
        for path in sorted(d.glob(f"thp_coverage_{stage}.*")):
            print(f"Huge-page coverage of the pool arena ({stage} the grid), %: " + ", ".join(
                f"{impl} n={n:,} {v:.1f}" for (impl, n), v in sorted(coverage(path).items())))


if __name__ == "__main__":
    main()
