#!/bin/sh
set -eu

ROOT="$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)"
BIN="${GRAPHULA_LOOKUP_BIN:-$ROOT/target/release/graphula-lookup}"
RULES_CSV="$ROOT/fixtures/tiered-slo-rules.csv"
V2_ATLAS="$ROOT/fixtures/tiered-slo-v2-atlas2d.json"
RECORDS_2D="$ROOT/fixtures/sample-records.jsonl"
SPEC_3D="$ROOT/fixtures/fleet-3d-policy.json"
RECORDS_3D="$ROOT/fixtures/fleet-3d-records.jsonl"
WASM_PATH="$ROOT/target/wasm32-unknown-unknown/release/graphula_lookup_ffi.wasm"

if [ ! -x "$BIN" ]; then
  echo "FAIL: missing release binary $BIN" >&2
  exit 1
fi

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/glookup_m3.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

# 1. Verify zero-friction linear rule-table CSV compiler -> canonical Atlas2D -> diff-atlas
CSV_ATLAS="$TMP_DIR/csv_v1.json"
COMPILE_SUMMARY="$("$BIN" compile-rules --rules "$RULES_CSV" --out "$CSV_ATLAS" --json)"
DIFF_CSV_V2="$("$BIN" diff-atlas \
  --old-atlas "$CSV_ATLAS" \
  --new-atlas "$V2_ATLAS" \
  --records "$RECORDS_2D" \
  --eps 5 --limit 10 --json)"

CSV_CLIFFS="$(python3 -B - "$COMPILE_SUMMARY" "$DIFF_CSV_V2" <<'PY'
import json, sys
comp = json.loads(sys.argv[1])
diff = json.loads(sys.argv[2])
assert comp["kind"] == "compile_rules", comp
assert comp["graph_id"] == "tiered-slo-csv-v1", comp
assert comp["n_cliffs"] == 6, comp
assert diff["kind"] == "diff_atlas", diff
assert diff["flipped_count"] > 0, diff
print(comp["n_cliffs"])
PY
)"

# 2. Verify conditional 3D critical z-breakpoints, cross-section slicing, and 3D k-NN locate
SLICE_JSON="$("$BIN" cond3d-slice --spec "$SPEC_3D" --z 50 --json)"
LOC_3D="$("$BIN" cond3d-locate --spec "$SPEC_3D" --records "$RECORDS_3D" --x 20 --y 20 --z 10 --k 3 --json)"

# 3. Verify conditional 3D partial early-exit (z=90, x=95 -> shed) and 1D z-interval sweep (x=10, y=10)
PART_Z90="$("$BIN" cond3d-partial --spec "$SPEC_3D" --z 90 --json)"
PART_X95="$("$BIN" cond3d-partial --spec "$SPEC_3D" --x 95 --json)"
PART_XY="$("$BIN" cond3d-partial --spec "$SPEC_3D" --x 10 --y 10 --json)"

CRIT_Z_CNT="$(python3 -B - "$SLICE_JSON" "$LOC_3D" "$PART_Z90" "$PART_X95" "$PART_XY" <<'PY'
import json, sys
sl, loc, pz, px, pxy = [json.loads(s) for s in sys.argv[1:]]
assert sl["kind"] == "cond3d_slice", sl
assert len(sl["critical_z"]) >= 3, sl
assert sl["atlas"]["schema"] == "graphula/v1", sl
assert loc["kind"] == "cond3d_locate", loc
assert loc["status"] == "inDomain" and loc["verdict"] == "healthy", loc
assert loc["cliff_violations"] == 0 and len(loc["neighbors"]) == 3, loc
assert pz["status"] == "determined" and pz["early_exit"] is True and pz["verdict"] == "shed", pz
assert px["status"] == "determined" and px["early_exit"] is True and px["verdict"] == "shed", px
assert pxy["status"] == "unresolved" and pxy["intervals_1d_axis"] == "queue_depth", pxy
ivs = pxy["intervals_1d"]
assert len(ivs) == 2 and ivs[0]["verdict"] == "healthy" and ivs[0]["hi"] == "85" and not ivs[0]["hi_closed"], pxy
assert ivs[1]["verdict"] == "shed" and ivs[1]["lo"] == "85" and ivs[1]["lo_closed"], pxy
print(len(sl["critical_z"]))
PY
)"

