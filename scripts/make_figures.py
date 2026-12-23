#!/usr/bin/env python3
"""Draw the paper's data figures from data/ into figures/ (PNG and PDF). Needs matplotlib.

    python3 scripts/make_figures.py [--keys random|seq]

Fig. 1 intro summary, Fig. 9 headline, Fig. 10 separation, Fig. 11 cache simulation,
Fig. 12 matched capacity, Fig. 13 tag width, Fig. 14 hash functions, Fig. 15 split time and hash
function, Fig. 16 Dragonfly's Dashtable. The paper's random-key figures are the default.
Values use the paper's estimator (median of 21); shaded bands are fastest..slowest of 21.
Fonts and sizes approximate the paper's; the plotted values are the same.
"""
import argparse
import statistics as st

import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt
import numpy as np

import paper_numbers as P
import redash_data as R

OUT = R.ROOT / "figures"
BLUE, AMBER, GREEN, RED, GREY = "#2A78D6", "#E69F00", "#009E73", "#E34948", "#555555"
TITLES = {"insert": "Insertion", "find_hit": "Positive lookup", "find_miss": "Negative lookup",
          "split_p50": "Split time"}
CM = 1 / 2.54


def configure():
    plt.rcParams.update({"font.family": "serif", "font.size": 8, "axes.titlesize": 9,
                         "axes.labelsize": 8, "xtick.labelsize": 7, "ytick.labelsize": 7,
                         "legend.fontsize": 7, "axes.spines.top": False,
                         "axes.spines.right": False, "mathtext.fontset": "cm"})
    OUT.mkdir(exist_ok=True)


def size_axis(ax, sizes):
    ax.set_xscale("log")
    ax.set_xticks(sizes)
    ax.set_xticklabels([f"{n / 1e6:g}M" if n >= 1e6 else f"{n // 1000}K" for n in sizes])
    ax.minorticks_off()
    ax.set_xlabel("Number of keys")
    ax.grid(axis="y", color="#dddddd", linewidth=.5)


def save(fig, name):
    fig.savefig(OUT / f"{name}.png", dpi=300)
    fig.savefig(OUT / f"{name}.pdf")
    plt.close(fig)
    print(f"wrote figures/{name}.png")


def line(ax, g, arm, metric, label, color, sizes=R.SIZES, band=True, style="-", marker="o"):
    data = [R.summary(g, arm, n, metric) for n in sizes]
    scale = 1000 if metric == "split_p50" else 1
    ax.plot(sizes, [r["median"] / scale for r in data], style, marker=marker, markersize=3,
            linewidth=1.2, label=label, color=color)
    if band:
        ax.fill_between(sizes, [r["low"] / scale for r in data], [r["high"] / scale for r in data],
                        color=color, alpha=.12, linewidth=0)
    size_axis(ax, sizes)
    ax.set_ylabel("Latency, µs" if scale == 1000 else "Latency, ns")


def log_x(ax, sizes=R.SIZES):
    ax.set_xscale("log")
    ax.set_xticks(sizes)
    ax.set_xticklabels(["$10^5$", "", "$10^6$", "", "$10^7$", ""])
    ax.minorticks_off()


def fig_intro(g):
    metrics = ["insert", "find_hit", "find_miss"]
    v = {m: st.median(100 + R.delta(g, "redash", "dash_base", n, m) for n in R.SIZES) for m in metrics}
    fig, ax = plt.subplots(figsize=(14 * CM, 4.8 * CM))
    x = np.arange(len(metrics))
    bars = ax.bar(x, [v[m] for m in metrics], width=.5, color=BLUE)
    ax.bar_label(bars, labels=[f"{v[m]:.1f}%" for m in metrics], padding=-14, fontsize=8, color="white")
    ax.set_xticks(x)
    ax.set_xticklabels(["Insertion", "Positive\nlookup", "Negative\nlookup"])
    ax.set_ylabel("Latency, % of DASH-Base")
    ax.set_ylim(0, 120)
    ax.axhline(100, color=GREY, linewidth=1, linestyle="--")
    ax.text(.98, 103, "DASH-Base = 100%", transform=ax.get_yaxis_transform(), ha="right",
            va="bottom", fontsize=7, color=GREY)
    ax.grid(axis="y", color="#dddddd", linewidth=.5)
    ax.set_axisbelow(True)
    fig.tight_layout(pad=.7)
    save(fig, "fig01-intro-summary")


