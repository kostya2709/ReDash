# Insert timeline: results_insert_timeline_icelake_v2

3 sweeps; per-insert ns include the timer floor (cycles min/median/p99 seen: [(22, 28, 30), (24, 28, 30), (24, 30, 30), (26, 26, 30), (26, 28, 30), (26, 28, 32), (26, 28, 34), (26, 30, 32), (28, 28, 30), (28, 30, 32), (28, 30, 34), (28, 32, 34), (28, 32, 36), (30, 30, 32), (30, 32, 32), (30, 32, 34)]; ns/cycle [0.5]). Values: median over sweeps.

## keys = seq

**inserts 0..1e6** (per-insert ns INCLUDE the 15 ns timer floor; 'batch mean' = growth run without per-op timer, build time / n; max pause: median / worst over sweeps)

| arm | batch mean | per-op mean | p50 | p99 | p99.9 | p99.99 | max pause | >1 µs | >10 µs | >100 µs | time in >10 µs | build (batch) s | ins faults |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| abseil | 41.1 | 65.9 | 48 | 195 | 444 | 675 | 5.35 / 5.47 ms | 81 | 17 | 6 | 17.0% | 0.041 | 0 |
| abseil_reserved | 75.7 | 163.4 | 150 | 491 | 578 | 8337 | 0.02 / 0.02 ms | 206 | 10 | 0 | 0.1% | 0.076 | 0 |
| abseil_nowarm | 62.2 | 89.5 | 47 | 168 | 424 | 641 | 19.23 / 19.52 ms | 81 | 23 | 9 | 41.1% | 0.062 | 17416 |
| hashbrown | 36.1 | 74.8 | 51 | 181 | 411 | 746 | 9.04 / 9.12 ms | 88 | 17 | 7 | 23.7% | 0.036 | 0 |
| dash_base | 53.4 | 84.5 | 59 | 186 | 9255 | 10368 | 0.06 / 0.06 ms | 2069 | 206 | 0 | 2.9% | 0.053 | 5 |
| redash | 32.6 | 64.4 | 55 | 151 | 3805 | 4816 | 0.02 / 0.02 ms | 1595 | 13 | 0 | 0.3% | 0.033 | 5 |

**inserts 0..1e7** (per-insert ns INCLUDE the 15 ns timer floor; 'batch mean' = growth run without per-op timer, build time / n; max pause: median / worst over sweeps)

| arm | batch mean | per-op mean | p50 | p99 | p99.9 | p99.99 | max pause | >1 µs | >10 µs | >100 µs | time in >10 µs | build (batch) s | ins faults |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| abseil | 61.2 | 104.8 | 77 | 348 | 547 | 8389 | 42.91 / 44.53 ms | 1238 | 132 | 10 | 8.8% | 0.612 | 0 |
| abseil_reserved | 77.5 | 165.1 | 152 | 492 | 578 | 8570 | 0.11 / 0.12 ms | 2061 | 119 | 1 | 0.1% | 0.775 | 0 |
| abseil_nowarm | 81.8 | 129.6 | 80 | 366 | 555 | 8350 | 146.25 / 151.85 ms | 1296 | 180 | 12 | 22.8% | 0.818 | 139275 |
| hashbrown | 48.4 | 137.2 | 107 | 374 | 594 | 7650 | 68.77 / 72.77 ms | 1614 | 110 | 10 | 10.2% | 0.484 | 0 |
| dash_base | 91.5 | 174.4 | 154 | 522 | 9805 | 11121 | 0.13 / 0.14 ms | 18418 | 7890 | 1 | 5.0% | 0.915 | 5 |
| redash | 68.3 | 125.8 | 104 | 366 | 4422 | 8778 | 0.06 / 0.13 ms | 17803 | 183 | 0 | 0.2% | 0.683 | 5 |

**inserts 0..3e7** (per-insert ns INCLUDE the 15 ns timer floor; 'batch mean' = growth run without per-op timer, build time / n; max pause: median / worst over sweeps)

