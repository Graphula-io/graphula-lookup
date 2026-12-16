# Graphula-Lookup

Exact rational regime, cliff-band, partial-query early-exit, and counterfactual lookup engine built on compiled `graphula/v1` policy atlases ([Graphula-io/graphula](https://github.com/Graphula-io/graphula)).

## Why Not Just Use SQLite or a KD-Tree?

- **Boundary-blind ANN / KD-trees** cross hard decision cliffs on `51.8%–54.1%` (`N=100k`, `dist <= 0.5`) of near-cliff queries. `graphula-lookup` indexes records inside exact `i128`/`I512` convex regime polygons, builds `1M` records in `105.8–120.3 ms` (`1.75x–2.0x` faster than `scipy.spatial.cKDTree`), and delivers **`0%` cliff violations** at `0.40–0.43 us` (`locate_knn_raw`, `2.5x–3.5x` faster than `cKDTree`) or `1.82–1.84 us` with full formatted reports.
- **Oblique cliff-band ranking** (`ORDER BY cliff_dist LIMIT 50`) forces full segment scans in SQLite (`363.8–839.7 ms` at `N=1M`), while `graphula-lookup` answers sorted cliff-band queries with exact rational/`BigRat` boundary verification in **`9.5–15.8 us`** (`38,169x–53,055x` faster, identical hit counts).
- **Partial-query early exit (`determined` / `unresolved` / `outsideScope`)** proves in `1.6–1.9 us` whether a single known coordinate already locks the verdict (`17.3%` early-exit on `tiered-slo` with `0` false certainty) or exposes the exact non-overlapping crossing intervals and monotonic cliff thresholds on the missing axis.
- **Certified counterfactuals** project in exact `Rat` onto `target_verdict` regimes (`2.3–2.7 us` at `N=1M`) and fail closed unless exact target-regime membership certifies.
- **Index introspection (`stats`) & persistent sessions:** CLI `stats`, `serve --jsonl`, `CGO_ENABLED=0` Go `Session`, and Python `GraphulaLookupSession` context manager share the same structured streaming protocol.

See [docs/experiments/2026-12-15-falsification-benchmark.md](docs/experiments/2026-12-15-falsification-benchmark.md) and [docs/user/limitations.md](docs/user/limitations.md) for the full comparison (including where SQLite and raw KD-trees still win).

## Quickstart

```sh
sh hack/ci.sh
./target/release/graphula-lookup bench --atlas fixtures/tiered-slo-atlas2d.json --n-records 1000000 --n-queries 5000 --eps 5
```

- Zero external Cargo dependencies (`crates/graphula-lookup-{core,cli}`)
- Primary stdlib-only `CGO_ENABLED=0` Go SDK (`bindings/go/`, including persistent `OpenSession` over `serve --jsonl`)
- Secondary thin stdlib Python wrapper (`bindings/python/`)

## License

Apache-2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
