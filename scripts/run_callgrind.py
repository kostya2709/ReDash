#!/usr/bin/env python3
"""Cache simulation of positive and negative lookups (Fig. 11, Sections 4.3 and 5.2).

    python3 scripts/run_callgrind.py OUT [--sizes N ...] [--impls ...] [--keys ...]

Builds bench/src/cg_lookup.rs for x86-64-v3 (into target/x86-64-v3, so the native build is
not touched) and runs one Callgrind process per (size, implementation, key type, phase):

    valgrind --tool=callgrind --cache-sim=yes --branch-sim=no --simulate-hwpref=no
             --collect-atstart=no --toggle-collect=*cg_<phase>_phase*
             --I1=65536,16,64 --D1=49152,12,64 --LL=16777216,16,64

Events are collected only inside the phase function, 200,000 lookups (MEAS); the table is
built under the simulator first, so the caches are warm. The simulated caches are a 48 KiB
12-way first-level data cache and a 16 MiB 16-way last-level cache with 64-byte lines; the
simulation models no hardware prefetching, no TLB and no second-level cache. The x86-64-v3
target keeps the code free of AVX-512, which Valgrind does not support.

For every process the script keeps the raw Callgrind profile (`*.out`), the program's log
(`*.log`) and a JSON record of the counts; an interrupted run resumes where it stopped, and
saved profiles are re-verified against their recorded counts and SHA-256. It finishes by
writing OUT/summary.csv: one row per (implementation, keys, phase, N, repeat) with the
counts Ir, Dr, D1mr, DLmr, Dw, D1mw, DLmw. The paper reports read misses per lookup,
D1mr / MEAS (first level) and DLmr / MEAS (last level).

The paper's run: all six sizes, the four implementations, both key types, one repeat;
data/callgrind/ holds its summary.csv and manifest.json. The largest sizes take hours each.
"""
import argparse
import csv
import hashlib
import json
import os
import platform
import subprocess
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
EVENTS = ("Ir", "Dr", "D1mr", "DLmr", "Dw", "D1mw", "DLmw")
GEOMETRY = {"I1": "65536,16,64", "D1": "49152,12,64", "LL": "16777216,16,64"}
SIZES = [100000, 300000, 1000000, 3000000, 10000000, 30000000]
IMPLS = ["dash_r", "dash_sep", "dash_base", "redash"]
PHASES = ("find_miss", "find_hit")
TARGET_CPU = "x86-64-v3"


def build():
    """Build cg_lookup for TARGET_CPU and return the path of the executable."""
    target_dir = ROOT / "target" / TARGET_CPU
    env = {**os.environ, "RUSTFLAGS": f"-C target-cpu={TARGET_CPU}",
           "CARGO_TARGET_DIR": str(target_dir)}
    subprocess.run(["cargo", "build", "--release", "--locked", "-p", "redash-bench",
                    "--bin", "cg_lookup"], cwd=ROOT, env=env, check=True)
    return target_dir / "release" / "cg_lookup"


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def counts(profile):
    """The event totals of one Callgrind profile."""
    events = values = None
    for line in profile.read_text().splitlines():
        if line.startswith("events:"):
            events = line.split()[1:]
        elif line.startswith("summary:"):
            values = list(map(int, line.split()[1:]))
    if events is None or values is None or len(values) > len(events):
        raise ValueError(f"incomplete profile: {profile}")
    values += [0] * (len(events) - len(values))
    result = dict(zip(events, values))
    if not all(e in result for e in EVENTS) or result["Dr"] <= 0:
        raise ValueError(f"missing read events: {profile}")
    return {e: result[e] for e in EVENTS}


