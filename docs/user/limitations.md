# Limitations & Scope

This document states the exact scope, failure modes, and benchmark crossover points for `graphula-lookup` (`M0`–`M10` plus `molecule-eval`) ahead of `v0.1.0`.

## Dimensional & Geometric Scope (`M0`–`M10`)

- **2D Atlases, Conditional 3D Slabs, & `N`-D Slice Joins:** Explicit polygon and slab compilation covers 2D (`atlas2d`, `compile-rules`), conditional 3D `(x, y) | z` sweeps (`cond3d-*`, capped at `MAX_COND3D_PLANES = 64` unique planes), and circumstance-filtered `N`-D slice joins (`graphula-lookup.multi/v1`). Explicit vertex enumeration of arbitrary undecomposed `4D+` polytopes remains out of scope; use `molecule-eval` for lazy `4D+` lookup.
- **Strict Inequalities (`<`, `>`) & Zero-Area Regimes in `compile-rules`:** `compile-rules` supports both closed (`<=`, `>=`) and strict (`<`, `>`) linear inequalities by emitting per-edge `edge_strict` flags on affected polygons and exhaustively certifying every 2D face centroid, 0D vertex, and atomic 1D sub-edge midpoint against exact rule evaluation. Any rule table that leaves an unrepresentable zero-area boundary-only regime (for example `x < 50 -> low`, `x > 50 -> high`, `default -> line_only` where `x == 50` is a 1D line, or a single isolated 0D pinwheel point) cannot be represented as a positive-area 2D polygon in `atlas2d` and fails closed.
- **When `partial` Cannot Early-Exit:** On purely oblique rules with no axis-aligned overrides (such as `oblique-risk-policy-v1`), single-axis slices always cross multiple regimes (`0.0%` early-exit rate) and `partial` honestly returns `unresolved` with the exact cliff thresholds.

## High-D Lazy Molecule Cache (`molecule-eval`)

- **Process-Boundary Cold-Miss Overhead:** `molecule-eval` (`spec/graphula-lookup-molecule-v1.md`) invokes `graphula local-cell --compact --json` via `--graphula-bin` / `GRAPHULA_BIN` on every cache miss (strict process boundary, zero Cargo coupling). On workloads with spatial or regime locality (count-valued operational features, clustered telemetry), warm `--tile-width 10` `pure_tile_kv` lookup sustains **`194k–251k q/s`** across `K=16..512` (**`3.09x–59.53x`** faster than legacy `O(K)` LRU scan) and `100,000 × 50D` clustered streaming holds **`4.64–4.78 MB`** peak RSS (`python3 -B scripts/bench_molecule.py`).
- **Uniform High-D Noise:** When queries are uniformly random across thousands of disjoint high-D orthants (`2^d` cells), cache locality collapses (`0 / 200` hits, `591.9 q/s` on 10D uniform noise in `scripts/bench_molecule.py`). For unclustered random high-D streams, run `graphula batch --jsonl --jobs N` directly instead of `molecule-eval`.
- **Tile Width & Equality Walls:** `--tile-width <q>` proves tile purity in `O(m * d)` via exact interval arithmetic (`0` false `pure_tile_kv` hits). Setting `--tile-width` wider than a regime's narrowest margin causes tiles to straddle walls and fall back to tile-scoped wall checks. Equality (`==`) hyperplanes have zero volume and never certify a full width `> 0` pure tile.
- **Bounded LRU Memory:** Cache residency is bounded by `--capacity K` (default `256`) and `max_tile_entries = max(32 * K, 4096)`; evictions drop the least-recently-used atom in `O(1)`.

## Uncertainty Regions, Conformal Calibration, Tiers, & Extraction (`M7`–`M10`)

- **Geometric Invariance vs. Statistical Coverage:** `box-query`, `cond3d-box`, `convex-query`, and `batch-eval` prove exact invariance inside the supplied uncertainty region (`0` false invariance within the box/polygon). Whether the true unobserved input falls inside that region is governed by split-conformal calibration (`calibrate`) and assumes exchangeability between calibration logs and live queries.
- **Convex Query Preconditions:** `convex-query` requires a valid convex polygon with at least `3` strict corners and positive area; non-convex or degenerate polygons fail closed.
- **Coarse Tiers (`tier-eval`):** `coarse_early_exit: true` fires only when the entire Cartesian box spanned by the supplied discrete tiers maps to a single verdict (`0` false certainty); cliff-straddling boxes return the exact `refine_axes` needed to resolve ambiguity.
- **Deterministic Extraction (`extract`):** Matches structured Markdown tables and key-value lines with exact byte-offset provenance and conflict-to-interval widening. It does not parse arbitrary unstructured prose, images, or audio; run an ML model or LLM upstream to produce typed signals or coarse tiers, then gate those outputs with `graphula-lookup`.

## Single-Node In-Memory Index & Engine Crossovers

- **Single-Node Scope:** Built for fast in-process (`ctypes` / C ABI / `wasm32`) or persistent-worker (`serve --jsonl` / `serve --cond3d --jsonl`) queries up to `1M+` records (`131.1–144.2 ms` build at `N=1M` in 2D, `47.23 ms` at `N=579,012` indexed rows in 3D); disk-backed storage engines and distributed sharding are out of scope (though `MoleculeKvStore` exposes a minimal trait for external KV backends).
- **Where DuckDB, SQLite, & KD-Trees Still Win:**
  - Columnar OLAP batch expressions and cold table ingest belong in `DuckDB` (`6.11 ms` table load and `2.39 ms` 16t SQL flip-count diff across `579,012` `covtype` rows vs. `206.04 ms` FFI columnar array diff and `276.26 ms` zero-DOM streaming JSONL diff, which also compute two-sided 3D near-cliff drift and critical-`z` slab breakdowns).
  - Exact primary-key lookups (`WHERE id = ?`) and ad-hoc relational joins belong in a relational database (`sqlite3` takes `1.1–1.3 us` on PK lookup at `N=1M`).
  - Partitioning data manually into per-verdict KD-trees (`4x Per-Verdict cKDTree`: `99.68 ms` build, `1.54 us/q` uniform, `1.40 us/q` near-cliff, `0` cliff violations) recovers regime safety when rules are hard-coded in application code, whereas `graphula-lookup` builds from declarative policy specs (`47.23 ms`) and queries in **`0.836 us/q` uniform / `1.024 us/q` near-cliff** (while uncoordinated global `cKDTree` violates cliffs on `20.35%` uniform / `63.80%` near-cliff and standardized `cKDTree` violates on `3.80%` / `52.40%`).

## Packaging & `v0.1.0` Readiness

- **Zero External Dependencies:** Rust crates (`crates/graphula-lookup-{core,cli,ffi}`), the `CGO_ENABLED=0` Go SDK (`bindings/go/`), the Python wrapper (`bindings/python/`), and `wasm32-unknown-unknown` (`0` host imports) use zero third-party runtime dependencies.
- **External CLI Requirement for `molecule-eval` Only:** Every subcommand except `molecule-eval` runs standalone; `molecule-eval` requires a compiled `graphula` binary on `PATH` or via `--graphula-bin` / `GRAPHULA_BIN`.
- **Distribution Status:** Currently distributed as source (`0.1.0-alpha.0` in `Cargo.toml`); prebuilt release tarballs, crates.io crates, and PyPI wheels are not yet published.