| arm | batch mean | per-op mean | p50 | p99 | p99.9 | p99.99 | max pause | >1 µs | >10 µs | >100 µs | time in >10 µs | build (batch) s | ins faults |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| abseil | 75.9 | 140.5 | 126 | 459 | 596 | 8632 | 170.85 / 177.20 ms | 5042 | 757 | 13 | 8.3% | 2.278 | 0 |
| abseil_reserved | 78.3 | 166.4 | 153 | 493 | 587 | 8541 | 0.12 / 0.13 ms | 6301 | 372 | 2 | 0.1% | 2.349 | 0 |
| abseil_nowarm | 105.7 | 176.6 | 133 | 472 | 609 | 8480 | 569.86 / 573.97 ms | 5345 | 608 | 18 | 21.9% | 3.171 | 557069 |
| hashbrown | 66.9 | 198.2 | 180 | 520 | 693 | 8074 | 276.32 / 288.01 ms | 8273 | 561 | 14 | 9.6% | 2.006 | 0 |
| dash_base | 112.5 | 214.6 | 182 | 560 | 10011 | 11329 | 0.14 / 0.14 ms | 65296 | 30433 | 3 | 5.2% | 3.376 | 5 |
| redash | 84.1 | 167.7 | 162 | 499 | 4281 | 8896 | 0.13 / 0.13 ms | 38987 | 535 | 2 | 0.2% | 2.522 | 5 |

**jitter-filtered tail** (ordinary inserts > 5 µs excluded by the ordinary-insert rule (author decision 2026-12-20: treated as OS/VM jitter; the cause is not measured); growth-event inserts never excluded; median over sweeps, max: median / worst over sweeps; the unfiltered table above keeps every insert)

*inserts 0..1e6*

| arm | excluded | excluded share | their share of insert time | p99 | p99.9 | p99.99 | filtered max | >10 µs | >100 µs | time in >10 µs |
|---|---|---|---|---|---|---|---|---|---|---|
| abseil | 68 | 0.0068% | 0.96% | 194 | 438 | 567 | 5348.7 / 5465.6 µs | 10 | 6 | 17.0% |
| abseil_reserved | 203 | 0.0203% | 1.01% | 490 | 573 | 664 | 4.7 / 5.0 µs | 0 | 0 | 0.0% |
| abseil_nowarm | 64 | 0.0064% | 0.65% | 168 | 416 | 554 | 19233.9 / 19524.0 µs | 11 | 9 | 41.2% |
| hashbrown | 72 | 0.0072% | 0.80% | 180 | 401 | 585 | 9037.1 / 9117.3 µs | 11 | 7 | 23.8% |
| dash_base | 84 | 0.0084% | 0.99% | 185 | 9242 | 10273 | 26.8 / 63.3 µs | 193 | 0 | 2.7% |
| redash | 69 | 0.0069% | 0.90% | 150 | 3769 | 4549 | 22.3 / 23.6 µs | 8 | 0 | 0.2% |

*inserts 0..1e7*

| arm | excluded | excluded share | their share of insert time | p99 | p99.9 | p99.99 | filtered max | >10 µs | >100 µs | time in >10 µs |
|---|---|---|---|---|---|---|---|---|---|---|
| abseil | 1196 | 0.0120% | 1.07% | 345 | 543 | 669 | 42912.0 / 44535.0 µs | 13 | 9 | 8.2% |
| abseil_reserved | 2015 | 0.0201% | 1.06% | 491 | 574 | 649 | 5.0 / 5.0 µs | 0 | 0 | 0.0% |
| abseil_nowarm | 1239 | 0.0124% | 0.93% | 364 | 549 | 684 | 146246.1 / 151848.4 µs | 14 | 12 | 22.8% |
| hashbrown | 1497 | 0.0150% | 0.88% | 371 | 586 | 733 | 68766.5 / 72771.2 µs | 14 | 10 | 10.2% |
| dash_base | 1930 | 0.0193% | 1.07% | 520 | 9776 | 11041 | 53.9 / 63.3 µs | 7692 | 0 | 4.8% |
| redash | 1454 | 0.0145% | 1.03% | 363 | 4351 | 5001 | 33.4 / 36.0 µs | 97 | 0 | 0.1% |

*inserts 0..3e7*

