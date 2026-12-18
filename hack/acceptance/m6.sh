#!/bin/sh
set -eu

ROOT="$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)"
BIN="${GRAPHULA_LOOKUP_BIN:-$ROOT/target/release/graphula-lookup}"
WASM_PATH="$ROOT/target/wasm32-unknown-unknown/release/graphula_lookup_ffi.wasm"
NEWS_V1="$ROOT/fixtures/news-triage-3d-v1.json"
NEWS_V2="$ROOT/fixtures/news-triage-3d-v2.json"
NEWS_RECS="$ROOT/fixtures/news-triage-3d-records.jsonl"
CSV_RULES="$ROOT/fixtures/tiered-slo-rules.csv"

if [ ! -x "$BIN" ]; then
  echo "FAIL: missing release binary $BIN" >&2
  exit 1
fi

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/glookup_m6.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

# 1. P0 regression: strict inequality (<, >) must fail closed in compile-rules
STRICT_CSV="$TMP_DIR/strict.csv"
cp "$CSV_RULES" "$STRICT_CSV"
printf '\nstrict_bad,shed,load_pct < 10\n' >> "$STRICT_CSV"
if "$BIN" compile-rules --rules "$STRICT_CSV" --json >/dev/null 2>"$TMP_DIR/strict.err"; then
  echo "FAIL: compile-rules accepted strict inequality '<'" >&2
  exit 1
fi

# 2. Streaming JSONL cond3d-diff CLI vs columnar Python NativeCond3DIndex parity + den==0 fail-closed
CLI_DIFF="$("$BIN" cond3d-diff --old-spec "$NEWS_V1" --new-spec "$NEWS_V2" --records "$NEWS_RECS" --eps 5 --json)"
PARITY_STATUS="$(python3 -B - "$ROOT" "$NEWS_V1" "$NEWS_V2" "$NEWS_RECS" "$CLI_DIFF" <<'PY'
import json, pathlib, sys
root = pathlib.Path(sys.argv[1])
v1_p, v2_p, rec_p = [pathlib.Path(x) for x in sys.argv[2:5]]
cli_diff = json.loads(sys.argv[5])
sys.path.insert(0, str(root / "bindings" / "python"))
from fractions import Fraction
from graphula_lookup import NativeCond3DIndex

rows = [json.loads(ln) for ln in rec_p.read_text(encoding="utf-8").splitlines() if ln.strip()]
xs = [Fraction(str(r["source_trust"])) for r in rows]
ys = [Fraction(str(r["velocity"])) for r in rows]
zs = [Fraction(str(r["age_hours"])) for r in rows]
arr_diff = NativeCond3DIndex.cond3d_diff_rational_arrays(
    v1_p.read_bytes(),
    v2_p.read_bytes(),
    [f.numerator for f in xs],
    [f.denominator for f in xs],
    [f.numerator for f in ys],
    [f.denominator for f in ys],
    [f.numerator for f in zs],
    [f.denominator for f in zs],
    eps="5",
    limit=25,
)
assert arr_diff["flipped_count"] == cli_diff["flipped_count"], (arr_diff, cli_diff)
assert arr_diff["transition_matrix"] == cli_diff["transition_matrix"]
assert arr_diff["slab_flips"] == cli_diff["slab_flips"]

try:
    NativeCond3DIndex.cond3d_diff_rational_arrays(
        v1_p.read_bytes(), v2_p.read_bytes(), [1], [0], [1], [1], [1], [1], eps="5", limit=5
    )
    raise AssertionError("den==0 did not fail closed")
except RuntimeError:
    pass
print("ok")
PY
)"

# 3. Showcase JS + WASM stateful GlCond3DIndex / gl_cond3d_diff_rational_arrays checks
WASM_STATUS="skipped"
if command -v node >/dev/null 2>&1; then
  node --check "$ROOT/showcase/app.js"
  python3 -B - "$ROOT/showcase/app.js" <<'PY'
