# Real-World Conditional 3D Benchmark: UCI Forest Covertype (`581,012` Total / `579,012` Indexed Rows)

- **Date:** 2026-12-18 (`M6` held-out & per-verdict KD-tree rerun)
- **Dataset:** UCI Forest Covertype (USFS public domain, clean-room `sklearn.datasets.fetch_covtype`), `581,012` total observations (`579,012` indexed rows, `2,000` disjoint held-out uniform queries, `500` near-cliff queries) on three exact integer axes (`Elevation` `[1859, 3858]`, `Slope` `[0, 66]`, `Horizontal_Distance_To_Fire_Points` `[0, 7173]`) inside `[1850, 3900] x [0, 70] x [0, 7200]`.
- **Command (`581k` full dataset + DuckDB 2.0.1):**
  ```sh
  .bench-venv/bin/python -B scripts/bench_realworld.py \
    --dataset covtype \
    --data-dir /path/to/scratch/datasets \
    --json-out /path/to/scratch/realworld-bench-m6.json
  ```
- **Offline CI smoke mode (no download, no DuckDB required):**
  ```sh
  python3 -B scripts/bench_realworld.py --dataset breast-cancer
  ```
- **Verdict distribution (`579,012` indexed rows, `covtype-3d-fire-v1`):** `low = 174,067`, `moderate = 243,021`, `elevated = 111,522`, `critical = 50,402` (total `579,012`; `0` outside domain).
- **Cross-engine parity checks:** `NativeCond3DIndex` matched exact NumPy `int64` classification 1-to-1 on every record, `cond3d-diff` (columnar array FFI, streaming JSONL FFI, and CLI JSONL) matched DuckDB and SQLite bit-for-bit at `161,137` flipped records (`27.8296%`), and `cliff_band(eps=12, limit=50)` matched DuckDB and SQLite bit-for-bit at `450,816` total band hits.

---

## 1. Where Each Engine Wins (Summary Scorecard)

| Workload (`N = 579,012` indexed) | Winner | Measurement | Notes |
|---|---|---|---|
| **In-memory 3D table load / ingest** | `DuckDB 2.0.1` | `6.11 ms` | Vectorized columnar scan from DataFrame vs. `47.23 ms` 3D CSR build and `99.68 ms` 4× Per-Verdict `cKDTree`. |
| **3D rollout diff `v1 -> v2` (batch scan)** | `DuckDB 2.0.1` | `2.39 ms` (16t) / `7.48 ms` (1t) | Evaluates arithmetic `CASE` expressions directly over columnar memory (`COUNT(*)` flips only); `graphula-lookup` FFI array (`206.04 ms`), streaming FFI JSONL (`276.26 ms`), and CLI JSONL (`285.73 ms`) also compute per-record two-sided 3D near-cliff drift and critical-`z` slab histograms. |
| **Cliff-safe 3D `k=5` NN (`0` violations)** | `graphula-lookup` | **`0.836 us/q`** uniform, **`1.024 us/q`** near-cliff | Anisotropic SoA 3D CSR grid with 6-face min-LB expansion delivers **`0` cliff violations (`0.00%`)**; **`1.84x` faster uniform** and **`1.37x` faster near-cliff** than `4x Per-Verdict cKDTree` (`1.54 / 1.40 us/q`), **`1,450x` faster** than 16t DuckDB (`1,211.82 us/q`), and **`6,536x` faster** than indexed SQLite (`5,463.73 us/q` box / `12,877.68 us/q` exact). |
| **Uncoordinated global / standardized `cKDTree`** | *(unsafe on cliffs)* | `1.53–1.85 us/q` | Even after z-score feature standardization (`1.76 / 1.69 us/q`), `cKDTree` violates cliffs on **`20.35%` uni / `63.80%` near** (raw) and **`3.80%` uni / `52.40%` near** (standardized). Partitioning into `4x Per-Verdict cKDTree` fixes safety (`0.00%`) at `99.68 ms` build and `1.54 / 1.40 us/q`. |
| **2D oblique cliff-band top-50** | `graphula-lookup` | **`72.73 us/q`** (`450,816` hits) | **`165x` faster** than 16t DuckDB (`12,022.56 us/q`), **`422x` faster** than 1t DuckDB (`30,726.14 us/q`), and **`6,315x` faster** than SQLite (`459,260.86 us/q`). |
| **Partial-axis early-exit certification** | `graphula-lookup` | `30.07 us/q`, `0` false certainties | Exact interval solver refuses to guess under global `z` overrides (`0.50%` on missing `fire_dist`, `7.00%` on `fire_dist` alone). |

---