| arm | excluded | excluded share | their share of insert time | p99 | p99.9 | p99.99 | filtered max | >10 µs | >100 µs | time in >10 µs |
|---|---|---|---|---|---|---|---|---|---|---|
| abseil | 4764 | 0.0159% | 1.04% | 457 | 587 | 759 | 170845.7 / 177197.3 µs | 15 | 11 | 8.1% |
| abseil_reserved | 6092 | 0.0203% | 1.08% | 492 | 580 | 695 | 5.0 / 5.0 µs | 0 | 0 | 0.0% |
| abseil_nowarm | 5040 | 0.0168% | 0.89% | 470 | 598 | 772 | 569863.9 / 573973.4 µs | 16 | 14 | 21.9% |
| hashbrown | 6641 | 0.0221% | 0.97% | 518 | 676 | 931 | 276323.9 / 288009.4 µs | 16 | 12 | 9.6% |
| dash_base | 7232 | 0.0241% | 1.06% | 558 | 9982 | 11204 | 107.4 / 125.6 µs | 29350 | 1 | 5.0% |
| redash | 5989 | 0.0200% | 1.06% | 497 | 4061 | 4985 | 59.7 / 128.0 µs | 165 | 0 | 0.0% |

**lookups at checkpoints** (1e6 hit / 1e6 miss, ns per lookup; median over sweeps)

| arm | hit 1e6 | miss 1e6 | hit 1e7 | miss 1e7 | hit 3e7 | miss 3e7 | bytes/key at 1e6 / 1e7 / 3e7 |
|---|---|---|---|---|---|---|---|
| abseil | 18.6 | 14.2 | 41.8 | 39.0 | 55.5 | 50.9 | 35.7 / 28.5 / 38.0 |
| abseil_reserved | 58.8 | 59.0 | 61.5 | 56.9 | 62.1 | 59.5 | 1140.9 / 114.1 / 38.0 |
| abseil_nowarm | 18.6 | 14.6 | 42.6 | 40.2 | 59.6 | 55.6 | 35.7 / 28.5 / 38.0 |
| hashbrown | 17.4 | 6.9 | 40.8 | 14.8 | 56.9 | 19.2 | 35.7 / 28.5 / 38.0 |
| dash_base | 28.4 | 16.4 | 57.9 | 40.1 | 67.7 | 46.9 | 34.7 / 27.7 / 31.7 |
| redash | 25.8 | 10.8 | 51.9 | 32.6 | 58.7 | 39.6 | 28.6 / 29.5 / 19.7 |

**split, directory-doubling / resize, and ordinary inserts over the whole run** (µs; median over sweeps, worst over sweeps in brackets; split = inserts that split a segment but did not double the directory; doubling/resize = DASH directory doubling or flat-table rehash)

| arm | splits | split p50 | split p99 | split max | doublings/resizes | largest doubling/resize insert | last doubling/resize insert | largest ordinary insert | overall max | overall max is (per sweep) | largest growth pause: split / dir_double / rehash | filtered max |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| abseil | 0 | — | — | — | 25 | 170845.7 [177197.3] | 170845.7 [177197.3] | 135.6 [166.4] | 170845.7 [177197.3] | doubling/resize, doubling/resize, doubling/resize | — / — / 170845.7 [177197.3] | 170845.7 [177197.3] |
| abseil_reserved | 0 | — | — | — | 0 | — | — | 120.0 [133.2] | 120.0 [133.2] | ordinary insert, ordinary insert, ordinary insert | — / — / — | 5.0 [5.0] |
| abseil_nowarm | 0 | — | — | — | 25 | 569863.9 [573973.4] | 569863.9 [573973.4] | 230.8 [244.9] | 569863.9 [573973.4] | doubling/resize, doubling/resize, doubling/resize | — / — / 569863.9 [573973.4] | 569863.9 [573973.4] |
| hashbrown | 0 | — | — | — | 25 | 276323.9 [288009.4] | 276323.9 [288009.4] | 125.1 [147.1] | 276323.9 [288009.4] | doubling/resize, doubling/resize, doubling/resize | — / — / 276323.9 [288009.4] | 276323.9 [288009.4] |
| dash_base | 56145 | 10.0 [10.2] | 18.3 [18.7] | 71.4 [94.4] | 10 | 107.4 [125.6] | 107.4 [125.6] | 136.7 [139.5] | 136.7 [139.5] | doubling/resize, ordinary insert, ordinary insert | 71.4 [94.4] / 107.4 [125.6] / — | 107.4 [125.6] |
| redash | 32695 | 4.5 [4.5] | 5.4 [5.4] | 28.0 [128.0] | 9 | 58.7 [59.7] | 58.7 [59.7] | 130.4 [131.4] | 130.4 [131.4] | ordinary insert, ordinary insert, ordinary insert | 28.0 [128.0] / 58.7 [59.7] / — | 59.7 [128.0] |

**resize events over the whole run** (sweep 1)

