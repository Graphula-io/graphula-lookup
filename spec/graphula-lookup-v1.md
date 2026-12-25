# `graphula-lookup/v1` — Exact Regime & Cliff-Aware Lookup Contract

Status: **Draft v1.0 (2026-12-15)** — governs `crates/graphula-lookup-core`, `crates/graphula-lookup-cli`, `bindings/go/`, and `bindings/python/`.

## 1. Exact Rational Inputs

Exact coordinates (`x`, `y`) and cliff tolerances (`eps`) follow `graphula/v1` exact rational rules:

- Integer JSON numbers (`10`, `0`) or strings (`"440/9"`, `"12.5"`, `"-3/4"`).
- **Raw IEEE-754 JSON floats on exact rational fields are rejected fail-closed** in JSONL ingestion (`parse_records_jsonl`), `serve --jsonl`, and language SDKs.

## 2. Compiled Atlas Input (`graphula/v1` `atlas2d`)

Consumes the canonical JSON output of `graphula atlas2d --json`:
- `schema`: `"graphula/v1"`
- `graph_id`, `axis_x`, `axis_y`
- `regimes[]`: contiguous `0..R-1` convex polygons with `vertices` and `outputs.<node>.at_witness`
- `adjacencies[]`: shared edges; edges with differing left/right verdicts or non-empty `label_flips` form the active `CliffEdge` set.

## 3. Lookup Outputs (`graphula-lookup/v1`)

Every query emits `"schema": "graphula-lookup/v1"` and explicit 3-valued epistemic status (`determined` | `unresolved` | `outsideScope`):

1. **`locate`:** `status` (`determined` | `outsideScope`), `regime_id`, `verdict`, `crowd_k`, `nearest_cliff_dist`, `nearest_cliff_target_verdict`, `cliff_violations` (always `0`), and `neighbors[]` (strictly same-regime `k`-NN).
2. **`partial`:** Evaluates affine slice `x = val` or `y = val` in exact rational arithmetic:
   - `outsideScope`: known coordinate outside domain box.
   - `determined` (`early_exit: true`): all intersected regimes yield one unique verdict; names `verdict` and `crowd_k_union`.
   - `unresolved` (`early_exit: false`): names `missing_axis`, `possible_verdicts`, `crossing_intervals[]`, exact `cliff_thresholds[]`, and `conditional_entropy_bits`.
3. **`cliff_band`:** Binary-searches per-regime sorted cliff-distance arrays with exact `Rat` verification on boundary candidates (`dist_sq <= eps^2`), returning `total_hits` and top `hits[]`.
4. **`counterfactual`:** Computes minimum-L2 projection onto `target_verdict` regimes, certifies exact rational witness membership (`certified_target_regime: true`), and returns `target_point`, `delta`, `l2_dist`, `l1_dist`, and nearest real target-regime `neighbors[]`.
5. **`bench`:** Deterministic synthetic throughput & accuracy benchmark (`build_ms`, `locate_avg_us`, `locate_p50_us`, `locate_p99_us`, `neighbors_k5_avg_us`, `neighbors_k5_raw_avg_us`, `cliff_violations`, `partial_avg_us`, `partial_early_exit_rate`, `partial_false_certainty`, `cliff_band_avg_us`, `counterfactual_avg_us`).
6. **`stats`:** Returns index summary (`graph_id`, domain bounds, `n_records`, `in_domain_records`, `outside_scope_records`, `n_regimes`, `n_cliffs`, and per-regime `crowd_k`, `grid_dim`, `cliff_edge_count`, bounding boxes).
7. **`export-html`:** Emits a standalone offline HTML+SVG file displaying regime polygons, active cliff walls, cliff-band ribbons, sampled records, cliff-safe `k`-NN vs. unconstrained blind-KNN violations, optional partial axis slices, and optional certified counterfactual projections with zero external network assets.
8. **`diff-atlas`:** Compares `old_atlas` against `new_atlas` across exact rational records at tolerance `eps`, reporting `flipped_count`, `flip_rate`, `entered_domain_count`, `exited_domain_count`, `newly_near_cliff_count`, `left_cliff_band_count`, `transition_matrix`, `flipped_sample`, `newly_fragile_sample`, and optional standalone diff HTML (`<svg id="diff-svg">`).
9. **`serve --jsonl` streaming:** Persistent line-delimited JSON worker supporting `"locate"`, `"batch_locate"`, `"partial"`, `"batch_partial"`, `"cliff_band"`, `"counterfactual"`, `"stats"`, and `"reload"` ops. Malformed or invalid request lines emit a structured per-line JSON error object (`{"schema":"graphula-lookup/v1","kind":"error","status":"error","error":"..."}`) and keep the session open for subsequent requests. On `"reload"` failure, the prior index stays active.

