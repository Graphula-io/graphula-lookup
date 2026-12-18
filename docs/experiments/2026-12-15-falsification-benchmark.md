# Falsification Benchmark: `graphula-lookup` vs. `sqlite3` and `scipy.spatial.cKDTree`

- **Date:** 2026-12-16
- **Command:** `python3 -B scripts/bench_falsification.py --binary target/release/graphula-lookup --sizes 100000,1000000 --queries 5000`
- **Synthetic stream:** Identical deterministic SplitMix64 (`seed = 0x20261215`) `[0, 100]^2` milli-unit coordinates across all engines (`build_ms` excludes Python row-tuple materialization for SQLite).
- **Suites:**
  1. `oblique_risk` ([oblique-risk-atlas2d.json](../../fixtures/oblique-risk-atlas2d.json)): 3 oblique regimes (`clear`, `review`, `alert`), zero axis-aligned ceilings.
  2. `tiered_slo` ([tiered-slo-atlas2d.json](../../fixtures/tiered-slo-atlas2d.json)): 6 regimes across 4 verdicts (`healthy`, `throttle`, `escalate`, `shed`), combining oblique load+error coupling with hard safety caps.
- **Sample counts:** `n_uni = 5,000`, `rust_cb_iters = 50`, `rust_cf_n = 500`; SQLite `pk_n = 500`, `knn_n = 200`, `cb_iters = 5`; `cKDTree` `n_near5 = 1,083` (`oblique_risk 100k`) / `1,085` (`1M`), `1,679` (`tiered_slo 100k`) / `1,600` (`1M`), `n_near05 = 111` (`oblique_risk`), `170` (`tiered_slo 100k`) / `188` (`1M`).

---

## 1. Latency & Build Scaling (`N = 100,000` and `N = 1,000,000`, `Q = 5,000`)

| Suite | `N` | Engine | Build (`ms`) | `locate` (`us`) | `k=5` NN (`us`, full / raw) | Sorted Cliff-Band 50 (`us`) | `partial` (`us`) | `counterfactual` (`us`) |
|---|---|---|---|---|---|---|---|---|
| `oblique_risk` | `100k` | `graphula-lookup` | `10.02` | `0.11` | `1.13` / `0.35` | `8.22` (`21,867` hits) | `1.55` | `1.93` |
| `oblique_risk` | `100k` | `scipy.cKDTree` | `17.46` | `—` | `0.79` | `—` | `—` | `—` |
| `oblique_risk` | `100k` | `sqlite3` (indexed) | `97.67` | `0.98` *(PK)* | `538.71` | `37,901.18` (`21,867` hits) | `—` | `—` |
| `tiered_slo` | `100k` | `graphula-lookup` | `10.28` | `0.13` | `1.20` / `0.38` | `10.81` (`32,743` hits) | `1.90` | `2.52` |
| `tiered_slo` | `100k` | `scipy.cKDTree` | `16.77` | `—` | `0.69` | `—` | `—` | `—` |
| `tiered_slo` | `100k` | `sqlite3` (indexed) | `98.38` | `1.02` *(PK)* | `424.80` | `81,823.41` (`32,743` hits) | `—` | `—` |
| `oblique_risk` | `1M` | `graphula-lookup` | `105.75` | `0.11` (`p99=0.21`) | `1.82` / `0.40` | `9.53` (`216,660` hits) | `1.59` | `2.27` |
| `oblique_risk` | `1M` | `scipy.cKDTree` | `211.43` | `—` | `1.37` | `—` | `—` | `—` |
| `oblique_risk` | `1M` | `sqlite3` (indexed) | `1,200.16` | `1.11` *(PK)* | `5,015.98` | `363,819.07` (`216,660` hits) | `—` | `—` |
| `tiered_slo` | `1M` | `graphula-lookup` | `120.28` | `0.13` (`p99=0.29`) | `1.84` / `0.43` | `15.83` (`327,999` hits) | `1.94` | `2.73` |
| `tiered_slo` | `1M` | `scipy.cKDTree` | `210.93` | `—` | `1.09` | `—` | `—` | `—` |
| `tiered_slo` | `1M` | `sqlite3` (indexed) | `1,175.18` | `1.13` *(PK)* | `3,914.97` | `839,684.76` (`327,999` hits) | `—` | `—` |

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

## 3. Optimization Delta (`bc16335` Baseline vs. Post-Perf at `N = 1,000,000`)

| Operation (`N = 1M`) | Before (`bc16335`) | After | Speedup | Main Driver |
|---|---|---|---|---|
| Build (`oblique` / `tiered`) | `190.22 / 206.09 ms` | `105.75 / 120.28 ms` | `1.80x / 1.71x` | Checked `i128` half-spaces, adaptive flat CSR scatter, LSD radix sort |
| `locate` (`k=0`) | `0.20 / 0.22 us` | `0.11 / 0.13 us` | `1.78x / 1.70x` | Checked `i128` `halfspace_eval_sign` & precomputed `CliffEdge` `inv_len_sq_f` |
| `k=5` NN (full report) | `5.02 / 3.58 us` | `1.82 / 1.84 us` | `2.75x / 1.95x` | Adaptive CSR `GridPoint` slices, insertion sort, stack `rat_to_string` |
| `k=5` NN (zero-alloc raw) | *(new API)* | `0.40 / 0.43 us` | `2.5x–3.5x` vs `cKDTree` | `RegimeIndex::locate_knn_raw` with caller-reused output buffer |
| Sorted Cliff-Band 50 | `17.39 / 33.99 us` | `9.53 / 15.83 us` | `1.82x / 2.15x` | Domain-tight tolerance band + checked `i128` `dist_sq_le_exact_fast` |
| `counterfactual` | `9.84 / 4.42 us` | `2.27 / 2.73 us` | `4.33x / 1.62x` | Adaptive fine CSR grid + stack `rat_to_string` |

