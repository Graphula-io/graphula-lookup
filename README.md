# Graphula-Lookup

Exact rational regime, cliff-band, partial-query early-exit, and counterfactual lookup engine built on compiled `graphula/v1` policy atlases ([Graphula-io/graphula](https://github.com/Graphula-io/graphula)).

## Why Not Just Use SQLite or a KD-Tree?

- **Boundary-blind ANN / KD-trees** cross hard decision cliffs on `51.8%–54.1%` (`N=100k`, `dist <= 0.5`) of near-cliff queries. `graphula-lookup` indexes records inside exact `i128`/`I512` convex regime polygons, builds `1M` records in `131.1–144.2 ms` in Rust (`1.71x–1.90x` faster than `scipy.spatial.cKDTree`), and delivers **`0%` cliff violations** at `0.52–0.53 us` in Rust or **`0.644–0.828 us` straight from Python `ctypes`** (`1.73x–2.25x` faster than `cKDTree` `1.43–1.45 us`).
- **Oblique cliff-band ranking** (`ORDER BY cliff_dist LIMIT 50`) forces full segment scans in SQLite (`400.9–916.1 ms` at `N=1M`), while `graphula-lookup` answers sorted cliff-band queries with exact rational/`BigRat` boundary verification in **`9.75–15.53 us`** (`41,123x–58,986x` faster, identical hit counts).
- **Partial-query early exit (`determined` / `unresolved` / `outsideScope`)** proves in `1.6–1.9 us` whether a single known coordinate already locks the verdict (`17.3%` early-exit on `tiered-slo` with `0` false certainty) or exposes the exact non-overlapping crossing intervals and monotonic cliff thresholds on the missing axis.
- **Certified counterfactuals** project in exact `Rat` onto `target_verdict` regimes (`2.3–2.7 us` at `N=1M`) and fail closed unless exact target-regime membership certifies.
- **Batch RPC, C ABI / `wasm32`, & Offline Explorer (`M1`):** Persistent sessions support `batch_locate`, `batch_partial`, and atomic `reload`; `crates/graphula-lookup-ffi` exports a zero-dependency C99 ABI + standalone `wasm32-unknown-unknown` module (`graphula_lookup_ffi.wasm`); and `graphula-lookup export-html` renders a standalone interactive HTML+SVG regime and cliff explorer.
- **Policy Blast-Radius Audits, Multi-Atlas `N`-D Joins, & Boundary Mining (`M2`):** `diff-atlas` quantifies exact verdict flips, transition matrices, and newly fragile near-cliff records between `v1` and `v2` atlases (plus an offline diff HTML view); `multi-locate`/`multi-partial` join `N`-D circumstance-gated 2D slices with exact cross-plane early exit and `0`-cliff-violation `R^D` `k`-NN; and `mine-boundary` emits certified exact-rational `graphula-lookup.boundary/v1` records.
- **Conditional 3D `(x, y) | z` Slabs & Rule Compiler (`M3`):** `compile-rules` turns CSV/JSON linear decision tables directly into canonical `graphula/v1` `atlas2d` polygons; `cond3d-slice`, `cond3d-locate`, and `cond3d-partial` evaluate conditional 3D rules with exact `3x3` Cramer critical `z`-breakpoints, `0`-violation 3D `k`-NN, `1D`/`2D` partial early-exit, and an interactive offline `z`-slider HTML explorer (`export-cond3d-html`).
- **Production 3D Index, Rollout Audits, & Real-World Benchmark (`M4`):** Checked-`i128` `FastSpec3D` + adaptive `4..64` per-verdict 3D CSR `k`-NN delivers `0.0355 us` locate and `1.2246 us` raw `k=5` NN (`N=100k`, `0` cliff violations); `cond3d-diff`, certified `cond3d-counterfactual`, persistent `serve --cond3d`, stateful FFI/WASM `GlCond3DIndex`, and `Go`/`Python` wrappers ship alongside a `581,012`-row UCI Forest Covertype benchmark (`6.642 us/q` uniform `k=5` NN with `0%` cliff violations vs. `17.75%` uniform / `63.00%` near-cliff violations in `cKDTree` and `1,149.35 us/q` in 16-thread `DuckDB`, while `DuckDB` wins cold table rollout SQL at `2.62 ms` vs. `496.28 ms` FFI JSONL parsing).
- **Zero-Backend WASM Showcase & News/Archive Triage Pack (`M5`):** `scripts/build_showcase.py` packages `graphula_lookup_ffi.wasm` (`0` host imports) and `showcase/` into a static site or single offline HTML file demonstrating news/archive 3D triage (`fixtures/news-triage-3d-*`), live browser CSV compilation, naive-vs-safe `k=5` neighbor comparisons, early-exit skipping, borderline cliff queues, and counterfactual trajectories.
- **Anisotropic SoA Grids, Streaming Diff, & Showcase Hardening (`M6`):** Anisotropic water-filling 3D/2D CSR grids with 6-face/4-face min-LB box expansion, untiled conditional slice atlases, precomputed `i128` cliff projections, zero-DOM streaming JSONL + columnar array `cond3d-diff`, stateful WASM `GlCond3DIndex` wiring, and disjoint held-out Covertype evaluation cut 3D `k=5` uniform NN latency from `6.642 us/q` to **`0.836 us/q`** (`7.94x` speedup) and near-cliff from `15.8 us/q` to **`1.024 us/q`** (`15.4x` speedup), beating 4× Per-Verdict `cKDTree` (`1.54 us/q` uniform, `1.40 us/q` near-cliff, `0%` violations) while preserving bit-exact `0%` cliff violations.
- **Rare-Bucket Fast Path, Live Policy Updates, & Box-Through-Cliff Uncertainty (`M7`):** On `scripts/bench_m7.py --n-records 100000 --n-queries 2000`, diff-guided `update_spec` skips `67.14%` of CSR cells (`9,687 / 14,429`) and `64.07%` of records (`64,067 / 100,000`), reuses `2 / 4` buckets in place, and applies a live threshold update in **`5.3125 ms`** vs. `66.0376 ms` full build (**`12.43x` speedup**; `19.9368 ms` for `scipy.cKDTree` per-verdict rebuild) with **`0` parity mismatches**. Rare-bucket (`0.08%`, `80` records) flat SoA `k=5` NN runs in **`1.017 us/q`** with **`0` cliff violations**. Exact box-through-cliff queries (`box-query` / `cond3d-box`) prove invariance on **`93.05%`** (`86.635 us/q`, `±1%`), **`80.25%`** (`133.714 us/q`, `±3%`), and **`67.50%`** (`180.626 us/q`, `±5%`) of `2,000` queries while catching all `139`/`395`/`650` cliff crossings with **`0` false invariance**.
- **Feature-Row `batch-eval`, `stdin` Piping, & 2D Named Axes (`M8`):** `batch-eval` (`graphula-lookup.batch-eval/v1`) evaluates nested `{id, circumstances?, params, uncertainty?}` JSONL directly over `--input -`, auto-routing exact `point`, missing-axis `null` `partial` early exit (`0` false certainty), and `uncertainty` `box` / `partial_box` reachability (`0` false invariance), plus `--compare` / `--drifted-only` drift filtering. Non-`serve` commands accept `--records -` (`stdin`), and 2D JSONL accepts declared `axis_x`/`axis_y` keys alongside `"x"`/`"y"`. Exported via zero-import WASM/C FFI (`gl_atlas_batch_eval_json`, `gl_cond3d_batch_eval_json`), `CGO_ENABLED=0` Go (`BatchEval2D`/`BatchEval3D`), and Python.
- **Upgraded WASM Showcase & Conformal LLM Escalation Demo (`M9`):** `showcase/` wires all M7/M8 zero-import WASM exports into interactive controls: an uncertainty-box overlay (`box-query` / `cond3d-box`) showing live `invariant` vs. cliff-straddling entropy, a live incremental `update_spec` threshold slider (and incremental `update_atlas` on Tab 2 CSV edits), and Tab 4 (`LLM + Lookup Escalation`) running `gl_cond3d_batch_eval_json` with conformal calibration presets and `v1 -> v2` drift inspection. The standalone stdlib demo (`scripts/demo_llm_escalation.py --n-cal 100 --n-items 200 --alpha 0.10`) achieves **`92.53%`** empirical box coverage (target `90.0%`, `q_hat=0.05`, half-widths `±5, ±5, ±3.6`), skips **`75 / 200` (`37.5%`)** LLM calls (`72` box-invariant + `3` partial early-exit, **`1.60x`** call reduction), and cuts silent errors from **`10.00%`** (`20 / 200` naive Stage-1) to **`0.00%`** (`0` false invariance within box, `0` false certainty).
- **Zero-Dep `convex-query`, `calibrate`, `tier-eval`, & `extract` (`M10`):** Built natively in pure Rust with zero external crates: exact rational convex-polygon queries (`convex-query`, rejecting non-convex polygons fail-closed), split-conformal 2D/3D calibration (`calibrate`: `l_inf` box, `l_1` diamond, covariance-aligned 8-gon `hull`), coarse-to-fine discrete tiers (`tier-eval`), and deterministic Markdown-table / key-value facet extraction with verified byte-offset quote provenance and conflict-to-interval widening (`extract`). Showcase fake NL chat bar replaced with an honest preset scenario bar + `Oblique Risk (2D)` hull-vs-box toggle + Tab 4 pipeline sub-tabs. On `scripts/bench_m10.py` (`n_cal=200`, `n_eval=500`, `alpha=0.10`, oblique correlated residuals `rho=-0.88`), the calibrated 8-gon hull shrinks area from **`1020.736`** to **`148.124`** (**`0.1451x`**, `91.0%` vs `92.0%` coverage) and raises LLM skip rate from **`2.8%`** (box) to **`56.2%`** (hull) with **`0` false invariance** (`tier_early_exit=75.0%`, `0` false certainty, `100%` quote byte-span match).

See [docs/experiments/2026-12-15-falsification-benchmark.md](docs/experiments/2026-12-15-falsification-benchmark.md), [docs/experiments/2026-12-17-realworld-cond3d-benchmark.md](docs/experiments/2026-12-17-realworld-cond3d-benchmark.md), and [docs/user/limitations.md](docs/user/limitations.md) for full results (including where `DuckDB`, `sqlite3`, and `cKDTree` win).

## Real-World UCI Forest Covertype (`581,012` Total / `579,012` Indexed, `2,000` Disjoint Held-Out)

| Engine | 3D Build (`ms`) | 3D `k=5` NN (Uni / Near, `us/q`) | Query Cliff Violation % (Uni / Near) | 3D `v1 -> v2` Diff (`ms`, `161,137` flips) | 2D Cliff-Band 50 (`us/q`, `450,816` hits) |
|---|---|---|---|---|---|
| `graphula-lookup` (1t Rust/FFI) | `47.23` | **`0.836`** / **`1.024`** | **`0.00%`** / **`0.00%`** | `206.04` *(FFI array)* / `276.26` *(FFI JSONL)* | **`72.73`** |
| `4x Per-Verdict cKDTree` (1t) | `99.68` | `1.54` / `1.40` | **`0.00%`** / **`0.00%`** | `—` | `—` |
| `Standardized cKDTree` (1t) | `130.01` | `1.76` / `1.69` | `3.80%` / `52.40%` | `—` | `—` |
| `scipy.cKDTree` (global 1t) | `113.21` | `1.85` / `1.53` | `20.35%` / `63.80%` | `—` | `—` |
| `DuckDB 2.0.1` (`16` threads) | **`6.11`** | `1,211.82` / `—` | `0.00%` *(SQL `WHERE`)* | **`2.39`** *(SQL table)* | `12,022.56` |
| `DuckDB 2.0.1` (`1` thread) | `6.11` | `2,112.59` / `—` | `0.00%` *(SQL `WHERE`)* | `7.48` *(SQL table)* | `30,726.14` |
| `sqlite3` (indexed `v1,x,y,z`) | `564.44` | `5,463.73` *(box)* / `12,877.68` *(exact)* | `0.00%` *(SQL `WHERE`)* | `95.03` *(SQL table)* | `459,260.86` |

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
./target/release/graphula-lookup box-query --atlas fixtures/tiered-slo-atlas2d.json --x 10 --dx 5 --y 10 --dy 5 --json
./target/release/graphula-lookup cond3d-box --spec fixtures/fleet-3d-policy.json --x 85 --dx 5 --y 15 --dy 5 --z 15 --dz 5 --json
printf '{"id":"r1","params":{"load_pct":null,"error_rate_bps":"80"}}\n' | ./target/release/graphula-lookup batch-eval --atlas fixtures/tiered-slo-atlas2d.json --input - --json
python3 -B scripts/bench_m7.py --n-records 100000 --n-queries 2000
python3 -B scripts/demo_llm_escalation.py --n-cal 100 --n-items 200 --alpha 0.10
python3 -B scripts/bench_m10.py
./target/release/graphula-lookup convex-query --atlas fixtures/oblique-risk-atlas2d.json --polygon '[["40","15"],["44","19"],["20","41"],["16","37"]]' --json
./target/release/graphula-lookup extract --schema fixtures/news-triage-extract-schema.json --spec fixtures/news-triage-3d-v1.json --input - --json
cargo build --release --target wasm32-unknown-unknown -p graphula-lookup-ffi && python3 -B scripts/build_showcase.py --standalone /tmp/graphula-showcase.html
```

- Zero external Cargo dependencies (`crates/graphula-lookup-{core,cli,ffi}`)
- C99 header (`crates/graphula-lookup-ffi/include/graphula_lookup.h`) and pure `wasm32-unknown-unknown` target
- Primary stdlib-only `CGO_ENABLED=0` Go SDK (`bindings/go/`, including persistent `OpenSession`, batch ops, and atomic `Reload`)
- Thin stdlib Python wrapper (`bindings/python/`): persistent `GraphulaLookupSession` plus in-process `ctypes` `NativeRegimeIndex` and `NativeCond3DIndex`

## License

Apache-2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