import pathlib, sys
src = pathlib.Path(sys.argv[1]).read_text(encoding="utf-8")
assert "compiled.domain" not in src, "removed Tab 2 compiled.domain crash returned"
assert "reg.outputs.verdict" not in src, "hardcoded reg.outputs.verdict returned"
assert ">>> 0" in src, "missing unsigned pointer coercion in WasmEngine"
PY
  if [ -s "$WASM_PATH" ]; then
    node - "$WASM_PATH" "$NEWS_V1" "$NEWS_V2" "$NEWS_RECS" <<'JS'
const fs = require("fs");
const [wasmPath, v1Path, v2Path, recPath] = process.argv.slice(2);
(async () => {
  const mod = await WebAssembly.compile(fs.readFileSync(wasmPath));
  if (WebAssembly.Module.imports(mod).length !== 0) {
    throw new Error("Expected 0 host imports in wasm32 module");
  }
  const e = (await WebAssembly.instantiate(mod, {})).exports;
  for (const sym of [
    "gl_cond3d_index_new",
    "gl_cond3d_index_locate_json",
    "gl_cond3d_index_partial_json",
    "gl_cond3d_index_counterfactual_json",
    "gl_cond3d_diff_rational_arrays",
  ]) {
    if (typeof e[sym] !== "function") {
      throw new Error(`Missing WASM export: ${sym}`);
    }
  }
  const enc = new TextEncoder();
  const dec = new TextDecoder("utf-8");
  const withBytes = (s, fn) => {
    const b = enc.encode(s);
    if (!b.length) return fn(0, 0);
    const p = e.gl_alloc(b.length) >>> 0;
    new Uint8Array(e.memory.buffer, p, b.length).set(b);
    try { return fn(p, b.length); } finally { e.gl_dealloc(p, b.length); }
  };
  const takeJson = (ptr) => {
    const p = ptr >>> 0;
    if (!p) {
      const len = e.gl_last_error_len() >>> 0;
      const ep = e.gl_last_error_ptr() >>> 0;
      throw new Error(len ? dec.decode(new Uint8Array(e.memory.buffer, ep, len)) : "wasm err");
    }
    try {
      return JSON.parse(dec.decode(new Uint8Array(e.memory.buffer, p, e.gl_cstr_len(p) >>> 0)));
    } finally { e.gl_string_free(p); }
  };
  const v1 = fs.readFileSync(v1Path, "utf8");
  const recs = fs.readFileSync(recPath, "utf8");
  const h = withBytes(v1, (sp, sl) => withBytes(recs, (rp, rl) => e.gl_cond3d_index_new(sp, sl, rp, rl) >>> 0));
  if (!h) throw new Error("gl_cond3d_index_new failed");
  try {
    const loc = withBytes("60.5", (xp, xl) => withBytes("40", (yp, yl) => withBytes("12", (zp, zl) =>
      takeJson(e.gl_cond3d_index_locate_json(h, xp, xl, yp, yl, zp, zl, 5)))));
    if (loc.cliff_violations !== 0) throw new Error("unexpected cliff violation");
  } finally {
    e.gl_cond3d_index_free(h);
  }
})().catch((err) => { console.error(err); process.exit(1); });
JS
    WASM_STATUS="ok"
  fi
fi

# 4. Offline breast-cancer real-world benchmark parity check (when numpy/scipy/sklearn installed)
OFFLINE_BENCH="skipped"
if python3 -B -c "import numpy, scipy, sklearn" 2>/dev/null; then
  BC_OUT="$TMP_DIR/bc-m6.json"
  python3 -B "$ROOT/scripts/bench_realworld.py" --dataset breast-cancer --binary "$BIN" --json-out "$BC_OUT" >/dev/null
  python3 -B - "$BC_OUT" <<'PY'
import json, pathlib, sys
rep = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
assert rep["held_out_disjoint"] is True
assert rep["graphula_lookup_3d"]["cliff_violations"] == 0
assert rep["scipy_ckdtree_per_verdict"]["cliff_violations"] == 0
assert rep["graphula_lookup_3d"]["diff_flipped_count"] == rep["expected_diff_flips"]
PY
  OFFLINE_BENCH="ok"
fi

echo "[M6] PASS: parity=${PARITY_STATUS} wasm=${WASM_STATUS} offline_bench=${OFFLINE_BENCH}"