---

## 4. M1 In-Process Python `ctypes` FFI vs. `scipy.spatial.cKDTree`

Measured in the same `M1` Python run (`lookup-bench-m1.json`) via `NativeRegimeIndex.from_rational_arrays` and `batch_locate_knn_raw_rat` (`k=5`, zero-copy contiguous `int64` NumPy buffers) against `scipy.spatial.cKDTree`:

| Suite | `N` | Engine | Build (`ms`) | `k=5` Uniform (`us`) | `k=5` `dist<=5` (`us`) | `k=5` `dist<=0.5` (`us`) | Cliff Violations |
|---|---|---|---|---|---|---|---|
| `oblique_risk` | `100k` | `python_ctypes_ffi` | `21.01` | **`0.529`** (`1.47x` faster) | **`0.500`** | **`0.682`** | **`0`** |
| `oblique_risk` | `100k` | `scipy.cKDTree` | `17.99` | `0.780` | `0.740` | `0.800` | `54.05%` *(dist<=0.5)* |
| `tiered_slo` | `100k` | `python_ctypes_ffi` | `21.58` | **`0.561`** (`1.35x` faster) | **`0.521`** | **`0.666`** | **`0`** |
| `tiered_slo` | `100k` | `scipy.cKDTree` | `18.21` | `0.760` | `0.720` | `0.780` | `51.76%` *(dist<=0.5)* |
| `oblique_risk` | `1M` | `python_ctypes_ffi` | **`197.57`** | **`0.683`** (`1.60x` faster) | **`0.534`** | **`0.750`** | **`0`** |
| `oblique_risk` | `1M` | `scipy.cKDTree` | `222.11` | `1.090` | `0.880` | `0.910` | `15.32%` *(dist<=0.5)* |
| `tiered_slo` | `1M` | `python_ctypes_ffi` | **`210.55`** | **`0.785`** (`1.44x` faster) | **`0.582`** | **`0.627`** | **`0`** |
| `tiered_slo` | `1M` | `scipy.cKDTree` | `221.34` | `1.130` | `0.900` | `0.860` | `14.36%` *(dist<=0.5)* |

---

## 5. Honest Takeaways

1. **Where `graphula-lookup` wins decisively:**
   - **Faster build and zero-alloc `k=5` than `scipy.cKDTree` (both Rust & in-process Python):** At `N=1M`, pure Rust index construction takes `105.8–120.3 ms` (`1.75x–2.00x` faster than `cKDTree`), zero-alloc `locate_knn_raw` runs in `0.40–0.43 us`, and Python `ctypes` `batch_locate_knn_raw_rat` runs in `0.68–0.79 us` (`1.44x–1.60x` faster than `cKDTree` `1.09–1.13 us` straight from Python) with `0` boundary crossings (`cKDTree` crosses cliffs on `51.8%–54.1%` of `dist <= 0.5` queries at `100k` and `14.4%–15.3%` at `1M`).
   - **Oblique cliff-band ranking (`ORDER BY cliff_dist LIMIT 50`):** `9.53–15.83 us` at `N=1M` vs. `363.8–839.7 ms` in indexed `sqlite3` (**`38,169x–53,055x` faster**, matching exact hit counts).
   - **Provable partial-query early exit:** On `tiered_slo` (`N=1M`), `17.30%` of single-axis queries settle to `determined` in `1.94 us` with `0` false certainty; on `oblique_risk`, `0.0%` early-exit proves it never guesses when neither axis suffices.
   - **Sub-130ns exact `locate` (`0.11–0.13 us`) & `2.27–2.73 us` certified `counterfactual`** at `N=1M`.
2. **Where baselines win:**
   - `sqlite3` handles primary-key lookups (`1.0–1.1 us`) and relational SQL joins (`graphula-lookup` is not a general RDBMS).
   - Full string-materialized `LocateReport` (`1.82–1.84 us` at `N=1M`) allocates neighbor coordinate strings and IDs, making it `~1.3x–1.7x` slower than raw numeric-only `cKDTree` (`1.09–1.37 us`) when string IDs/rationals are requested per neighbor (use `locate_knn_raw` or `NativeRegimeIndex.batch_locate_knn_raw_rat` when raw distance + record index suffice).

---

## 6. M6 Re-Verification (`N = 1,000,000`, `Q = 5,000`)

Re-running `bench_falsification.py` after the `M6` anisotropic SoA CSR and LTO pass (`falsification-m6.json`) preserves **`0` cliff violations** and bit-for-bit cliff-band hit parity (`216,660` / `327,999`):
- **`python_ctypes_ffi` `k=5` NN (`N=1M`):** **`0.828 us`** uniform / `0.755 us` `dist<=5` (`oblique_risk`) and **`0.644 us`** uniform / `0.641 us` `dist<=5` (`tiered_slo`) vs. `scipy.spatial.cKDTree` at `1.43 us` and `1.45 us`.
- **Sorted Cliff-Band 50 (`N=1M`):** **`9.75 us`** (`oblique_risk`) and **`15.53 us`** (`tiered_slo`) vs. `sqlite3` at `400.88 ms` and `916.10 ms`.
