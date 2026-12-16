# Limitations & Scope

- **2D Compiled Atlases & `N`-D Slice Joins (`M0`–`M2`):** Indexes 2D (`atlas2d`) convex regime partitions compiled from `graphula/v1` policies plus circumstance-filtered multi-atlas `N`-D slice joins (`graphula-lookup.multi/v1`); arbitrary undecomposed `N`-D general polytopes remain out of scope for direct single-polytope indexing.
- **Single-Node In-Memory Index (`M0`):** Built for fast in-process or persistent-worker (`serve --jsonl`) queries up to `1M+` records (`105.8–120.3 ms` build at `N=1M`); disk-backed persistence and distributed sharding are out of scope for `M0`.
- **Where SQLite & KD-Trees Still Win:**
  - Exact primary-key lookups (`WHERE id = ?`) and ad-hoc relational joins belong in a relational database (`sqlite3` takes `1.1 us` on PK lookup).
  - Unconstrained raw numeric `k`-NN in Python (`scipy.spatial.cKDTree`, `1.09–1.37 us` at `N=1M`) beats string-materialized CLI `LocateReport` (`1.8 us`) when no cliff safety is required, whereas both zero-alloc Rust `locate_knn_raw` (`0.40–0.43 us`) and Python `ctypes` `NativeRegimeIndex.batch_locate_knn_raw_rat` (`0.68–0.79 us`) are faster than `cKDTree` while keeping `0` cliff violations.
- **When `partial` Cannot Early-Exit:** On purely oblique rules with no axis-aligned overrides (such as `oblique-risk-policy-v1`), single-axis slices always cross multiple regimes (`0.0%` early-exit rate) and `partial` honestly returns `unresolved` with the exact cliff thresholds.