- abseil: 25 rehash
- abseil_reserved: 
- abseil_nowarm: 25 rehash
- hashbrown: 25 rehash
- dash_base: 56155 split, 10 dir_double
- redash: 32704 split, 9 dir_double

## keys = random

**inserts 0..1e6** (per-insert ns INCLUDE the 15 ns timer floor; 'batch mean' = growth run without per-op timer, build time / n; max pause: median / worst over sweeps)

| arm | batch mean | per-op mean | p50 | p99 | p99.9 | p99.99 | max pause | >1 µs | >10 µs | >100 µs | time in >10 µs | build (batch) s | ins faults |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| abseil | 43.9 | 64.0 | 46 | 168 | 414 | 616 | 5.70 / 5.83 ms | 75 | 16 | 7 | 17.9% | 0.044 | 0 |
| abseil_reserved | 75.1 | 168.2 | 155 | 498 | 586 | 8321 | 0.03 / 0.03 ms | 215 | 14 | 0 | 0.1% | 0.075 | 0 |
| abseil_nowarm | 63.7 | 93.5 | 47 | 195 | 446 | 676 | 19.50 / 19.94 ms | 78 | 34 | 9 | 41.6% | 0.064 | 17416 |
| hashbrown | 34.0 | 71.2 | 47 | 178 | 403 | 680 | 8.45 / 8.50 ms | 81 | 14 | 7 | 24.2% | 0.034 | 0 |
| dash_base | 55.5 | 85.5 | 60 | 191 | 9518 | 10669 | 0.06 / 0.07 ms | 2062 | 428 | 0 | 5.4% | 0.055 | 4 |
| redash | 32.8 | 60.8 | 53 | 156 | 3470 | 4687 | 0.03 / 0.05 ms | 1149 | 13 | 0 | 0.3% | 0.033 | 5 |

**inserts 0..1e7** (per-insert ns INCLUDE the 15 ns timer floor; 'batch mean' = growth run without per-op timer, build time / n; max pause: median / worst over sweeps)

| arm | batch mean | per-op mean | p50 | p99 | p99.9 | p99.99 | max pause | >1 µs | >10 µs | >100 µs | time in >10 µs | build (batch) s | ins faults |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| abseil | 61.6 | 103.3 | 75 | 344 | 548 | 6897 | 43.39 / 44.62 ms | 1212 | 83 | 10 | 8.8% | 0.616 | 0 |
| abseil_reserved | 75.7 | 166.6 | 154 | 495 | 581 | 8308 | 0.12 / 0.14 ms | 2089 | 166 | 1 | 0.2% | 0.757 | 0 |
| abseil_nowarm | 81.3 | 124.4 | 77 | 326 | 547 | 7799 | 144.24 / 150.91 ms | 1231 | 146 | 12 | 24.0% | 0.813 | 139275 |
| hashbrown | 48.0 | 129.3 | 102 | 335 | 582 | 7435 | 67.40 / 68.00 ms | 1536 | 108 | 10 | 10.6% | 0.480 | 0 |
| dash_base | 94.7 | 177.7 | 155 | 530 | 10038 | 11456 | 0.09 / 0.10 ms | 18482 | 10372 | 0 | 6.4% | 0.947 | 4 |
| redash | 67.7 | 123.4 | 101 | 385 | 4409 | 8899 | 0.12 / 0.13 ms | 17798 | 284 | 1 | 0.3% | 0.677 | 5 |

**inserts 0..3e7** (per-insert ns INCLUDE the 15 ns timer floor; 'batch mean' = growth run without per-op timer, build time / n; max pause: median / worst over sweeps)

| arm | batch mean | per-op mean | p50 | p99 | p99.9 | p99.99 | max pause | >1 µs | >10 µs | >100 µs | time in >10 µs | build (batch) s | ins faults |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| abseil | 76.6 | 144.1 | 128 | 475 | 630 | 8409 | 176.23 / 185.59 ms | 5679 | 382 | 14 | 8.5% | 2.297 | 0 |
| abseil_reserved | 76.9 | 167.6 | 154 | 498 | 592 | 8318 | 0.12 / 0.14 ms | 6385 | 525 | 2 | 0.2% | 2.308 | 0 |
| abseil_nowarm | 105.1 | 175.3 | 132 | 476 | 631 | 8484 | 577.62 / 586.22 ms | 5776 | 425 | 20 | 22.3% | 3.152 | 557069 |
| hashbrown | 67.4 | 184.6 | 165 | 497 | 668 | 7290 | 280.32 / 282.63 ms | 7170 | 446 | 14 | 9.9% | 2.022 | 0 |
| dash_base | 117.7 | 227.1 | 188 | 591 | 10401 | 11672 | 0.12 / 0.13 ms | 73322 | 44772 | 3 | 7.3% | 3.530 | 4 |
| redash | 84.9 | 171.7 | 172 | 509 | 4296 | 8882 | 0.13 / 0.15 ms | 39236 | 738 | 3 | 0.2% | 2.548 | 5 |

