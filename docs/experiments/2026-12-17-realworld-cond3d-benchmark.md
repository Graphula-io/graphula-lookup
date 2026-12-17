# Real-World Conditional 3D Benchmark: UCI Forest Covertype (`581,012` Rows)

- **Date:** 2026-12-17
- **Dataset:** UCI Forest Covertype (USFS public domain, clean-room `sklearn.datasets.fetch_covtype`), `N = 581,012` real observations on three exact integer axes (`Elevation` `[1859, 3858]`, `Slope` `[0, 66]`, `Horizontal_Distance_To_Fire_Points` `[0, 7173]`) inside policy domain `[1850, 3900] x [0, 70] x [0, 7200]`.
- **Command (full 581k + DuckDB 2.0.1):**
  ```sh
  .bench-venv/bin/python -B scripts/bench_realworld.py \
    --dataset covtype \
    --data-dir /path/to/scratch/datasets \
    --json-out /path/to/scratch/realworld-bench-m4.json
  ```
- **Offline CI smoke mode (no download, no DuckDB required):**
  ```sh
  python3 -B scripts/bench_realworld.py --dataset breast-cancer
  ```
- **Verdict distribution (`covtype-3d-fire-v1`):** `low = 174,704`, `moderate = 243,810`, `elevated = 111,908`, `critical = 50,590` (total `581,012`; `0` outside domain).
- **Cross-engine parity checks:** `NativeCond3DIndex` matched exact NumPy `int64` classification 1-to-1 on every record, `cond3d-diff` matched DuckDB and SQLite bit-for-bit at `161,654` flipped records (`27.8228%`), and `cliff_band(eps=12, limit=50)` matched DuckDB and SQLite bit-for-bit at `452,340` total band hits.

---

## 1. Where Each Engine Wins (Summary Scorecard)

| Workload (`N = 581,012`) | Winner | Measurement | Notes |
|---|---|---|---|
| **In-memory 3D table load / ingest** | `DuckDB 2.0.1` | `8.52 ms` | Vectorized columnar scan from DataFrame vs. `50.4 ms` 3D CSR build and `103.1 ms` `cKDTree`. |
| **3D rollout diff `v1 -> v2` (batch scan)** | `DuckDB 2.0.1` | `2.62 ms` (16t) / `7.3 ms` (1t) | Evaluates arithmetic `CASE` expressions directly over columnar memory; `graphula-lookup` CLI (`509.38 ms`) / FFI (`496.28 ms`) parses raw JSONL plus slab & cliff certification. |
| **Raw unconstrained Euclidean `k=5` NN** | `scipy.cKDTree` | `1.37 us/q` uniform, `1.23 us/q` near-cliff | Fast KD-tree traversal, but unaware of policy cliffs: **`17.75%`** of uniform queries and **`63.00%`** of near-cliff queries return cross-verdict neighbors. |
| **Cliff-safe 3D `k=5` NN (`0` violations)** | `graphula-lookup` | `6.642 us/q` uniform, `15.8 us/q` near-cliff | **`0` cliff violations (`0.00%`)**; **`173x` faster** than 16t DuckDB (`1,149.35 us/q`), **`290x` faster** than 1t DuckDB (`1,924.28 us/q`), and **`805x` faster** than indexed SQLite (`5,347.53 us/q`). |
| **2D oblique cliff-band top-50** | `graphula-lookup` | `147.87 us/q` (`452,340` hits) | **`78.8x` faster** than 16t DuckDB (`11,655.12 us/q`), **`203x` faster** than 1t DuckDB (`30,008.93 us/q`), and **`2,929x` faster** than SQLite (`433,059.35 us/q`). |
| **Partial-axis early-exit certification** | `graphula-lookup` | `26.52 us/q`, `0` false certainties | Exact interval solver refuses to guess under global `z` overrides (`0.50%` on missing `fire_dist`, `7.00%` on `fire_dist` alone). |

---

## 2. Full Comparison Table (`covtype`, `N = 581,012`, `Q_uni = 2,000`, `Q_near = 500`)

Sample counts: `graphula-lookup` 3D `Q_uni = 2,000`, `Q_near = 500`, partial `n_xy = 400`, `n_z = 100`, 2D cliff-band `5` iters; `DuckDB` `knn_n = 100`, `cb_iters = 5`, `default_threads = 16` plus explicit `SET threads TO 1`; `sqlite3` `knn_n = 100`, `cb_iters = 3`.

| Engine | 3D Build (`ms`) | 3D `k=5` Uni (`us/q`) | 3D `k=5` Near (`us/q`) | Query Cliff Violation % (Uni / Near) | Neighbor Cliff Violation % (Uni / Near) | 3D `v1 -> v2` Diff (`ms`, `161,654` flips) | 2D Cliff-Band 50 (`us/q`, `452,340` hits) |
|---|---|---|---|---|---|---|---|
| `graphula-lookup` (1t Rust/FFI) | `50.4` | `6.642` | `15.8` | **`0.00%`** / **`0.00%`** | **`0.00%`** / **`0.00%`** | `496.28` *(FFI JSONL)* / `509.38` *(CLI JSONL)* | **`147.87`** |
| `scipy.cKDTree` (1t) | `103.1` | `1.37` | `1.23` | `17.75%` / `63.00%` | `5.95%` / `30.20%` | `—` | `—` |
| `DuckDB 2.0.1` (`16` threads) | **`8.52`** | `1,149.35` | `—` | `0.00%` *(SQL `WHERE`)* | `0.00%` | **`2.62`** | `11,655.12` |
| `DuckDB 2.0.1` (`1` thread) | `8.52` | `1,924.28` | `—` | `0.00%` *(SQL `WHERE`)* | `0.00%` | `7.3` | `30,008.93` |
| `sqlite3` (indexed `v1,x,y,z`) | `545.73` | `5,347.53` | `—` | `0.00%` *(SQL `WHERE`)* | `0.00%` | `93.39` | `433,059.35` |

---

## 3. Why the Numbers Behave This Way

1. **Spatial verdict isolation is orthogonal to columnar scans:** DuckDB destroys row/JSONL pipelines when evaluating arithmetic `CASE` expressions over a cold table (`2.62 ms` vs. `496.28 ms` FFI JSONL parsing). Conversely, once you need repeated nearest-neighbor or geometric distance queries conditioned on a policy regime (`elevation >= 3400` or `4*elevation + 60*slope - fire_dist >= 13200`), SQL engines must scan and compute distances across qualifying rows (`1,149–5,347 us/q`), whereas `graphula-lookup` indexes each verdict bucket in an adaptive 3D spatial CSR grid (`6.642 us/q`).
2. **Unconstrained `cKDTree` trades regime safety for raw speed:** Across real USFS elevation/slope/fire-distance observations, `17.75%` of uniform queries and `63.00%` of near-cliff queries against `scipy.spatial.cKDTree` leak neighbors across a policy verdict cliff (`30.20%` of individual near-cliff neighbor links cross). `graphula-lookup` pays checked `i128` bucket classification plus bounded CSR shell search and returns **`0` cross-verdict neighbors**.
3. **Conservative early exits under global missing-axis overrides:** Because rule `crit_fire_prox` (`fire_dist <= 400 -> critical`) depends solely on the missing axis, withholding `fire_dist` leaves `99.50%` of `(elevation, slope)` queries genuinely uncertain (`xy_early_exit_rate = 0.005`), exiting early only where `elevation >= 3400` guarantees `critical`. Providing `fire_dist` alone triggers immediate early exit on `7.00%` (`z_only_early_exit_rate = 0.07`) with `0` false certainties across exhaustive `fire_dist` checks.