## 2. Full Comparison Table (`covtype`, `N = 579,012` indexed, `Q_uni = 2,000` held-out, `Q_near = 500`)

Sample counts: `graphula-lookup` 3D `Q_uni = 2,000` (disjoint held-out), `Q_near = 500`, partial `n_xy = 400`, `n_z = 100`, 2D cliff-band `5` iters; `DuckDB` `knn_n = 100`, `cb_iters = 5`, `default_threads = 16` plus explicit `SET threads TO 1`; `sqlite3` `exact_n = 20`, `knn_n = 100` (box+fallback), `cb_iters = 3`.

| Engine | 3D Build (`ms`) | 3D `k=5` Uni (`us/q`) | 3D `k=5` Near (`us/q`) | Query Cliff Violation % (Uni / Near) | Neighbor Cliff Violation % (Uni / Near) | 3D `v1 -> v2` Diff (`ms`, `161,137` flips) | 2D Cliff-Band 50 (`us/q`, `450,816` hits) |
|---|---|---|---|---|---|---|---|
| `graphula-lookup` (1t Rust/FFI) | `47.23` | **`0.836`** | **`1.024`** | **`0.00%`** / **`0.00%`** | **`0.00%`** / **`0.00%`** | `206.04` *(FFI array)* / `276.26` *(FFI JSONL)* / `285.73` *(CLI)* | **`72.73`** |
| `4x Per-Verdict cKDTree` (1t) | `99.68` | `1.54` | `1.40` | **`0.00%`** / **`0.00%`** | **`0.00%`** / **`0.00%`** | `—` | `—` |
| `Standardized cKDTree` (1t) | `130.01` | `1.76` | `1.69` | `3.80%` / `52.40%` | `1.40%` / `29.12%` | `—` | `—` |
| `scipy.cKDTree` (global 1t) | `113.21` | `1.85` | `1.53` | `20.35%` / `63.80%` | `7.95%` / `32.12%` | `—` | `—` |
| `DuckDB 2.0.1` (`16` threads) | **`6.11`** | `1,211.82` | `—` | `0.00%` *(SQL `WHERE`)* | `0.00%` | **`2.39`** | `12,022.56` |
| `DuckDB 2.0.1` (`1` thread) | `6.11` | `2,112.59` | `—` | `0.00%` *(SQL `WHERE`)* | `0.00%` | `7.48` | `30,726.14` |
| `sqlite3` (indexed `v1,x,y,z`) | `564.44` | `5,463.73` *(box)* / `12,877.68` *(exact)* | `—` | `0.00%` *(SQL `WHERE`)* | `0.00%` | `95.03` | `459,260.86` |

---

## 3. Why the Numbers Behave This Way

1. **Spatial verdict isolation vs. columnar OLAP scans:** DuckDB dominates pure batch expression evaluation over a cold columnar table (`2.39 ms` SQL `COUNT(*)` flips vs. `206.04 ms` FFI columnar diff and `276.26 ms` zero-DOM streaming JSONL diff, where `graphula-lookup` also evaluates two-sided exact 3D near-cliff drift and critical-`z` slab counters across every unchanged row). Once queries require geometric `k=5` NN conditioned on compiled linear regimes (`elevation >= 3400` or `4*elevation + 60*slope - fire_dist >= 13200`), SQL scans take `1,211–12,878 us/q`, whereas `graphula-lookup` answers them in **`0.836–1.024 us/q`**.
2. **Anisotropic SoA CSR beats even `4x Per-Verdict cKDTree`:** On strongly unequal integer spans (`elevation` `[1859, 3858]`, `slope` `[0, 66]`, `fire_dist` `[0, 7173]`), water-filling anisotropic `(nx, ny, nz)` cells with 6-face exact min-LB expansion and SoA coordinates builds in **`47.23 ms`** (`2.11x` faster than `4x Per-Verdict cKDTree` at `99.68 ms`) and queries `k=5` in **`0.836 us/q` uniform** and **`1.024 us/q` near-cliff** (`1.84x` and `1.37x` faster than `4x Per-Verdict cKDTree` at `1.54` and `1.40 us/q`) with **`0` violations**.
3. **Conservative early exits under global missing-axis overrides:** Because rule `crit_fire_prox` (`fire_dist <= 400 -> critical`) depends solely on the missing axis, withholding `fire_dist` leaves `99.50%` of `(elevation, slope)` queries uncertain (`xy_early_exit_rate = 0.005`), exiting early only where `elevation >= 3400` guarantees `critical`. Providing `fire_dist` alone triggers immediate early exit on `7.00%` (`z_only_early_exit_rate = 0.07`) with `0` false certainties across exhaustive `fire_dist` checks.
