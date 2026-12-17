#!/bin/sh
set -eu

ROOT="$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)"
BIN="${GRAPHULA_LOOKUP_BIN:-$ROOT/target/release/graphula-lookup}"
SPEC_V1="$ROOT/fixtures/fleet-3d-policy.json"
SPEC_V2="$ROOT/fixtures/fleet-3d-v2-policy.json"
RECS_3D="$ROOT/fixtures/fleet-3d-records.jsonl"
WASM_PATH="$ROOT/target/wasm32-unknown-unknown/release/graphula_lookup_ffi.wasm"

if [ ! -x "$BIN" ]; then
  echo "FAIL: missing release binary $BIN" >&2
  exit 1
fi

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/glookup_m4.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

# 1. Verify cond3d-diff, cond3d-counterfactual, and cond3d-bench CLI paths
DIFF_JSON="$("$BIN" cond3d-diff \
  --old-spec "$SPEC_V1" \
  --new-spec "$SPEC_V2" \
  --records "$RECS_3D" \
  --eps 5 --limit 20 --json)"

CF_JSON="$("$BIN" cond3d-counterfactual \
  --spec "$SPEC_V1" \
  --records "$RECS_3D" \
  --x 20 --y 20 --z 10 \
  --target shed --k 3 --json)"

BENCH_JSON="$("$BIN" cond3d-bench \
  --spec "$SPEC_V1" \
  --n-records 2000 \
  --n-queries 100 \
  --json)"

FLIPS="$(python3 -B - "$DIFF_JSON" "$CF_JSON" "$BENCH_JSON" <<'PY'
import json, sys
diff, cf, bench = [json.loads(s) for s in sys.argv[1:]]
assert diff["kind"] == "cond3d_diff", diff
assert diff["flipped_count"] == 5 and len(diff["slab_flips"]) >= 1, diff
assert cf["kind"] == "cond3d_counterfactual", cf
assert cf["certified_target_regime"] is True, cf
assert len(cf["target_point"]) == 3 and cf["l2_dist"] is not None, cf
assert bench["kind"] == "cond3d_bench", bench
assert bench["n_records"] == 2000 and bench["n_queries"] == 100, bench
assert bench["cliff_violations"] == 0 and bench["critical_z_count"] >= 3, bench
print(diff["flipped_count"])
PY
)"

