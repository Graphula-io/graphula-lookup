# Limitations & Scope

- **2D Compiled Atlases (`M0`):** Indexes 2D (`atlas2d`) convex regime partitions compiled from `graphula/v1` policies. Higher-dimensional slices (`N`-D multi-atlas joins) are deferred to `M2`.
- **Single-Node In-Memory Index (`M0`):** Built for fast in-process or persistent-worker (`serve --jsonl`) queries up to `1M+` records (`190–206 ms` build at `N=1M`); disk-backed persistence and distributed sharding are out of scope for `M0`.
- **Where SQLite & KD-Trees Still Win:**
  - Exact primary-key lookups (`WHERE id = ?`) and ad-hoc relational joins belong in a relational database (`sqlite3` takes `1.0–1.3 us` on PK lookup).
  - Unconstrained raw Euclidean `k`-NN without decision-boundary safety is faster in `scipy.spatial.cKDTree` (`1.0–1.4 us` vs. `3.6–5.0 us` in `graphula-lookup` at `N=1M`), at the cost of crossing policy cliffs near boundaries.
- **When `partial` Cannot Early-Exit:** On purely oblique rules with no axis-aligned overrides (such as `oblique-risk-policy-v1`), single-axis slices always cross multiple regimes (`0.0%` early-exit rate) and `partial` honestly returns `unresolved` with the exact cliff thresholds.
