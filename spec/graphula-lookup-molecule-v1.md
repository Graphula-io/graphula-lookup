# `graphula-lookup.molecule/v1` — High-D Lazy Molecule Cache & `O(1)` Tile KV Contract

Status: **Draft v1.0 (2026-12-25)** — governs `crates/graphula-lookup-core/src/molecule.rs` and `graphula-lookup molecule-eval`.

## 1. Purpose & Process Boundary

`molecule-eval` scales exact rational policy lookup past explicit 2D/3D cell enumeration without incurring exponential `O(m^d)` polytope compilation:

- **Strict process boundary (zero Cargo coupling):** `graphula-lookup` does not link against `graphula-core`. On a cache miss, `SubprocessCellExtractor` invokes `graphula local-cell --compact --json` (configurable via `--graphula-bin` or `GRAPHULA_BIN`) and validates the returned `schema: "graphula/v1"`, `kind: "local_cell"` atom.
- **Exact rational arithmetic everywhere:** All coordinates, wall coefficients, right-hand sides, tile widths (`--tile-width`), and affine numeric output formulas use exact `Rat` with arbitrary-precision `BigRat` overflow fallback. Raw IEEE-754 JSON floats in query lines, snapshots, or extracted atoms are rejected fail-closed.

## 2. Input Query Stream (`--input <queries.jsonl|->`)

Each non-empty line is a JSON object parsed line-by-line in `O(1)` memory (`parse_molecule_query_line`):

```json
{
  "id": "q-1",
  "point": {"x0": "25", "x1": "40", "x2": "15"},
  "fixed_params": {"limit": "100"},
  "circumstances": {"region": "us"}
}
```

- `id` *(optional string)*: defaults to `"q-<1-based-line-number>"`.
- `point` *(optional object)*: map of active axis name -> exact rational (JSON integer or exact string `"p"`, `"p/q"`, `"d.ddd"`).
- `params` *(optional object)*: convenience map; keys belonging to `--axes` (or all keys when `--axes` is empty) populate `point`, while non-active keys populate `fixed_params` (`null` represents an explicitly missing parameter).
- `fixed_params` *(optional object)*: per-query inactive parameter overrides (`null` or exact rational).
- `circumstances` *(optional object)*: per-query circumstance overrides (string, array of strings for set circumstances, or `null`).
- At least one coordinate must be supplied in `point` or `params`; raw IEEE-754 JSON floats fail closed with a line-numbered error.

## 3. 3-Tier Lookup Semantics & `O(1)` Tile KV (`MoleculeKvStore`)

`MoleculeCache` holds at most `capacity` (default `256`, `--capacity <K>`) `LocalCellAtom` entries in an `O(1)` arena doubly-linked-list LRU, keyed by `(MoleculeContextKey, cell_id)`, plus an optional pluggable fallible spatial key-value index (`MoleculeKvStore`: `get`/`put`/`remove`/`clear` return `Result<_, LookupError>`) activated by `--tile-width <q>` (`q > 0`):

1. **Tier 0 — Interval-Certified Pure Tile KV (`hit_tier: "pure_tile_kv"`):**
   - For active axes `a_1, ..., a_d`, each query maps to integer tile coordinates `q_j = floor(x_j / Δ)` using exact rational floor division (`floor_div_rat`), hashed together with `graph_id`, `graph_sha256`, canonical sorted active axes, effective fixed params, canonically sorted set/scalar circumstances, output filter, `include_param_bounds`, `strict_missing`, and `Δ` into a `TileKey`.
   - When an atom is inserted or stamped onto a tile, `AtomWall::contains_entire_tile` certifies via exact interval arithmetic in `O(m * d)` (zero `2^d` corner enumeration) whether every point in the closed hyper-tile `∏_j [q_j * Δ, (q_j + 1) * Δ]` satisfies every wall of the atom (`==` equality walls never certify a full width `> 0` tile).
   - If certified, the tile is stored as `TileBucket::Pure { cell_id }`. Future queries hashing into that tile resolve in **`O(d)` key construction + `O(1)` KV lookup** — independent of cache capacity `K`, with zero half-space wall checks and zero `O(K)` cache scans.
   - If a tile straddles a wall, it is stored as `TileBucket::Straddling { candidates }`, restricting subsequent wall checks strictly to the cell IDs touching that tile.
   - Tile entries are bounded (`max_tile_entries = max(capacity * 32, 4096)`) with **bounded FIFO single-entry eviction** (evicting only the oldest tile key via `remove` instead of clearing the table).
   - On a KV tile miss when `--tile-width` is active, cached atoms are checked (starting at MRU) so off-center tiles inside an already-cached atom resolve in-process without spawning a cold `graphula` subprocess, and the newly visited tile is stamped into `MoleculeKvStore` for future `O(1)` hits.
2. **Tier 1 — Inscribed Solid Core (`hit_tier: "solid_core"`):**
   - Checks `||x - center||_inf <= linf_radius` (or `< linf_radius` when `solid_core.closed == false`) in `O(d)` exact arithmetic with zero dot products.
3. **Tier 2 — Exact Polytope Shell (`hit_tier: "polytope_shell"`):**
   - Checks every sparse half-space wall `sum(coeff_j * x_j) <op> rhs` (`<`, `<=`, `==`) in exact `Rat`/`BigRat` arithmetic.
4. **Cache Miss (`hit_tier: "miss"`):**
   - Invokes `graphula local-cell --compact --json`, validates the returned `LocalCellAtom`, evaluates its outputs at `point`, inserts at MRU (evicting LRU in `O(1)` when `len == capacity`), stamps the tile KV if `--tile-width` is enabled, and records a 1-hop `MoleculeBond` whenever the query crossed exactly one wall of the previous cell in the same `MoleculeContextKey`.