**jitter-filtered tail** (ordinary inserts > 5 µs excluded by the ordinary-insert rule (author decision 2026-12-20: treated as OS/VM jitter; the cause is not measured); growth-event inserts never excluded; median over sweeps, max: median / worst over sweeps; the unfiltered table above keeps every insert)

*inserts 0..1e6*

| arm | excluded | excluded share | their share of insert time | p99 | p99.9 | p99.99 | filtered max | >10 µs | >100 µs | time in >10 µs |
|---|---|---|---|---|---|---|---|---|---|---|
| abseil | 58 | 0.0058% | 0.85% | 167 | 408 | 544 | 5702.2 / 5827.4 µs | 10 | 7 | 18.0% |
| abseil_reserved | 206 | 0.0206% | 1.04% | 497 | 580 | 697 | 4.9 / 5.0 µs | 0 | 0 | 0.0% |
| abseil_nowarm | 62 | 0.0062% | 0.67% | 195 | 440 | 575 | 19497.2 / 19940.4 µs | 11 | 9 | 41.4% |
| hashbrown | 64 | 0.0064% | 0.78% | 178 | 390 | 577 | 8451.5 / 8497.7 µs | 11 | 7 | 24.4% |
| dash_base | 78 | 0.0078% | 0.84% | 190 | 9511 | 10640 | 29.6 / 69.2 µs | 423 | 0 | 5.4% |
| redash | 70 | 0.0070% | 0.94% | 156 | 3250 | 4376 | 24.3 / 51.3 µs | 5 | 0 | 0.1% |

*inserts 0..1e7*

| arm | excluded | excluded share | their share of insert time | p99 | p99.9 | p99.99 | filtered max | >10 µs | >100 µs | time in >10 µs |
|---|---|---|---|---|---|---|---|---|---|---|
| abseil | 1147 | 0.0115% | 0.99% | 342 | 544 | 668 | 43385.2 / 44619.3 µs | 13 | 10 | 8.7% |
| abseil_reserved | 2042 | 0.0204% | 1.10% | 494 | 576 | 664 | 5.0 / 5.0 µs | 0 | 0 | 0.0% |
| abseil_nowarm | 1181 | 0.0118% | 0.86% | 324 | 542 | 663 | 144240.4 / 150914.8 µs | 14 | 12 | 24.0% |
| hashbrown | 1433 | 0.0143% | 0.89% | 333 | 576 | 702 | 67400.5 / 68002.1 µs | 14 | 10 | 10.6% |
| dash_base | 1945 | 0.0195% | 0.98% | 529 | 10020 | 11381 | 78.0 / 90.9 µs | 10185 | 0 | 6.3% |
| redash | 1433 | 0.0143% | 1.09% | 382 | 4333 | 5024 | 37.0 / 70.0 µs | 102 | 0 | 0.1% |

*inserts 0..3e7*

| arm | excluded | excluded share | their share of insert time | p99 | p99.9 | p99.99 | filtered max | >10 µs | >100 µs | time in >10 µs |
|---|---|---|---|---|---|---|---|---|---|---|
| abseil | 4867 | 0.0162% | 1.01% | 473 | 617 | 834 | 176234.5 / 185587.4 µs | 15 | 12 | 8.4% |
| abseil_reserved | 6188 | 0.0206% | 1.10% | 496 | 584 | 710 | 5.0 / 5.0 µs | 0 | 0 | 0.0% |
| abseil_nowarm | 4974 | 0.0166% | 0.87% | 475 | 619 | 815 | 577623.1 / 586218.7 µs | 16 | 14 | 22.2% |
| hashbrown | 6178 | 0.0206% | 0.88% | 495 | 653 | 884 | 280323.9 / 282628.7 µs | 16 | 12 | 9.9% |
| dash_base | 7604 | 0.0253% | 0.99% | 588 | 10389 | 11592 | 118.6 / 121.4 µs | 44227 | 1 | 7.2% |
| redash | 6132 | 0.0204% | 1.10% | 507 | 4082 | 4993 | 104.7 / 106.7 µs | 199 | 1 | 0.1% |

