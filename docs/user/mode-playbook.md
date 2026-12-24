# Mode Playbook: When to Use Which Command

`graphula-lookup` turns compiled `graphula/v1` atlases and conditional 3D specs into exact rational decision gates, cliff-safe neighbor indexes, conformal uncertainty filters, and cached high-D evaluators — all with zero floating-point boundary drift and zero external dependencies.

Use this playbook to map a real engineering or AI-agent problem to the right subcommand.

## Problem → Mode Matrix

| Problem you are trying to solve | Command | Why this mode |
|---|---|---|
| **Gate a small or noisy LLM using coarse buckets instead of fake precision** | `tier-eval` | Evaluates qualitative tiers (`low`/`medium`/`high`, or `null`) over a 2D atlas or 3D `cond3d` spec. Resolves safe items with `coarse_early_exit: true` and returns exact `refine_axes` for cliff-straddling cases. |
| **Skip expensive model calls when a fast scorer's uncertainty box cannot cross a cliff** | `box-query`, `cond3d-box`, `batch-eval` | Proves exact box invariance (`invariant: true`, `0` false invariance) or escalates only records whose uncertainty region straddles a decision cliff. |
| **Measure a scorer's real empirical error shape instead of guessing `±dx`** | `calibrate` + `convex-query` | Runs split-conformal calibration (`--alpha 1/10`) on `(predicted, actual)` logs to fit an exact rational `box`, `diamond`, or correlated 8-gon `hull`, then tests exact polygon invariance via `convex-query`. |
| **Decide early when some inputs are still missing (`null`)** | `partial`, `cond3d-partial`, `multi-partial` | Proves `determined` early exit when known axes already lock the verdict, or emits exact crossing thresholds on missing axes. |
| **Extract structured fields from clean text/tables with zero LLM calls** | `extract` | Deterministic Markdown-table and key-value extraction with verified byte-offset provenance, conflict-to-interval widening, and immediate atlas/`cond3d` evaluation. |
| **Evaluate 3D+ `graphula/v1` graphs at high throughput without precompiling a grid** | `molecule-eval` | Lazily fetches exact `graphula local-cell --compact` polytopes, caches them in an arena LRU + `O(1)` interval-certified tile KV index (`--tile-width`), and supports streaming `--jsonl` / warm `--cache-in`/`--cache-out`. |
| **Retrieve `k` nearest precedents without crossing a policy cliff** | `locate`, `cond3d-locate`, `multi-locate` | Exact per-regime `k`-NN with `0%` cliff violations (unlike global KD-trees / ANN). |
| **Generate synthetic cliff-straddling test cases for QA or adversarial harnesses** | `mine-boundary` | Mines records within `eps` of a decision cliff and pairs each with certified exact-rational counterfactual coordinates across the wall (`graphula-lookup.boundary/v1`). |
| **Audit a `v1 -> v2` policy rollout before deploying** | `diff-atlas`, `cond3d-diff` | Quantifies exact verdict flips, transition matrices, and newly fragile near-cliff records. |
| **Find the exact minimum change to reach a target verdict** | `counterfactual`, `cond3d-counterfactual` | Exact rational projection onto a target regime, failing closed unless target membership certifies. |
| **Share an interactive zero-backend visual policy explorer** | `export-html`, `export-cond3d-html` | Emits standalone offline HTML+SVG explorers (including interactive 3D `z`-slice sliders). |

## Verified Recipes (Clean-Room Fixtures)

All commands below run offline from the repository root after `cargo build --release -p graphula-lookup-cli`.

### 1. Coarse-to-Fine Tier Gating for Small/Noisy Models (`tier-eval`)

Avoid forcing a small model to invent exact numbers like `73.4`. Let it emit coarse qualitative tiers (or `null` when unknown), resolve invariant items immediately, and only re-query the exact `refine_axes` that actually straddle a cliff:

```sh
printf '{"id":"story-1","tiers":{"source_trust":"authoritative","velocity":"viral","age_hours":"breaking"}}\n{"id":"story-2","tiers":{"source_trust":"standard","velocity":"steady","age_hours":null}}\n' \
  | ./target/release/graphula-lookup tier-eval \
      --spec fixtures/news-triage-3d-v1.json \
      --tiers fixtures/news-triage-3d-tiers.json \
      --input - --json
```

- `story-1` resolves immediately (`coarse_early_exit: true`, `verdict: "auto_publish"`, `refine_axes: []`).
- `story-2` flags `status: "cliff_straddling"` and returns `refine_axes: ["source_trust", "age_hours"]` — telling the caller not to waste work refining `velocity`.

### 2. Conformal Error Calibration From Logged Trajectories (`calibrate` + `convex-query`)

Compute exact rational conformal error templates directly from `(predicted, actual)` pairs (`--alpha` accepts exact rationals like `1/10` or `1/5` as well as decimals):

```sh
printf '{"id":"c1","predicted":{"x":"50","y":"50"},"actual":{"x":"53","y":"48"}}\n{"id":"c2","predicted":{"x":"20","y":"30"},"actual":{"x":"24","y":"27"}}\n{"id":"c3","predicted":{"x":"70","y":"20"},"actual":{"x":"67","y":"22"}}\n{"id":"c4","predicted":{"x":"40","y":"60"},"actual":{"x":"42","y":"57"}}\n' \
  | ./target/release/graphula-lookup calibrate \
      --dim 2 --axis-x x --axis-y y \
      --shape box --input - --alpha 1/5 --json
```

Use `--shape hull` when two scorer errors are correlated (shrinks template area dramatically vs. an axis-aligned box), then pass the shifted vertices to `convex-query --atlas ... --polygon ...`.

### 3. Zero-LLM Structured Extraction + Immediate Verdict (`extract`)

Extract deterministic fields with exact byte-offset provenance and evaluate them against a `cond3d` spec in one pass:

```sh
printf "Source Trust: 88\nVelocity: 75\nAge Hours: 4\n" \
  | ./target/release/graphula-lookup extract \
      --schema fixtures/news-triage-extract-schema.json \
      --spec fixtures/news-triage-3d-v1.json \
      --input - --json
```

### 4. Boundary-Guided Synthetic Test Generation (`mine-boundary`)

Extract cliff-edge records and exact certified opposite-side counterfactuals for regression suites or adversarial test harnesses:

```sh
./target/release/graphula-lookup mine-boundary \
  --atlas fixtures/tiered-slo-atlas2d.json \
  --records fixtures/sample-records.jsonl \
  --eps 5 --limit 3 --json
```

### 5. High-D Lazy Molecule Evaluation With Tile KV Caching (`molecule-eval`)

Evaluate arbitrary multi-axis `graphula/v1` graphs without precompiling a 2D/3D atlas, caching exact polytope cells across queries (requires a compiled `graphula` binary):

```sh
printf '{"id":"q1","params":{"lexical_entropy":"65","brand_similarity":"40","script_obfuscation":"30"}}\n{"id":"q2","params":{"lexical_entropy":"66","brand_similarity":"41","script_obfuscation":"31"}}\n' \
  | ./target/release/graphula-lookup molecule-eval \
      --graph ../graphula/fixtures/web-categorization.json \
      --axes lexical_entropy,brand_similarity,script_obfuscation \
      --output action --tile-width 10 \
      --graphula-bin ../graphula/target/release/graphula \
      --input - --json
```

## When NOT to Use `graphula-lookup`

- **Raw unstructured text/media parsing without structured cues:** Use an ML model or LLM upstream to produce scores, categories, or coarse tiers, then feed those into `graphula-lookup`.
- **One-off analytical SQL table scans over millions of cold rows:** A columnar SQL engine (e.g. DuckDB) beats cold JSONL ingestion; see [docs/user/limitations.md](limitations.md) for measured crossover points.