def fig_headline(g):
    fig, axes = plt.subplots(2, 2, figsize=(14 * CM, 9.6 * CM))
    for ax, m in zip(axes.flat, R.METRICS):
        line(ax, g, "dash_base", m, "DASH-Base", GREY, band=False)
        line(ax, g, "redash", m, "ReDASH", BLUE, marker="s", band=False)
        ax.set_title(TITLES[m])
    fig.legend(*axes[0, 0].get_legend_handles_labels(), loc="upper center", ncol=2, frameon=False)
    fig.tight_layout(rect=(0, 0, 1, .91), pad=.6)
    save(fig, "fig09-headline")


def fig_separation(g):
    fig, ax = plt.subplots(figsize=(14 * CM, 6.4 * CM))
    line(ax, g, "dash_r", "find_miss", "DASH-R", GREY, band=False)
    line(ax, g, "dash_sep", "find_miss", "DASH-Sep", BLUE, marker="s", band=False)
    fig.legend(*ax.get_legend_handles_labels(), loc="upper center", ncol=2, frameon=False)
    fig.tight_layout(rect=(0, 0, 1, .88), pad=.6)
    save(fig, "fig10-separation")


def fig_cache(keys):
    """Fig. 11: simulated read misses per lookup, DASH-R vs DASH-Sep; negative lookups (a, b)
    and positive lookups (c, d), L1 and the simulated last level."""
    cg = P.callgrind_numbers(keys)
    panels = (("find_miss", "L1", "(a) Negative, L1"), ("find_miss", "L3", "(b) Negative, L3"),
              ("find_hit", "L1", "(c) Positive, L1"), ("find_hit", "L3", "(d) Positive, L3"))
    fig, axes = plt.subplots(1, 4, figsize=(14 * CM, 4.8 * CM))
    for ax, (phase, level, title) in zip(axes, panels):
        for arm, label, color, marker in (("dash_r", "DASH-R", GREY, "o"), ("dash_sep", "DASH-Sep", BLUE, "s")):
            ax.plot(R.SIZES, cg[f"{phase}|{level}|{arm}"], marker=marker, color=color,
                    linewidth=1.1, markersize=3, label=label)
        size_axis(ax, R.SIZES)
        ax.set_xticks([1e5, 1e6, 1e7])
        ax.set_xticklabels(["100K", "1M", "10M"])
        ax.set_xlabel("Keys")
        ax.set_title(title)
        ax.set_ylim(bottom=0)
    axes[0].set_ylabel("Read misses / lookup")
    fig.legend(*axes[0].get_legend_handles_labels(), loc="upper center", ncol=2, frameon=False)
    fig.tight_layout(rect=(0, 0, 1, .88), pad=.4, w_pad=.6)
    save(fig, "fig11-cache")


def fig_matched(gB):
    """Fig. 12: DASH-Sep (14 slots) and DASH-Sep16 against DASH-Base on the fine grid."""
    sizes = sorted({n for a, n in gB if a == "dash_base"})
    fig, axes = plt.subplots(1, 2, figsize=(14 * CM, 5.0 * CM))
    for ax, m in zip(axes, ("find_miss", "find_hit")):
        for arm, label, color, style, marker in [("dash_base", "DASH-Base, 14 slots", GREY, "-", "o"),
                                                 ("dash_sep", "DASH-Sep, 14 slots", GREEN, "--", "^"),
                                                 ("dash_sep16", "DASH-Sep16, 16 slots", BLUE, "-", "s")]:
            line(ax, gB, arm, m, label, color, sizes, band=False, style=style, marker=marker)
        ax.set_title(TITLES[m] + ", ns")
        ax.set_xticks([1e5, 1e6, 1e7])
        ax.set_xticklabels(["100K", "1M", "10M"])
        ax.set_xlabel("Keys")
        ax.set_ylabel("")
    fig.legend(*axes[0].get_legend_handles_labels(), loc="upper center", ncol=3, frameon=False,
               fontsize=6.5, columnspacing=.8, handlelength=1.5)
    fig.tight_layout(rect=(0, 0, 1, .88), pad=.4, w_pad=.8)
    save(fig, "fig12-matched")