def run_cell(out, binary, meas, job):
    """Run (or resume) one Callgrind process and write its JSON record."""
    n, repeat, impl, keys, phase = job
    stem = f"n{n}.r{repeat}.{impl}.{keys}.{phase}"
    record, profile, log = (out / (stem + ext) for ext in (".json", ".out", ".log"))
    if record.exists():
        row = json.loads(record.read_text())
        if counts(profile) != {e: row[e] for e in EVENTS} or sha256(profile) != row["raw_sha256"]:
            raise ValueError(f"saved counts changed: {profile}")
        print(f"resume: {stem}", flush=True)
        return
    command = ["valgrind", "--tool=callgrind", "--cache-sim=yes", "--branch-sim=no",
               "--collect-atstart=no", f"--toggle-collect=*cg_{phase}_phase*",
               "--simulate-hwpref=no", *[f"--{k}={v}" for k, v in GEOMETRY.items()],
               f"--callgrind-out-file={profile}", str(binary)]
    print(f"running: {stem}", flush=True)
    start = time.monotonic()
    with log.open("w") as stream:
        subprocess.run(command, env={**os.environ, "IMPL": impl, "KEYS": keys, "N": str(n),
                                     "MEAS": str(meas)},
                       stdout=stream, stderr=subprocess.STDOUT, check=True)
    text = log.read_text()
    if (f"built n={n} meas={meas} find_hits={meas} find_miss_hits=0 keys={keys}" not in text
            or f"impl={impl}" not in text):
        raise ValueError(f"run did not confirm implementation, keys or counts: {stem}")
    row = {"variant": impl, "keys": keys, "phase": phase, "N": n, "MEAS": meas,
           "repeat": repeat, **counts(profile), "elapsed_seconds": time.monotonic() - start,
           "raw_sha256": sha256(profile)}
    record.write_text(json.dumps(row, indent=2) + "\n")
    print(f"done: {stem}: {row['elapsed_seconds']:.1f} s; read misses per lookup "
          f"L1 {row['D1mr'] / meas:.4f}, last level {row['DLmr'] / meas:.4f}", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("out", type=Path, help="output directory (created; resumable)")
    parser.add_argument("--sizes", nargs="+", type=int, default=SIZES)
    parser.add_argument("--impls", nargs="+", default=IMPLS, choices=IMPLS)
    parser.add_argument("--keys", nargs="+", default=["seq", "random"], choices=["seq", "random"])
    parser.add_argument("--meas", type=int, default=200000, help="lookups per phase")
    parser.add_argument("--repeats", type=int, default=1)
    parser.add_argument("--workers", type=int, default=2, help="concurrent Callgrind processes")
    args = parser.parse_args()
    if min(args.sizes) <= 0 or min(args.meas, args.repeats, args.workers) <= 0:
        parser.error("sizes, --meas, --repeats and --workers must be positive")

    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    built = build()
    protocol = {"binary_sha256": sha256(built), "geometry": GEOMETRY, "meas": args.meas,
                "valgrind": subprocess.check_output(["valgrind", "--version"], text=True).strip(),
                "hardware_prefetch_simulation": False,
                "collection": "toggle-collect on cg_find_hit_phase or cg_find_miss_phase",
                "warmup": "instrumentation active during construction; collection only in "
                          "the selected phase",
                "probe_order": "positive lookups, then negative lookups, in every process",
                "build_target": f"{TARGET_CPU} (RUSTFLAGS=-C target-cpu={TARGET_CPU})"}
    manifest = out / "manifest.json"
    binary = out / "cg_lookup"
    if manifest.exists():
        if json.loads(manifest.read_text())["protocol"] != protocol:
            raise SystemExit("the protocol or the executable changed; use a new output directory")
    else:
        binary.write_bytes(built.read_bytes())
        binary.chmod(0o755)
        manifest.write_text(json.dumps({
            "protocol": protocol, "platform": platform.platform(),
            "rustc": subprocess.check_output(["rustc", "-V"], text=True).strip(),
            "started": time.strftime("%Y-%m-%dT%H:%M:%S%z")}, indent=2) + "\n")
    if sha256(binary) != protocol["binary_sha256"]:
        raise SystemExit(f"{binary} changed since the run started")

    jobs = [(n, r, impl, keys, phase) for n in args.sizes for r in range(1, args.repeats + 1)
            for keys in args.keys for impl in args.impls for phase in PHASES]
    with ThreadPoolExecutor(max_workers=args.workers) as pool:
        list(pool.map(lambda job: run_cell(out, binary, args.meas, job), jobs))

    rows = [json.loads(p.read_text()) for p in sorted(out.glob("n*.json"))]
    fields = ["variant", "keys", "phase", "N", "MEAS", "repeat", *EVENTS, "elapsed_seconds",
              "raw_sha256"]
    with (out / "summary.csv").open("w", newline="") as stream:
        writer = csv.DictWriter(stream, fieldnames=fields)
        writer.writeheader()
        writer.writerows(rows)
    print(f"{len(rows)} profiles summarised in {out / 'summary.csv'}")


if __name__ == "__main__":
    main()