## 4. Multi-Atlas `N`-D Slice Joins (`graphula-lookup.multi/v1`)

Manifests declare `"schema": "graphula-lookup.multi/v1"`, `"combine"` (`{"mode":"priority","order":[...]}` | `{"mode":"unanimous"}` | `{"mode":"all_slices"}`), and `"slices[]"` (`{id, atlas, axis_x, axis_y, circumstances?}`):

- **`multi-locate` / `multi-partial`:** Filters active slices by explicit `circumstances` (returning `unresolved` if a declared distinguishing key is missing or `outsideScope` if zero slices match), evaluates each active plane in exact `Rat`, joins verdict sets via the combine lattice (`Priority` performs exact cross-plane early-exit and prunes unreachable lower-priority verdicts), and searches `R^D` `k`-NN strictly within the matching joint-regime cell (`cliff_violations = 0`).

## 5. Boundary-Mining Bridge (`graphula-lookup.boundary/v1`)

`mine-boundary` extracts closest-to-cliff records from `cliff_band` and emits certified exact-rational counterfactuals (`params`, `counterfactual_params`, `certified_target_regime`, `cliff_dist`, `l2_dist`, `l1_dist`, `same_regime_neighbor_ids`, `target_regime_neighbor_ids`) in JSON or line-delimited JSONL (`graphula-lookup.boundary/v1`).

## 6. C ABI & `wasm32` FFI Contract (`graphula-lookup-ffi`)

Declared in [graphula_lookup.h](../crates/graphula-lookup-ffi/include/graphula_lookup.h) (`cdylib`, `staticlib`, and standalone `wasm32-unknown-unknown` with zero host imports):

- **Lifecycle & buffers:** `gl_alloc`, `gl_dealloc`, `gl_string_free`, `gl_cstr_len`, `gl_last_error_len`, `gl_last_error_ptr`, `gl_index_new`, `gl_index_new_rational_arrays`, `gl_index_free`.
- **Zero-alloc rational hot path (`GlRawNeighbor { dist_sq, rec_idx, _pad }`):** `gl_index_locate_regime_rat`, `gl_index_locate_knn_raw_rat`, `gl_index_batch_locate_knn_raw_rat` return non-negative counts/regime IDs, `-1` for `outsideScope`, and `-2` on fail-closed validation errors (such as `den <= 0`, null pointers, or overflow).
- **JSON query & M2/M4 entrypoints:** `gl_index_locate_json`, `gl_index_partial_json`, `gl_index_cliff_band_json`, `gl_index_counterfactual_json`, `gl_index_stats_json`, `gl_diff_atlases_json`, `gl_index_mine_boundary_json`, `gl_compile_rules_json`, `gl_cond3d_slice_json`, `gl_cond3d_locate_json`, `gl_cond3d_partial_json`, `gl_cond3d_diff_json`, and `gl_cond3d_counterfactual_json` return UTF-8 NUL-terminated strings reclaimed via `gl_string_free`. Stateful 3D spatial handles use `gl_cond3d_index_new_rational_arrays`, `gl_cond3d_index_batch_locate_knn_raw_rat`, and `gl_cond3d_index_free`.