Without `--tile-width`, `lookup_cached` scans atoms in MRU -> LRU order (`O(K)` worst case) testing Tier 1 (`solid_core`) then Tier 2 (`polytope_shell`).

## 4. Output Contracts (`schema: "graphula-lookup.molecule/v1"`)

`molecule-eval` supports four mutually exclusive output modes (at most one of `--json`, `--jsonl`, or `--stats-only`; default is human-readable text):

### 4.1 Per-Query Result (`MoleculeQueryResult`)

Emitted once per input query line in `--jsonl` mode and inside `items[]` in `--json` mode:

```json
{
  "id": "q-1",
  "cell_id": "sha256:...",
  "hit_tier": "pure_tile_kv",
  "point": {"x0": "25", "x1": "40"},
  "outputs": {
    "verdict": {"status": "determined", "type": "sym", "value": "review"},
    "score": {"status": "determined", "type": "num", "value": "115/2"}
  },
  "active_branches": ["b1"],
  "citations": ["c1"]
}
```

- `hit_tier`: `"pure_tile_kv"` | `"solid_core"` | `"polytope_shell"` | `"miss"`.
- `outputs.<name>`: exact 3-valued outcome (`{"status":"determined","type":"num"|"sym"|"set","value":...}`, `{"status":"unresolved","missing":"..."}`, or `{"status":"outsideScope","boundary":"..."}`).

### 4.2 Streaming Summary (`--jsonl` final line & `--stats-only`)

```json
{
  "schema": "graphula-lookup.molecule/v1",
  "kind": "molecule_eval_summary",
  "graph_id": "policy-50d",
  "active_axes": ["x0", "x1"],
  "stats": {
    "capacity": 256,
    "cached_atoms": 16,
    "tile_kv_entries": 16,
    "tile_width": "10",
    "total_queries": 100000,
    "total_hits": 99984,
    "pure_tile_kv_hits": 99984,
    "solid_core_hits": 0,
    "polytope_shell_hits": 0,
    "cache_misses": 16,
    "evictions": 0,
    "discovered_bonds": 15,
    "hit_rate": "6249/6250"
  },
  "bonds": [
    {
      "from_cell_id": "sha256:...",
      "wall_id": 0,
      "wall_formula": "x0 < 50",
      "to_cell_id": "sha256:..."
    }
  ]
}
```

- In `--jsonl` mode, `N` per-query lines precede this single `kind: "molecule_eval_summary"` line; peak memory stays bounded by `O(capacity + tile_kv_entries)` regardless of `N`.
- In `--stats-only` mode, only this single summary line is emitted (still streaming `O(1)` input ingestion).
- In `--json` mode, a single object with `"kind": "molecule_eval"` includes all summary fields plus `"items": [MoleculeQueryResult, ...]`.

### 4.3 Warm Cache Snapshots (`--cache-in` / `--cache-out`)

`--cache-out <path>` serializes graph identity (`graph_id`, `graph_sha256`), live atoms (in MRU order, retaining raw `graphula/v1` `local_cell` JSON only when `--cache-out` is set), and discovered 1-hop `bonds`:

```json
{
  "schema": "graphula-lookup.molecule/v1",
  "kind": "molecule_cache",
  "graph_id": "policy-50d",
  "graph_sha256": "<64-char-hex-sha256>",
  "stats": { ... },
  "atoms": [ { "schema": "graphula/v1", "kind": "local_cell", ... } ],
  "bonds": [ { "from_cell_id": "...", "wall_id": 0, "wall_formula": "...", "to_cell_id": "..." } ]
}
```

`--cache-in <path>` validates fail-closed that `schema == "graphula-lookup.molecule/v1"`, `kind == "molecule_cache"`, and that `graph_id` and `graph_sha256` (when present) match the target `--graph` file. It replays `atoms` in reverse order to preserve exact MRU recency, resets `evictions = 0`, restores `bonds`, and pre-stamps each matching atom's `core_center` tile into the tile KV when `--tile-width` is active (off-center tiles resolve from cached atoms without spawning a subprocess and are stamped lazily on first visit).

## 5. Scope & Honest Failure Modes

- **Cold-miss subprocess overhead:** Each cache miss spawns `graphula local-cell --compact --json`. When traffic exhibits spatial or regime locality (count-valued metrics, clustered operational telemetry, repeating policy regimes), cache hit rates approach `99%+` and KV hits run in `O(1)` with `K`. On uniformly random high-D noise across thousands of disjoint orthants (`2^d` cells), nearly every query misses and `graphula batch --jsonl --jobs N` is strictly faster.
- **Numeric active axes only:** `molecule-eval` indexes numeric active axes (`active_axes`). Atoms carrying non-empty `active_set_axes` / `set_axes` are rejected fail-closed so set-valued wall constraints are never silently ignored; keep set-valued circumstances pinned per query via `circumstances` or `--circumstance-json` (which are canonically sorted so `["b","a"]` and `["a","b"]` share cache keys).
- **Interval-certified tile width trade-off:** Choosing `--tile-width` wider than the smallest regime margin causes tiles to straddle walls (`TileBucket::Straddling`), falling back to cell wall checks rather than `pure_tile_kv` hits. Exactness is never compromised (zero false `pure_tile_kv` hits).
- **Context & graph isolation:** Atoms and tile keys are isolated by `graph_id`, `graph_sha256`, `active_axes`, `fixed_params`, canonicalized `circumstances`, `outputs`, `include_param_bounds`, `strict_missing`, and declared graph defaults (preventing omitted-default vs explicit-`null` or `--strict-missing` cross-contamination). Queries with different graphs, fixed parameters, or circumstances never falsely reuse another context's atom or tile key.
