# Falsification Benchmark: `graphula-lookup` vs. `sqlite3` and `scipy.spatial.cKDTree`

- **Date:** 2026-12-15
- **Command:** `python3 -B scripts/bench_falsification.py --binary target/release/graphula-lookup --sizes 100000,1000000 --queries 5000`
- **Synthetic stream:** Identical deterministic SplitMix64 (`seed = 0x20261215`) `[0, 100]^2` milli-unit coordinates across all engines (`build_ms` excludes Python row-tuple materialization for SQLite).
- **Suites:**
  1. `oblique_risk` ([oblique-risk-atlas2d.json](../../fixtures/oblique-risk-atlas2d.json)): 3 oblique regimes (`clear`, `review`, `alert`), zero axis-aligned ceilings.
  2. `tiered_slo` ([tiered-slo-atlas2d.json](../../fixtures/tiered-slo-atlas2d.json)): 6 regimes across 4 verdicts (`healthy`, `throttle`, `escalate`, `shed`), combining oblique load+error coupling with hard safety caps.
- **Baselines:**
  - `sqlite3` `3.51.2` (`:memory:`, indexed on `(x, y)` and `(verdict, x, y)`). Sample counts per suite: `pk_n = 500`, `knn_n = 200`, `cb_iters = 5`.
  - `scipy.spatial.cKDTree` `1.17.0` (`k=5` Euclidean neighbors). Sample counts: `n_uni = 5,000`; `oblique_risk` `n_near5 = 1,083` (`100k`) / `1,085` (`1M`), `n_near05 = 111`; `tiered_slo` `n_near5 = 1,679` (`100k`) / `1,600` (`1M`), `n_near05 = 170` (`100k`) / `188` (`1M`).
  - `graphula-lookup`: `n_uni = 5,000`, `rust_cb_iters = 50`, `rust_cf_n = 500`.

---

## 1. Latency & Build Scaling (`N = 100,000` and `N = 1,000,000`, `Q = 5,000`)

| Suite | `N` | Engine | Build (`ms`) | `locate` (`us`) | `k=5` NN (`us`) | Sorted Cliff-Band 50 (`us`) | `partial` (`us`) | `counterfactual` (`us`) |
|---|---|---|---|---|---|---|---|---|
| `oblique_risk` | `100k` | `graphula-lookup` | `23.97` | `0.23` | `1.87` | `11.10` (`21,867` hits) | `2.07` | `2.69` |
| `oblique_risk` | `100k` | `scipy.cKDTree` | `18.08` | `—` | `0.69` | `—` | `—` | `—` |
| `oblique_risk` | `100k` | `sqlite3` (indexed) | `101.05` | `0.97` *(PK)* | `559.65` | `37,606.35` (`21,867` hits) | `—` | `—` |
| `tiered_slo` | `100k` | `graphula-lookup` | `19.31` | `0.22` | `1.55` | `12.73` (`32,743` hits) | `2.40` | `3.30` |
| `tiered_slo` | `100k` | `scipy.cKDTree` | `16.79` | `—` | `0.72` | `—` | `—` | `—` |
| `tiered_slo` | `100k` | `sqlite3` (indexed) | `101.85` | `0.97` *(PK)* | `430.90` | `83,721.03` (`32,743` hits) | `—` | `—` |
| `oblique_risk` | `1M` | `graphula-lookup` | `190.22` | `0.20` (`p99=0.38`) | `5.02` | `17.39` (`216,660` hits) | `1.97` | `9.84` |
| `oblique_risk` | `1M` | `scipy.cKDTree` | `212.81` | `—` | `1.01` | `—` | `—` | `—` |
| `oblique_risk` | `1M` | `sqlite3` (indexed) | `1,182.51` | `1.10` *(PK)* | `5,020.97` | `373,573.11` (`216,660` hits) | `—` | `—` |
| `tiered_slo` | `1M` | `graphula-lookup` | `206.09` | `0.22` (`p99=0.38`) | `3.58` | `33.99` (`327,999` hits) | `2.41` | `4.42` |
| `tiered_slo` | `1M` | `scipy.cKDTree` | `216.38` | `—` | `1.37` | `—` | `—` | `—` |
| `tiered_slo` | `1M` | `sqlite3` (indexed) | `1,202.41` | `1.33` *(PK)* | `4,005.90` | `838,209.99` (`327,999` hits) | `—` | `—` |

Every sorted cliff-band run matched `sqlite3` exact segment `COUNT(*)` bit-for-bit (`21,867`, `32,743`, `216,660`, `327,999`).

---

## 2. Cliff-Violation Rate (`k=5` Neighbors) & Partial-Query Early-Exit

| Suite | `N` | `graphula-lookup` Cliff Violations | `cKDTree` Uniform Violation (`any` / `edge`) | `cKDTree` `dist<=5` Violation (`any` / `edge`) | `cKDTree` `dist<=0.5` Violation (`any` / `edge`) | `partial` Early-Exit Rate | `partial` False Certainty |
|---|---|---|---|---|---|---|---|
| `oblique_risk` | `100k` | **`0`** (`0.00%`) | `1.20%` / `0.43%` | `5.54%` / `1.99%` | `54.05%` / `19.46%` | `0.00%` | **`0 / 5000`** |
| `tiered_slo` | `100k` | **`0`** (`0.00%`) | `1.78%` / `0.61%` | `5.30%` / `1.81%` | `51.76%` / `17.76%` | **`18.22%`** | **`0 / 5000`** |
| `oblique_risk` | `1M` | **`0`** (`0.00%`) | `0.34%` / `0.14%` | `1.57%` / `0.63%` | `15.32%` / `6.13%` | `0.00%` | **`0 / 5000`** |
| `tiered_slo` | `1M` | **`0`** (`0.00%`) | `0.54%` / `0.20%` | `1.69%` / `0.61%` | `14.36%` / `5.21%` | **`17.30%`** | **`0 / 5000`** |

---

## 3. Honest Takeaways

1. **Where `graphula-lookup` wins decisively:**
   - **Oblique cliff-band ranking (`ORDER BY cliff_dist LIMIT 50`):** `17.39–33.99 us` at `N=1M` vs. `373.6–838.2 ms` in indexed `sqlite3` (**`21,485x–24,662x` faster**, matching exact hit counts).
   - **Zero cliff violations (`0.00%`):** `scipy.cKDTree` returns cross-cliff neighbors on **`51.8%–54.1%`** of `dist <= 0.5` boundary queries at `N=100k` (`14.4%–15.3%` at `N=1M`), whereas `graphula-lookup` guarantees `0` crossings (verified via `classify_exact_bruteforce`).
   - **Provable partial-query early exit:** On `tiered_slo` (`N=1M`), `17.30%` of single-axis queries settle to `determined` in `2.41 us` with `0` false certainty (verified at 5 points across the missing axis); on `oblique_risk`, `0.0%` early-exit proves it never guesses when neither axis suffices.
   - **Sub-microsecond exact `locate` (`0.20–0.22 us`) & `4.42–9.84 us` certified `counterfactual`** at `N=1M`.
2. **Where baselines win:**
   - `sqlite3` handles primary-key lookups (`1.0–1.3 us`) and relational SQL joins (`graphula-lookup` is not a general RDBMS).
   - Unconstrained Euclidean `k`-NN without boundary safety is `~3.5–5x` faster in `scipy.cKDTree` (`1.01–1.37 us` vs. `3.58–5.02 us` at `N=1M`).