## 7. Linear Rule-Table Compiler (`graphula-lookup.rules/v1`)

`compile-rules` converts priority-ordered linear CSV rule tables (with metadata headers `# graph_id=...`, `# axis_x=...`, `# axis_y=...`, `# default=...`) or JSON rule specs (`schema: "graphula-lookup.rules/v1"`) directly into canonical `graphula/v1` `atlas2d` JSON via exact `BigRat` Sutherland-Hodgman polygon splitting and collinear adjacency extraction. Both closed (`<=`, `>=`) and strict (`<`, `>`) inequalities are supported: when strict rules are present, each affected regime emits an `edge_strict: [bool, ...]` array aligned with `vertices` (`true` marks an open half-space `a*x + b*y < c`), and the compiler exhaustively certifies every 2D face centroid, 0D vertex, and atomic 1D sub-edge midpoint against exact rule evaluation, failing closed whenever strict clauses leave an unrepresentable zero-area boundary-only regime (such as `x < 50` and `x > 50` leaving the 1D line `x == 50` to a default verdict). Non-linear terms (`x*y`), unknown identifiers, and raw IEEE-754 floats in JSON rule domains fail closed.

## 8. Conditional 3D Slabs (`graphula-lookup.cond3d/v1`)

Conditional 3D specs declare `"schema": "graphula-lookup.cond3d/v1"`, three bounded rational axes (`axis_x`, `axis_y`, `axis_z`), `"default"`, and priority-ordered linear 3D clauses (`<=`, `<`, `>=`, `>`):

- **Critical `z`-breakpoints & slices (`cond3d-slice`):** Exact `3x3` Cramer intersections (`BigRat` reduced to `Rat`) over up to `MAX_COND3D_PLANES = 64` unique planes partition `[min_z, max_z]` into topology-invariant slabs and project exact 2D `Atlas2D` slices along fixed `x`, `y`, or `z`.
- **`cond3d-locate`:** Classifies `(x, y, z)`, identifies active `z_slab_index` and fixed-`z` slice cliff proximity, and ranks top-`k` same-verdict 3D Euclidean neighbors (`cliff_violations = 0`).
- **`cond3d-partial`:** Computes exact `1D` rational open/closed breakpoint intervals when 1 axis is missing (`intervals_1d`), exact `2D` slice reachability when 2 axes are missing, and cross-axis `early_exit: true` whenever a single verdict holds everywhere.
- **`cond3d-diff`, `cond3d-counterfactual`, `cond3d-bench`, & `serve --cond3d`:** Evaluates `v1 -> v2` rollout flips and per-slab breakdown across exact 3D records (`cond3d-diff`), computes certified minimum-distance rational target points via orthogonal/Dykstra/slice solvers (`cond3d-counterfactual`), benchmarks checked-`i128` 3D locate/CSR `k`-NN/partial pipelines (`cond3d-bench`), and serves persistent JSONL sessions supporting `cond3d_locate`, `cond3d_partial`, `cond3d_counterfactual`, and atomic `reload`.
- **`export-cond3d-html`:** Emits a self-contained offline HTML+SVG `z`-slider explorer with critical breakpoint snap controls and clickable nearby 3D record inspection.

## 9. High-D Lazy Molecule Cache (`graphula-lookup.molecule/v1`)

Specified in full in [spec/graphula-lookup-molecule-v1.md](graphula-lookup-molecule-v1.md): `molecule-eval` lazily consumes `graphula local-cell --compact --json` (`schema: "graphula/v1"`) over a strict process boundary, maintains a bounded `O(1)` arena-LRU of exact half-space cells with optional interval-certified `O(1)` tile KV indexing (`--tile-width`), streams `--jsonl` / `--stats-only` in `O(K)` memory, and persists warm cache snapshots (`--cache-in` / `--cache-out`).
