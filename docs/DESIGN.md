# Graphula-Lookup: Design

> Graphula-Lookup: an exact rational regime, cliff-band, partial-query early-exit, and counterfactual lookup engine built on compiled `graphula/v1` 2D policy atlases (`Graphula-io/graphula`).
>
> Status: baseline design, v0.1.0-alpha.0, 2026-12-15. Clean-room public open-core sibling of `Graphula-io/graphula`.

## 1. Context

Standard indexes answer different halves of a decision-lookup problem badly:
- **SQL B-trees** index scalar columns and axis-aligned ranges well, but oblique or multi-condition policy boundaries (`3*x + 7*y >= 450`) force full expression scans for cliff proximity (`ORDER BY cliff_dist LIMIT K`).
- **Spatial/vector ANN indexes** (KD-trees, HNSW) optimize Euclidean nearest neighbors regardless of whether a hard policy cliff sits between the query and its neighbor.
- **Partial queries** in standard stores either fail, fill arbitrary defaults, or scan every candidate without proving whether missing fields can still change the decision.

`Graphula-Lookup` compiles public `graphula/v1` `atlas2d` polygons into an in-memory geometric index that answers regime location, cliff-safe `k`-NN (`0%` boundary crossings), exact partial-slice early-exit (`determined` / `unresolved` / `outsideScope`), `O(R log(N/R))` cliff-band search, and certified counterfactual projection in microseconds.

## 2. The Core Constraint

| ID | Fact | Command | Result |
|---|---|---|---|
| C1 | Raw L2 KD-trees cross hard policy cliffs near boundaries | `python3 -B scripts/bench_falsification.py` | `scipy.cKDTree` crosses cliffs on `51.8%–54.1%` (`N=100k`, `dist <= 0.5`) and `14.4%–15.3%` (`N=1M`) of near-cliff queries; `graphula-lookup` guarantees `0` violations while beating `cKDTree` in build (`106–120 ms` vs `211 ms`) and zero-alloc `k=5` (`0.40–0.43 us` vs `1.09–1.37 us`) |
| C2 | Clearing exact half-space denominators on rational points overflows `i64` / `I256` multiplies | `cargo test -p graphula-lookup-core` | Checked `i128` fast paths + exact `I512` half-space evaluation (`a*x + b*y <= c`) and `BigRat` distance checks prevent silent wrap up to max `i128` denominators |
| C3 | Oblique cliff-band ranking in SQL forces full segment scan + sort | `python3 -B scripts/bench_falsification.py` | At `N=1M`, sorted top-50 cliff-band takes `9.5–15.8 us` in `graphula-lookup` vs. `363.8–839.7 ms` in indexed `sqlite3` (`38,169x–53,055x` faster, exact hit equality) |
| C4 | Offline hermetic builds without external crates or CGO | `sh hack/ci.sh` | Zero Cargo dependencies, stdlib-only `CGO_ENABLED=0` Go SDK, fail-closed float rejection |

## 3. Challenged Assumptions and Revisions

- **Assumption A1 (`tile` boundary tie-breaking, revised 2026-12-15):** Marking a `64 x 64` tile `Pure(r)` whenever all 4 corners satisfy `r` would misclassify a shared boundary edge owned by a lower-index regime if that edge coincided with the tile border. **Revision:** mark `Pure(r)` only when all 4 corners are **strictly interior** (`Ordering::Less` on every edge of `r`), verified against brute-force scan on `2,601` grid points + all regime vertices in `atlas.rs`.
- **Assumption A2 (`cliff_band` boundary precision, revised 2026-12-15):** Filtering solely by `f64` distance risks threshold drift at `dist == eps` or missing non-adjacent verdict cliffs separated by same-verdict `rule_change` seams. **Revision:** index every verdict-opposing cliff edge per regime (`verdict_cliff_indices`), binary-search `cliff_sorted` using relative+domain tolerance (`eps +/- tol`), count interior hits in `O(1)`, and verify boundary candidates in overflow-free `BigRat` (`dist_sq <= eps^2`).
- **Assumption A3 (Honest scope check vs. SQLite and KD-trees, verified 2026-12-16):** With zero-alloc `locate_knn_raw`, `graphula-lookup` (`0.40–0.43 us` at `N=1M`) is faster than `scipy.cKDTree` (`1.09–1.37 us`) with `0` cliff crossings; when full string-formatted `LocateReport` records are materialized (`1.82–1.84 us`), `cKDTree` remains `~1.3x–1.7x` faster on raw distance, and SQLite wins primary-key `WHERE id = ?` (`1.0–1.1 us`) and ad-hoc relational joins. On purely oblique atlases (`oblique-risk`), single-axis `partial` early-exit is `0.0%` because neither axis alone settles the oblique cut; on mixed oblique + ceiling atlases (`tiered-slo`), `17.3%–18.2%` early-exit with `0` false certainty.