**lookups at checkpoints** (1e6 hit / 1e6 miss, ns per lookup; median over sweeps)

| arm | hit 1e6 | miss 1e6 | hit 1e7 | miss 1e7 | hit 3e7 | miss 3e7 | bytes/key at 1e6 / 1e7 / 3e7 |
|---|---|---|---|---|---|---|---|
| abseil | 18.6 | 14.3 | 42.3 | 38.0 | 57.8 | 51.6 | 35.7 / 28.5 / 38.0 |
| abseil_reserved | 59.2 | 56.5 | 61.5 | 56.2 | 60.4 | 57.1 | 1140.9 / 114.1 / 38.0 |
| abseil_nowarm | 19.0 | 14.0 | 43.3 | 38.2 | 60.8 | 56.7 | 35.7 / 28.5 / 38.0 |
| hashbrown | 16.5 | 6.4 | 40.5 | 14.0 | 55.3 | 18.5 | 35.7 / 28.5 / 38.0 |
| dash_base | 28.7 | 16.7 | 59.4 | 40.7 | 68.7 | 49.5 | 34.7 / 27.7 / 34.3 |
| redash | 23.6 | 10.5 | 51.3 | 31.0 | 60.7 | 41.4 | 20.6 / 29.5 / 19.7 |

**split, directory-doubling / resize, and ordinary inserts over the whole run** (µs; median over sweeps, worst over sweeps in brackets; split = inserts that split a segment but did not double the directory; doubling/resize = DASH directory doubling or flat-table rehash)

| arm | splits | split p50 | split p99 | split max | doublings/resizes | largest doubling/resize insert | last doubling/resize insert | largest ordinary insert | overall max | overall max is (per sweep) | largest growth pause: split / dir_double / rehash | filtered max |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| abseil | 0 | — | — | — | 25 | 176234.5 [185587.4] | 176234.5 [185587.4] | 127.0 [137.9] | 176234.5 [185587.4] | doubling/resize, doubling/resize, doubling/resize | — / — / 176234.5 [185587.4] | 176234.5 [185587.4] |
| abseil_reserved | 0 | — | — | — | 0 | — | — | 124.9 [143.1] | 124.9 [143.1] | ordinary insert, ordinary insert, ordinary insert | — / — / — | 5.0 [5.0] |
| abseil_nowarm | 0 | — | — | — | 25 | 577623.1 [586218.7] | 577623.1 [586218.7] | 271.8 [274.1] | 577623.1 [586218.7] | doubling/resize, doubling/resize, doubling/resize | — / — / 577623.1 [586218.7] | 577623.1 [586218.7] |
| hashbrown | 0 | — | — | — | 25 | 280323.9 [282628.7] | 280323.9 [282628.7] | 118.1 [126.9] | 280323.9 [282628.7] | doubling/resize, doubling/resize, doubling/resize | — / — / 280323.9 [282628.7] | 280323.9 [282628.7] |
| dash_base | 60798 | 10.4 [10.6] | 18.8 [19.0] | 90.9 [112.4] | 10 | 118.6 [121.4] | 118.6 [121.4] | 118.5 [126.9] | 121.4 [126.9] | doubling/resize, doubling/resize, ordinary insert | 90.9 [112.4] / 118.6 [121.4] / — | 118.6 [121.4] |
| redash | 32752 | 4.5 [4.7] | 5.5 [5.7] | 68.7 [70.0] | 10 | 104.7 [106.7] | 104.7 [106.7] | 125.2 [152.7] | 125.2 [152.7] | doubling/resize, ordinary insert, ordinary insert | 68.7 [70.0] / 104.7 [106.7] / — | 104.7 [106.7] |

**resize events over the whole run** (sweep 1)

- abseil: 25 rehash
- abseil_reserved: 
- abseil_nowarm: 25 rehash
- hashbrown: 25 rehash
- dash_base: 60808 split, 10 dir_double
- redash: 32762 split, 10 dir_double

Peak RSS (VmHWM) includes the warmed heap (128 B/key + 128 MiB) for warmed arms; meaningful only for abseil_nowarm: seq 2003 MiB, random 2003 MiB
figure: timeline_s1.png