# 2. Verify persistent serve --cond3d session (error recovery, locate, partial, counterfactual, reload)
SERVE_OUT="$TMP_DIR/serve3d.jsonl"
"$BIN" serve --cond3d "$SPEC_V1" --records "$RECS_3D" --jsonl > "$SERVE_OUT" <<EOF
{not valid json
{"op":"cond3d_locate","x":"20","y":"20","z":"10","k":3}
{"op":"cond3d_partial","z":"90"}
{"op":"cond3d_counterfactual","x":"20","y":"20","z":"10","target":"shed","k":3}
{"op":"reload","cond3d":"$SPEC_V2","records":"$RECS_3D"}
{"op":"cond3d_locate","x":"50","y":"40","z":"15","k":3}
EOF

python3 -B - "$SERVE_OUT" <<'PY'
import json, pathlib, sys
lines = pathlib.Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
assert len(lines) == 6, f"expected 6 session responses, got {len(lines)}"
objs = [json.loads(line) for line in lines]
assert "error" in objs[0], objs[0]
assert objs[1]["kind"] == "cond3d_locate" and objs[1]["verdict"] == "healthy" and objs[1]["cliff_violations"] == 0, objs[1]
assert objs[2]["kind"] == "cond3d_partial" and objs[2]["early_exit"] is True and objs[2]["verdict"] == "shed", objs[2]
assert objs[3]["kind"] == "cond3d_counterfactual" and objs[3]["certified_target_regime"] is True, objs[3]
assert objs[4]["kind"] == "reload" and objs[4]["status"] == "ok", objs[4]
assert objs[5]["kind"] == "cond3d_locate" and objs[5]["graph_id"] == "fleet-3d-slo-v2", objs[5]
PY

# 3. Verify offline real-world benchmark smoke test when scientific packages are present
RW_SMOKE="skipped"
if python3 -B -c "import numpy, scipy, sklearn" >/dev/null 2>&1; then
  GRAPHULA_LOOKUP_BIN="$BIN" python3 -B "$ROOT/scripts/bench_realworld.py" --dataset breast-cancer > "$TMP_DIR/rw_bc.json"
  python3 -B - "$TMP_DIR/rw_bc.json" <<'PY'
import json, pathlib, sys
rep = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
assert rep["dataset"] == "breast-cancer" and rep["n_records"] == 569, rep
assert rep["graphula_lookup_3d"]["cliff_violations"] == 0, rep
assert rep["graphula_lookup_3d"]["diff_flipped_count"] == rep["sqlite3"]["diff_flipped_count"], rep
assert rep["graphula_lookup_2d"]["cliff_band_2d_total_hits"] == rep["sqlite3"]["cliff_band_2d_total_hits"], rep
assert rep["graphula_lookup_3d_partial"]["false_certainty_count"] == 0, rep
PY
  RW_SMOKE="ok"
fi

# 4. Verify pure wasm32 cond3d diff, counterfactual, and index lifecycle when Node is available
NODE_WASM_STATUS="skipped"
if command -v node >/dev/null 2>&1 && [ -s "$WASM_PATH" ]; then
  node - "$WASM_PATH" "$SPEC_V1" "$SPEC_V2" "$RECS_3D" <<'JS'
const fs = require("fs");
const [wasmPath, v1Path, v2Path, recsPath] = process.argv.slice(2);
const wasmBytes = fs.readFileSync(wasmPath);
const v1Bytes = fs.readFileSync(v1Path);
const v2Bytes = fs.readFileSync(v2Path);
const recsBytes = fs.readFileSync(recsPath);

(async () => {
  const mod = await WebAssembly.compile(wasmBytes);
  if (WebAssembly.Module.imports(mod).length !== 0) {
    throw new Error("Expected zero host imports in wasm32 module");
  }
  const instance = await WebAssembly.instantiate(mod, {});
  const e = instance.exports;
  const allocCopy = (buf) => {
    const p = e.gl_alloc(buf.length);
    if (!p) throw new Error("gl_alloc failed");
    new Uint8Array(e.memory.buffer).set(buf, p);
    return p;
  };
  const takeJson = (ptr) => {
    if (!ptr) throw new Error("null pointer from wasm export");
    const len = e.gl_cstr_len(ptr);
    const s = Buffer.from(e.memory.buffer, ptr, len).toString("utf8");
    e.gl_string_free(ptr);
    return JSON.parse(s);
  };

  const p1 = allocCopy(v1Bytes);
  const p2 = allocCopy(v2Bytes);
  const pr = allocCopy(recsBytes);
  const epsB = Buffer.from("5", "utf8");
  const pe = allocCopy(epsB);
  const diff = takeJson(e.gl_cond3d_diff_json(p1, v1Bytes.length, p2, v2Bytes.length, pr, recsBytes.length, pe, epsB.length, 20));
  if (diff.flipped_count !== 5) {
    throw new Error("unexpected wasm cond3d_diff: " + JSON.stringify(diff));
  }

  const xB = Buffer.from("20", "utf8");
  const yB = Buffer.from("20", "utf8");
  const zB = Buffer.from("10", "utf8");
  const tB = Buffer.from("shed", "utf8");
  const px = allocCopy(xB);
  const py = allocCopy(yB);
  const pz = allocCopy(zB);
  const pt = allocCopy(tB);
  const cf = takeJson(e.gl_cond3d_counterfactual_json(
    p1, v1Bytes.length, pr, recsBytes.length,
    px, xB.length, py, yB.length, pz, zB.length, pt, tB.length, 3
  ));
  if (!cf.certified_target_regime) {
    throw new Error("unexpected wasm cond3d_counterfactual: " + JSON.stringify(cf));
  }

  for (const [ptr, sz] of [
    [p1, v1Bytes.length],
    [p2, v2Bytes.length],
    [pr, recsBytes.length],
    [pe, epsB.length],
    [px, xB.length],
    [py, yB.length],
    [pz, zB.length],
    [pt, tB.length],
  ]) {
    e.gl_dealloc(ptr, sz);
  }
})().catch((err) => {
  console.error(err);
  process.exit(1);
});
JS
  NODE_WASM_STATUS="ok"
fi

echo "[M4] PASS: cond3d_diff_flips=${FLIPS} serve_cond3d=ok realworld_smoke=${RW_SMOKE} node_wasm=${NODE_WASM_STATUS}"