## 4. Architecture

```text
  graphula/v1 atlas2d JSON  ──┐
                              ├──> graphula-lookup-core (checked i128/I512/BigRat, 64x64 tile,
  records.jsonl (exact Rat) ──┘      adaptive CSR per-regime grids, LSD radix cliff bands, partial slice)
                                         |
                                         +--> graphula-lookup CLI (locate, partial, cliff-band, counterfactual,
                                         |      diff-atlas, multi-locate, multi-partial, mine-boundary,
                                         |      compile-rules, cond3d-slice/locate/partial,
                                         |      export-html, export-cond3d-html, stats, compile-atlas, serve --jsonl, bench)
                                         +--> graphula-lookup-ffi (zero-dep C99 cdylib/staticlib + wasm32)
                                         +--> bindings/go/ (stdlib-only CGO_ENABLED=0 SDK + full Session)
                                         +--> bindings/python/ (GraphulaLookupSession + ctypes NativeRegimeIndex)
```

## 5. Subsystems

- **Exact Arithmetic & JSON (`rational.rs`, `json.rs`):** Reduced `i128` rationals, checked `i128` + `I512` half-space evaluator, arbitrary-precision `BigUInt` Stein GCD / division and `BigRat` reduction + `div_br` / `to_rat`, stack `rat_to_string`, bounded-depth (`MAX_JSON_DEPTH = 128`) linear JSON parser rejecting raw IEEE-754 floats fail-closed on exact fields.
- **2D Regime Atlas (`atlas.rs`):** CCW polygon normalizer, primitive integer inward half-spaces, precomputed `CliffEdge` inverse lengths + checked `dist_sq_le_exact_fast`, `from_polygons` / `to_graphula_json`, `64 x 64` rational tile accelerator with sub-ULP seam fallback, and breakpoint-partitioned exact affine slice intersector.
- **Indexed Queries (`index.rs`):** Adaptive `8..384` CSR `GridPoint` per-regime spatial grid (`locate_knn_raw` + `O(k)` insertion sort), stable LSD radix-sorted `cliff_sorted`, tight domain-scaled `cliff-band`, `stats`, certified counterfactual projection, and deterministic `100k`/`1M` benchmark harness.
- **Linear Rule-Table Compiler & Conditional 3D Slabs (`rules.rs`, `cond3d.rs`):** Exact linear inequality lexer/normalizer, priority-ordered `BigRat` Sutherland-Hodgman polygon splitter with T-junction collinear cliff extraction (`compile-rules`), checked-`i128` `FastSpec3D` classifier + adaptive `4..64` per-verdict 3D spatial CSR grid `k`-NN, `3x3` Cramer critical `z`-breakpoints (`MAX_COND3D_PLANES = 64`), fixed-axis exact `Atlas2D` projection (`cond3d-slice`), `cond3d-diff`, certified `cond3d-counterfactual`, `cond3d-bench`, persistent `serve --cond3d`, and `1D`/`2D` partial sweep early-exit (`cond3d-partial`).
- **Offline HTML/SVG Explorer & FFI (`explorer.rs`, `graphula-lookup-ffi`):** Self-contained offline SVG/HTML regime, blast-radius diff, and interactive conditional 3D `z`-slider plotters (`export-html`, `export_diff_html`, `export-cond3d-html`), plus panic-guarded C99 and pure `wasm32-unknown-unknown` (`imports: []`) bindings exposing 2D/3D stateful CSR `k`-NN batch ops and full JSON M2/M4 entrypoints.
- **Diff, Multi-Atlas `N`-D Joins, & Boundary Bridge (`diff.rs`, `multi.rs`, `bridge.rs`):** Exact `v1 -> v2` blast-radius attribution with shifted-domain `BigRat` verification, circumstance-filtered `N`-D slice joins supporting exact `Priority` cross-plane early-exit and joint-cell `k`-NN, and `graphula-lookup.boundary/v1` certified counterfactual JSONL emission.