# 4. Negative checks: raw IEEE-754 float in 3D JSONL and non-linear rule expression must fail closed
printf '{"id":"bad3d","error_rate":12.5,"latency":"10","queue_depth":"10"}\n' > "$TMP_DIR/bad3d.jsonl"
if "$BIN" cond3d-locate --spec "$SPEC_3D" --records "$TMP_DIR/bad3d.jsonl" --x 10 --y 10 --z 10 --json >/dev/null 2>&1; then
  echo "FAIL: raw float 3D JSONL unexpectedly succeeded" >&2
  exit 1
fi

cat > "$TMP_DIR/bad_rules.csv" <<'EOF'
# graph_id=bad
# axis_x=x:0..10
# axis_y=y:0..10
# default=ok
rule_id,verdict,expr
nonlin,bad,x * y >= 10
EOF
if "$BIN" compile-rules --rules "$TMP_DIR/bad_rules.csv" >/dev/null 2>&1; then
  echo "FAIL: non-linear x * y rule unexpectedly succeeded" >&2
  exit 1
fi

# 5. Verify offline conditional 3D z-slider HTML workbench export
COND3D_HTML="$TMP_DIR/cond3d.html"
"$BIN" export-cond3d-html \
  --spec "$SPEC_3D" \
  --records "$RECORDS_3D" \
  --steps 15 \
  --out "$COND3D_HTML" >/dev/null

HTML_BYTES="$(python3 -B - "$COND3D_HTML" <<'PY'
import pathlib, sys
html = pathlib.Path(sys.argv[1]).read_text(encoding="utf-8")
for marker in ('<input id="z-slider" type="range"', 'id="cond3d-svg"', 'id="cond3d-data"'):
    assert marker in html, f"missing cond3d HTML marker: {marker}"
stripped = html.replace('xmlns="http://www.w3.org/2000/svg"', "")
assert "http://" not in stripped and "https://" not in stripped, "unexpected external URL in offline cond3d HTML"
print(len(html.encode("utf-8")))
PY
)"

# 6. Verify pure wasm32 FFI exports when Node is available
NODE_WASM_STATUS="skipped"
if command -v node >/dev/null 2>&1 && [ -s "$WASM_PATH" ]; then
  node - "$WASM_PATH" "$RULES_CSV" "$SPEC_3D" <<'JS'
const fs = require("fs");
const [wasmPath, rulesPath, specPath] = process.argv.slice(2);
const wasmBytes = fs.readFileSync(wasmPath);
const rulesBytes = fs.readFileSync(rulesPath);
const specBytes = fs.readFileSync(specPath);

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

  const rp = allocCopy(rulesBytes);
  const compiled = takeJson(e.gl_compile_rules_json(rp, rulesBytes.length));
  e.gl_dealloc(rp, rulesBytes.length);
  if (compiled.graph_id !== "tiered-slo-csv-v1" || compiled.adjacencies.length !== 6) {
    throw new Error("unexpected wasm compile_rules: " + JSON.stringify(compiled));
  }

  const sp = allocCopy(specBytes);
  const zBytes = Buffer.from("90", "utf8");
  const zp = allocCopy(zBytes);
  const part = takeJson(e.gl_cond3d_partial_json(sp, specBytes.length, 0, 0, 0, 0, zp, zBytes.length));
  e.gl_dealloc(sp, specBytes.length);
  e.gl_dealloc(zp, zBytes.length);
  if (!part.early_exit || part.verdict !== "shed") {
    throw new Error("unexpected wasm cond3d_partial: " + JSON.stringify(part));
  }
})().catch((err) => {
  console.error(err);
  process.exit(1);
});
JS
  NODE_WASM_STATUS="ok"
fi

echo "[M3] PASS: csv_cliffs=${CSV_CLIFFS} cond3d_crit_z=${CRIT_Z_CNT} partial_early_exit=ok node_wasm=${NODE_WASM_STATUS} cond3d_html=${HTML_BYTES}B"
