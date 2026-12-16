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
| C1 | Raw L2 KD-trees cross hard policy cliffs near boundaries | `python3 -B scripts/bench_falsification.py` | `scipy.cKDTree` crosses cliffs on `51.8%–54.1%` (`N=100k`, `dist <= 0.5`) and `14.4%–15.3%` (`N=1M`) of near-cliff queries; `graphula-lookup` guarantees `0` violations |
| C2 | Clearing exact half-space denominators on rational points overflows `i64` / `I256` multiplies | `cargo test -p graphula-lookup-core` | Exact `I512` half-space evaluation (`a*x + b*y <= c`) and `BigRat` distance checks prevent silent wrap up to max `i128` denominators |
| C3 | Oblique cliff-band ranking in SQL forces full segment scan + sort | `python3 -B scripts/bench_falsification.py` | At `N=1M`, sorted top-50 cliff-band takes `17.4–34.0 us` in `graphula-lookup` vs. `373.6–838.2 ms` in indexed `sqlite3` (`21,485x–24,662x` faster, exact hit equality) |
| C4 | Offline hermetic builds without external crates or CGO | `sh hack/ci.sh` | Zero Cargo dependencies, stdlib-only `CGO_ENABLED=0` Go SDK, fail-closed float rejection |

## 3. Challenged Assumptions and Revisions

- **Assumption A1 (`tile` boundary tie-breaking, revised 2026-12-15):** Marking a `64 x 64` tile `Pure(r)` whenever all 4 corners satisfy `r` would misclassify a shared boundary edge owned by a lower-index regime if that edge coincided with the tile border. **Revision:** mark `Pure(r)` only when all 4 corners are **strictly interior** (`Ordering::Less` on every edge of `r`), verified against brute-force scan on `2,601` grid points + all regime vertices in `atlas.rs`.
- **Assumption A2 (`cliff_band` boundary precision, revised 2026-12-15):** Filtering solely by `f64` distance risks threshold drift at `dist == eps` or missing non-adjacent verdict cliffs separated by same-verdict `rule_change` seams. **Revision:** index every verdict-opposing cliff edge per regime (`verdict_cliff_indices`), binary-search `cliff_sorted` using relative+domain tolerance (`eps +/- tol`), count interior hits in `O(1)`, and verify boundary candidates in overflow-free `BigRat` (`dist_sq <= eps^2`).
- **Assumption A3 (Honest scope check vs. SQLite and KD-trees, verified 2026-12-15):** On raw `k=5` Euclidean distance alone without cliff safety, `scipy.cKDTree` (`0.7–1.4 us`) is faster than `graphula-lookup` (`1.6–5.0 us`), and SQLite wins primary-key `WHERE id = ?` (`1.0–1.3 us`) and ad-hoc relational joins. On purely oblique atlases (`oblique-risk`), single-axis `partial` early-exit is `0.0%` because neither axis alone settles the oblique cut; on mixed oblique + ceiling atlases (`tiered-slo`), `17.3%–18.2%` early-exit with `0` false certainty.

## 4. Architecture

```text
  graphula/v1 atlas2d JSON  ──┐
                              ├──> graphula-lookup-core (Rat/I512/BigRat, 64x64 tile accelerator,
  records.jsonl (exact Rat) ──┘      32x32 per-regime grids, sorted cliff bands, partial slice)
                                         |
                                         +--> graphula-lookup CLI (locate, partial, cliff-band,
                                         |      counterfactual, compile-atlas, serve --jsonl, bench)
                                         +--> bindings/go/ (stdlib-only CGO_ENABLED=0 SDK + Session)
                                         +--> bindings/python/ (thin stdlib CLI wrapper)
```

## 5. Subsystems

- **Exact Arithmetic & JSON (`rational.rs`, `json.rs`):** Reduced `i128` rationals, `I512` half-space evaluator, arbitrary-precision `BigRat` segment distance predicate, bounded-depth (`MAX_JSON_DEPTH = 128`) linear JSON parser rejecting raw IEEE-754 floats fail-closed on exact fields.
- **2D Regime Atlas (`atlas.rs`):** CCW polygon normalizer, primitive integer inward half-spaces, opposing-verdict cliff edge extractor, `64 x 64` rational tile accelerator with sub-ULP seam fallback, and breakpoint-partitioned exact affine slice intersector.
- **Indexed Queries (`index.rs`):** Per-regime `32 x 32` spatial grid (`O(1)` ring-pruned `k`-NN), `cliff_sorted` (`O(R log(N/R))` cliff-band), tag postings, certified counterfactual projection, and deterministic `100k`/`1M` benchmark harness.

## 6. Repository Boundaries

Public Apache-2.0 open-core repository (`Graphula-io/graphula-lookup`), zero compile-time dependency on `Graphula-io/graphula` (interoperates via `graphula atlas2d --json` over explicit `Command::new` argv), zero private repository references.

## 7. Roadmap as Slices

- **M0 (Done):** Exact `Rat`/`I512`/`BigRat` + `64 x 64` tile + `32 x 32` per-regime `k`-NN + `partial` early-exit + `cliff-band` + `counterfactual` + `serve --jsonl` + `CGO_ENABLED=0` Go SDK + Python wrapper + falsification benchmark (`100k`/`1M` vs. `sqlite3` & `cKDTree`).
- **M1 (Planned):** C ABI + `wasm32` embedding (`graphula-lookup-ffi`) and zero-dependency interactive HTML regime/cliff explorer.
- **M2 (Planned):** Multi-atlas intersections (2D slices of `N`-D `graphula` rules via `graphula atlas2d` sweeps) and `graphula-ml` boundary-mining integration.

## 8. Risks and Mitigations

| Risk | Verified how | Mitigation |
|---|---|---|
| Shared-boundary tie-break divergence between `locate` and `counterfactual` | Unit & Go tests on `tiered-slo` + micro-scale domains | Project in exact `Rat` onto nearest target edge, step inward toward centroid up to `1/1` if needed, then certify `classify_exact` matches `target_verdict` or fail closed |
| High memory footprint at `1M+` records | `bench` at `N = 1,000,000` | Compact `Copy` record struct + synthetic ID store during benchmarks (`190–206 ms` build at `N = 1M`) |

## 9. Verification

Single local commit gate: `sh hack/ci.sh` (zero `.github/workflows/`).

## 10. Prerequisites and Decisions

- **License:** Apache-2.0 (`LICENSE`, `NOTICE`, `DCO`).
- **Maintainer:** `@VeronAImars`.