## 6. Repository Boundaries

Public Apache-2.0 open-core repository (`Graphula-io/graphula-lookup`), zero compile-time dependency on `Graphula-io/graphula` (interoperates via `graphula atlas2d --json` over explicit `Command::new` argv), zero private repository references.

## 7. Roadmap as Slices

- **M0 (Done):** Exact `Rat`/`I512`/`BigRat` + `64 x 64` tile + adaptive `8..384` CSR per-regime `k`-NN + `partial` early-exit + `cliff-band` + `counterfactual` + `stats` + `serve --jsonl` + `CGO_ENABLED=0` Go SDK + Python wrapper + falsification benchmark (`100k`/`1M` vs. `sqlite3` & `cKDTree`).
- **M1 (Done):** Zero-dep C ABI (`crates/graphula-lookup-ffi`) + pure `wasm32-unknown-unknown` module, `batch_locate`/`batch_partial`/atomic `reload` session ops, stdlib `ctypes` `NativeRegimeIndex` (`0.68–0.79 us` at `N=1M` from Python vs. `1.09–1.13 us` `cKDTree`), and offline HTML+SVG regime/cliff explorer (`export-html`).
- **M2 (Done):** Exact `diff-atlas` blast-radius audit + offline diff HTML (`export_diff_html`), multi-atlas `N`-D slice joins (`multi-locate`, `multi-partial` with cross-plane early-exit & `0`-violation joint `k`-NN), `mine-boundary` JSONL bridge (`graphula-lookup.boundary/v1`), FFI exports, and Go/Python SDK wrappers.
- **M3 (Done):** Linear CSV/JSON rule-table compiler (`compile-rules`), conditional 3D `(x, y) | z` critical slabs and exact `2D` projection (`cond3d-slice`, `cond3d-locate`, `cond3d-partial`), interactive `z`-slider offline HTML workbench (`export-cond3d-html`), FFI/WASM exports, Go/Python SDK wrappers, and `hack/acceptance/m3.sh`.
- **M4 (Done):** Checked-`i128` `FastSpec3D` + adaptive `4..64` per-verdict 3D CSR `k`-NN, `cond3d-diff`, certified `cond3d-counterfactual`, `cond3d-bench`, `serve --cond3d`, stateful FFI/WASM `GlCond3DIndex` + Go/Python wrappers, `581,012`-row UCI Forest Covertype real-world benchmark ([docs/experiments/2026-12-17-realworld-cond3d-benchmark.md](docs/experiments/2026-12-17-realworld-cond3d-benchmark.md)), and `hack/acceptance/m4.sh`.
- **M5 (Done):** Zero-backend interactive `wasm32` showcase (`showcase/` + `scripts/build_showcase.py`), clean-room news/archive 3D triage pack (`fixtures/news-triage-3d-*`), live browser CSV compiler + naive-vs-safe `k=5` visualization, and `hack/acceptance/m5.sh`.

## 8. Risks and Mitigations

| Risk | Verified how | Mitigation |
|---|---|---|
| Shared-boundary tie-break divergence between `locate` and `counterfactual` | Unit & Go tests on `tiered-slo` + micro-scale domains | Project in exact `Rat` onto nearest target edge, step inward toward centroid up to `1/1` if needed, then certify `classify_exact` matches `target_verdict` or fail closed |
| High memory footprint at `1M+` records | `bench` at `N = 1,000,000` | Compact `Copy` record struct + synthetic ID store during benchmarks (`105.75–120.28 ms` build at `N = 1M`) |

## 9. Verification

Single local commit gate: `sh hack/ci.sh` (zero `.github/workflows/`).

## 10. Prerequisites and Decisions

- **License:** Apache-2.0 (`LICENSE`, `NOTICE`, `DCO`).
- **Maintainer:** `@VeronAImars`.
