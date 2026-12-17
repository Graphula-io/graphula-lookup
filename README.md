# Graphula-Lookup

Exact rational regime, cliff-band, partial-query early-exit, and counterfactual lookup engine built on compiled `graphula/v1` policy atlases ([Graphula-io/graphula](https://github.com/Graphula-io/graphula)).

## Why Not Just Use SQLite or a KD-Tree?

- **Boundary-blind ANN / KD-trees** cross hard decision cliffs on `51.8%–54.1%` (`N=100k`, `dist <= 0.5`) of near-cliff queries. `graphula-lookup` indexes records inside exact `i128`/`I512` convex regime polygons, builds `1M` records in `105.8–120.3 ms` in Rust (`1.75x–2.0x` faster than `scipy.spatial.cKDTree`), and delivers **`0%` cliff violations** at `0.40–0.43 us` in Rust or **`0.68–0.79 us` straight from Python `ctypes`** (`1.4x–1.6x` faster than `cKDTree` `1.09–1.13 us`).
- **Oblique cliff-band ranking** (`ORDER BY cliff_dist LIMIT 50`) forces full segment scans in SQLite (`363.8–839.7 ms` at `N=1M`), while `graphula-lookup` answers sorted cliff-band queries with exact rational/`BigRat` boundary verification in **`9.5–15.8 us`** (`38,169x–53,055x` faster, identical hit counts).
- **Partial-query early exit (`determined` / `unresolved` / `outsideScope`)** proves in `1.6–1.9 us` whether a single known coordinate already locks the verdict (`17.3%` early-exit on `tiered-slo` with `0` false certainty) or exposes the exact non-overlapping crossing intervals and monotonic cliff thresholds on the missing axis.
- **Certified counterfactuals** project in exact `Rat` onto `target_verdict` regimes (`2.3–2.7 us` at `N=1M`) and fail closed unless exact target-regime membership certifies.
- **Batch RPC, C ABI / `wasm32`, & Offline Explorer (`M1`):** Persistent sessions support `batch_locate`, `batch_partial`, and atomic `reload`; `crates/graphula-lookup-ffi` exports a zero-dependency C99 ABI + standalone `wasm32-unknown-unknown` module (`graphula_lookup_ffi.wasm`); and `graphula-lookup export-html` renders a standalone interactive HTML+SVG regime and cliff explorer.
- **Policy Blast-Radius Audits, Multi-Atlas `N`-D Joins, & Boundary Mining (`M2`):** `diff-atlas` quantifies exact verdict flips, transition matrices, and newly fragile near-cliff records between `v1` and `v2` atlases (plus an offline diff HTML view); `multi-locate`/`multi-partial` join `N`-D circumstance-gated 2D slices with exact cross-plane early exit and `0`-cliff-violation `R^D` `k`-NN; and `mine-boundary` emits certified exact-rational `graphula-lookup.boundary/v1` records.
- **Conditional 3D `(x, y) | z` Slabs & Rule Compiler (`M3`):** `compile-rules` turns CSV/JSON linear decision tables directly into canonical `graphula/v1` `atlas2d` polygons; `cond3d-slice`, `cond3d-locate`, and `cond3d-partial` evaluate conditional 3D rules with exact `3x3` Cramer critical `z`-breakpoints, `0`-violation 3D `k`-NN, `1D`/`2D` partial early-exit, and an interactive offline `z`-slider HTML explorer (`export-cond3d-html`).
- **Production 3D Index, Rollout Audits, & Real-World Benchmark (`M4`):** Checked-`i128` `FastSpec3D` + adaptive `4..64` per-verdict 3D CSR `k`-NN delivers `0.0355 us` locate and `1.2246 us` raw `k=5` NN (`N=100k`, `0` cliff violations); `cond3d-diff`, certified `cond3d-counterfactual`, persistent `serve --cond3d`, stateful FFI/WASM `GlCond3DIndex`, and `Go`/`Python` wrappers ship alongside a `581,012`-row UCI Forest Covertype benchmark (`6.642 us/q` uniform `k=5` NN with `0%` cliff violations vs. `17.75%` uniform / `63.00%` near-cliff violations in `cKDTree` and `1,149.35 us/q` in 16-thread `DuckDB`, while `DuckDB` wins cold table rollout SQL at `2.62 ms` vs. `496.28 ms` FFI JSONL parsing).
- **Zero-Backend WASM Showcase & News/Archive Triage Pack (`M5`):** `scripts/build_showcase.py` packages `graphula_lookup_ffi.wasm` (`0` host imports) and `showcase/` into a static site or single offline HTML file demonstrating news/archive 3D triage (`fixtures/news-triage-3d-*`), live browser CSV compilation, naive-vs-safe `k=5` neighbor comparisons, early-exit skipping, borderline cliff queues, and counterfactual trajectories.

See [docs/experiments/2026-12-15-falsification-benchmark.md](docs/experiments/2026-12-15-falsification-benchmark.md), [docs/experiments/2026-12-17-realworld-cond3d-benchmark.md](docs/experiments/2026-12-17-realworld-cond3d-benchmark.md), and [docs/user/limitations.md](docs/user/limitations.md) for full results (including where `DuckDB`, `sqlite3`, and raw `cKDTree` still win).

## Real-World UCI Forest Covertype (`581,012` Rows)

| Engine | 3D Build (`ms`) | 3D `k=5` NN Uniform (`us/q`) | Query Cliff Violation % (Uni / Near) | 3D `v1 -> v2` Diff (`ms`, `161,654` flips) | 2D Cliff-Band 50 (`us/q`, `452,340` hits) |
|---|---|---|---|---|---|
| `graphula-lookup` (1t Rust/FFI) | `50.4` | `6.642` | **`0.00%`** / **`0.00%`** | `496.28` *(FFI JSONL)* | **`147.87`** |
| `scipy.cKDTree` (1t) | `103.1` | `1.37` | `17.75%` / `63.00%` | `—` | `—` |
| `DuckDB 2.0.1` (`16` threads) | **`8.52`** | `1,149.35` | `0.00%` *(SQL `WHERE`)* | **`2.62`** *(SQL table)* | `11,655.12` |
| `DuckDB 2.0.1` (`1` thread) | `8.52` | `1,924.28` | `0.00%` *(SQL `WHERE`)* | `7.3` *(SQL table)* | `30,008.93` |
| `sqlite3` (indexed `v1,x,y,z`) | `545.73` | `5,347.53` | `0.00%` *(SQL `WHERE`)* | `93.39` *(SQL table)* | `433,059.35` |

## Quickstart

```sh
sh hack/ci.sh
./target/release/graphula-lookup bench --atlas fixtures/tiered-slo-atlas2d.json --n-records 1000000 --n-queries 5000 --eps 5
./target/release/graphula-lookup diff-atlas --old-atlas fixtures/tiered-slo-atlas2d.json --new-atlas fixtures/tiered-slo-v2-atlas2d.json --records fixtures/sample-records.jsonl --eps 5 --out-html /tmp/diff.html --json
./target/release/graphula-lookup multi-partial --manifest fixtures/multi-4d-fleet.json --axis error_rate_bps=80 --circumstance service_tier=standard --json
./target/release/graphula-lookup export-html --atlas fixtures/tiered-slo-atlas2d.json --records fixtures/sample-records.jsonl --eps 5 --partial-y 80 --target shed --out /tmp/explorer.html
./target/release/graphula-lookup compile-rules --rules fixtures/tiered-slo-rules.csv --out /tmp/csv-atlas.json --json
./target/release/graphula-lookup cond3d-diff --old-spec fixtures/fleet-3d-policy.json --new-spec fixtures/fleet-3d-v2-policy.json --records fixtures/fleet-3d-records.jsonl --eps 5 --json
./target/release/graphula-lookup export-cond3d-html --spec fixtures/fleet-3d-policy.json --records fixtures/fleet-3d-records.jsonl --steps 21 --out /tmp/cond3d.html
cargo build --release --target wasm32-unknown-unknown -p graphula-lookup-ffi && python3 -B scripts/build_showcase.py --standalone /tmp/graphula-showcase.html
```

- Zero external Cargo dependencies (`crates/graphula-lookup-{core,cli,ffi}`)
- C99 header (`crates/graphula-lookup-ffi/include/graphula_lookup.h`) and pure `wasm32-unknown-unknown` target
- Primary stdlib-only `CGO_ENABLED=0` Go SDK (`bindings/go/`, including persistent `OpenSession`, batch ops, and atomic `Reload`)
- Thin stdlib Python wrapper (`bindings/python/`): persistent `GraphulaLookupSession` plus in-process `ctypes` `NativeRegimeIndex` and `NativeCond3DIndex`

## License

Apache-2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