def fig_width(g):
    fig, axes = plt.subplots(1, 2, figsize=(14 * CM, 5.5 * CM))
    for ax, m in zip(axes, ("insert", "find_miss")):
        for arm, label, color, style, marker in [("dash_base", "DASH-Base", GREY, "-", "o"),
                                                 ("redash_2b", "ReDASH-2B (two-byte tag)", GREEN, "--", "^"),
                                                 ("redash", "ReDASH (one-byte tag)", BLUE, "-", "s")]:
            line(ax, g, arm, m, label, color, style=style, marker=marker)
        ax.set_title(TITLES[m])
    fig.legend(*axes[0].get_legend_handles_labels(), loc="upper center", ncol=3, frameon=False, fontsize=7)
    fig.tight_layout(rect=(0, 0, 1, .85), pad=.6)
    save(fig, "fig13-width")


def fig_hashers(keys):
    h = P.hasher_numbers(keys)
    style = {"SipHash": (GREY, "-", "o"), "MurmurHash": (RED, "--", "v"),
             "AHash": (AMBER, "-.", "^"), "FxHash": (GREEN, ":", "D")}
    fig, axes = plt.subplots(1, 3, figsize=(14 * CM, 5.4 * CM))
    for ax, m, title in zip(axes, ("insert", "find_hit", "find_miss"),
                            ("(a) Insertion", "(b) Positive lookup", "(c) Negative lookup")):
        for lab, d in h["fig14_percent_vs_foldhash"].items():
            c, ls, mk = style[lab]
            ax.plot(R.SIZES, d[m], color=c, ls=ls, marker=mk, ms=3, lw=1.1, label=lab)
        ax.set_title(title)
        log_x(ax)
        ax.axhline(0, color="black", lw=.8)
    axes[0].set_ylabel("% vs FoldHash")
    fig.legend(*axes[0].get_legend_handles_labels(), loc="upper center", ncol=4, frameon=False, columnspacing=.8)
    fig.tight_layout(rect=(0, 0, 1, .88), pad=.6)
    save(fig, "fig14-hashers")

    fig, ax = plt.subplots(figsize=(9 * CM, 5.6 * CM))
    for lab, (c, ls, mk) in (("DASH-Base, SipHash", (GREY, "-", "o")), ("DASH-Base, MurmurHash", (RED, "--", "v")),
                             ("ReDASH, SipHash", (GREY, "-", "s")), ("ReDASH, MurmurHash", (RED, "--", "P"))):
        ax.plot(R.SIZES, h["fig15_split_percent_vs_foldhash"][lab], color=c, ls=ls, marker=mk, ms=3,
                lw=1.1, label=lab, mfc="white" if "ReDASH" in lab else c)
    log_x(ax)
    ax.axhline(0, color="black", lw=.8)
    ax.set_ylabel("Split time, % vs FoldHash")
    ax.set_ylim(-10, 100)
    ax.legend(fontsize=6, frameon=False, loc="upper center", ncol=2, columnspacing=.8, handlelength=2.2)
    fig.tight_layout(pad=.4)
    save(fig, "fig15-split-hash")


def fig_dashtable():
    d = P.dragonfly_numbers()
    look = {"Dashtable, XXH3": (GREY, "-", "o", None), "ReDASH, XXH3": (RED, "--", "s", "white"),
            "ReDASH, FoldHash": (RED, "-", "s", None)}
    fig, axes = plt.subplots(1, 3, figsize=(14 * CM, 5.4 * CM))
    for ax, (m, title) in zip(axes, (("insert_ns", "Insertion, ns"), ("hit_ns", "Positive lookup, ns"),
                                     ("miss_ns", "Negative lookup, ns"))):
        for lab, (c, ls, mk, mfc) in look.items():
            ax.plot(R.SIZES, d[lab][m], color=c, ls=ls, marker=mk, ms=3, lw=1.1, label=lab, mfc=mfc or c)
        log_x(ax)
        ax.set_title(title, fontsize=7)
        ax.set_ylim(bottom=0)
        ax.set_xlabel("Keys", fontsize=6)
    fig.legend(*axes[0].get_legend_handles_labels(), loc="upper center", ncol=3, fontsize=6,
               frameon=False, handlelength=2.2)
    fig.tight_layout(pad=.4, rect=(0, 0, 1, .9))
    save(fig, "fig16-dashtable")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--keys", default="random", choices=["random", "seq"])
    keys = ap.parse_args().keys
    configure()
    g = R.load_grid("chain")[keys]
    fig_intro(g)
    fig_headline(g)
    fig_separation(g)
    fig_cache(keys)
    fig_matched(R.load_grid("finegrid")[keys])
    fig_width(g)
    fig_hashers(keys)
    if keys == "random":
        fig_dashtable()


if __name__ == "__main__":
    main()
