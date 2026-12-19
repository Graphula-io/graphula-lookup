#!/bin/sh
set -eu

ROOT="$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)"
BIN="${GRAPHULA_LOOKUP_BIN:-$ROOT/target/release/graphula-lookup}"
WASM_PATH="$ROOT/target/wasm32-unknown-unknown/release/graphula_lookup_ffi.wasm"
A_V1="$ROOT/fixtures/tiered-slo-atlas2d.json"
A_V2="$ROOT/fixtures/tiered-slo-v2-atlas2d.json"
R_2D="$ROOT/fixtures/sample-records.jsonl"
S_V1="$ROOT/fixtures/fleet-3d-policy.json"
S_V2="$ROOT/fixtures/fleet-3d-v2-policy.json"
R_3D="$ROOT/fixtures/fleet-3d-records.jsonl"

if [ ! -x "$BIN" ]; then
  echo "FAIL: missing release binary $BIN" >&2
  exit 1
fi

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/glookup_m7.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

# 1. CLI box-query (min/max and center+radius), cond3d-box, cond3d-locate --tag
BQ_MM="$("$BIN" box-query --atlas "$A_V1" --x-min 5 --x-max 15 --y-min 5 --y-max 15 --json)"
BQ_CR="$("$BIN" box-query --atlas "$A_V1" --x 10 --dx 5 --y 10 --dy 5 --json)"
CB_3D="$("$BIN" cond3d-box --spec "$S_V1" --x 85 --dx 5 --y 15 --dy 5 --z 15 --dz 5 --json)"
"$BIN" cond3d-locate --spec "$S_V1" --records "$R_3D" --x 20 --y 20 --z 10 --k 3 --tag "none_such" --json > "$TMP_DIR/tag_miss.json"

# 2. Live serve update_atlas + box_query (2D) and update_spec + cond3d_box (3D)
printf '{"op":"box_query","x_min":"5","x_max":"15","y_min":"5","y_max":"15"}\n{"op":"update_atlas","atlas":"%s"}\n{"op":"stats"}\n' "$A_V2" \
  | "$BIN" serve --atlas "$A_V1" --records "$R_2D" --jsonl > "$TMP_DIR/serve2d.jsonl"
printf '{"op":"cond3d_box","x":"15","dx":"5","y":"15","dy":"5","z":"10","dz":"5"}\n{"op":"update_spec","spec":"%s"}\n{"op":"cond3d_locate","x":"20","y":"20","z":"10","k":3}\n' "$S_V2" \
  | "$BIN" serve --cond3d "$S_V1" --records "$R_3D" --jsonl > "$TMP_DIR/serve3d.jsonl"

python3 -B - "$BQ_MM" "$BQ_CR" "$CB_3D" "$TMP_DIR/tag_miss.json" "$TMP_DIR/serve2d.jsonl" "$TMP_DIR/serve3d.jsonl" <<'PY'
import json, pathlib, sys
bq_mm = json.loads(sys.argv[1])
bq_cr = json.loads(sys.argv[2])
cb_3d = json.loads(sys.argv[3])
tag_miss = json.loads(pathlib.Path(sys.argv[4]).read_text(encoding="utf-8"))
s2 = [json.loads(ln) for ln in pathlib.Path(sys.argv[5]).read_text(encoding="utf-8").splitlines() if ln.strip()]
s3 = [json.loads(ln) for ln in pathlib.Path(sys.argv[6]).read_text(encoding="utf-8").splitlines() if ln.strip()]

assert bq_mm["invariant"] is True and bq_mm["escalate"] is False
assert bq_mm == bq_cr, (bq_mm, bq_cr)
assert cb_3d["invariant"] is False and cb_3d["escalate"] is True
assert len(tag_miss["neighbors"]) == 0
assert s2[0]["invariant"] is True
assert s2[1]["kind"] == "policy_update" and s2[1]["new_graph_id"] == "tiered-slo-policy-v2"
assert s2[2]["graph_id"] == "tiered-slo-policy-v2"
assert s3[0]["invariant"] is True
assert s3[1]["kind"] == "cond3d_policy_update" and s3[1]["records_flipped"] == 5
assert s3[2]["graph_id"] == "fleet-3d-slo-v2" and s3[2]["cliff_violations"] == 0
PY

# 3. WASM export & runtime checks (when wasm32 artifact is built)
WASM_STATUS="skipped"
if command -v node >/dev/null 2>&1 && [ -s "$WASM_PATH" ]; then
  node - "$WASM_PATH" "$A_V1" "$A_V2" "$R_2D" "$S_V1" "$S_V2" "$R_3D" <<'JS'
const fs = require("fs");
const [wasmPath, a1P, a2P, r2P, s1P, s2P, r3P] = process.argv.slice(2);
(async () => {
  const mod = await WebAssembly.compile(fs.readFileSync(wasmPath));
  if (WebAssembly.Module.imports(mod).length !== 0) {
    throw new Error("Expected 0 host imports in wasm32 module");
  }
  const e = (await WebAssembly.instantiate(mod, {})).exports;
  for (const sym of [
    "gl_index_update_atlas_json",
    "gl_index_box_query_json",
    "gl_cond3d_index_update_spec_json",
    "gl_cond3d_index_box_query_json",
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

  const h2 = withBytes(fs.readFileSync(a1P, "utf8"), (ap, al) =>
    withBytes(fs.readFileSync(r2P, "utf8"), (rp, rl) => e.gl_index_new(ap, al, rp, rl) >>> 0));
  if (!h2) throw new Error("gl_index_new failed");
  try {
    const b2 = withBytes("5", (x0p, x0l) => withBytes("15", (x1p, x1l) =>
      withBytes("5", (y0p, y0l) => withBytes("15", (y1p, y1l) =>
        takeJson(e.gl_index_box_query_json(h2, x0p, x0l, x1p, x1l, y0p, y0l, y1p, y1l))))));
    if (!b2.invariant || b2.escalate) throw new Error("unexpected 2D box result");
    const up2 = withBytes(fs.readFileSync(a2P, "utf8"), (ap, al) =>
      takeJson(e.gl_index_update_atlas_json(h2, ap, al)));
    if (up2.kind !== "policy_update") throw new Error("unexpected 2D update result");
  } finally {
    e.gl_index_free(h2);
  }

  const h3 = withBytes(fs.readFileSync(s1P, "utf8"), (sp, sl) =>
    withBytes(fs.readFileSync(r3P, "utf8"), (rp, rl) => e.gl_cond3d_index_new(sp, sl, rp, rl) >>> 0));
  if (!h3) throw new Error("gl_cond3d_index_new failed");
  try {
    const b3 = withBytes("10", (x0p, x0l) => withBytes("20", (x1p, x1l) =>
      withBytes("10", (y0p, y0l) => withBytes("20", (y1p, y1l) =>
        withBytes("5", (z0p, z0l) => withBytes("15", (z1p, z1l) =>
          takeJson(e.gl_cond3d_index_box_query_json(h3, x0p, x0l, x1p, x1l, y0p, y0l, y1p, y1l, z0p, z0l, z1p, z1l))))))));
    if (!b3.invariant || b3.escalate) throw new Error("unexpected 3D box result");
    const up3 = withBytes(fs.readFileSync(s2P, "utf8"), (sp, sl) =>
      takeJson(e.gl_cond3d_index_update_spec_json(h3, sp, sl)));
    if (up3.kind !== "cond3d_policy_update" || up3.records_flipped !== 5) {
      throw new Error("unexpected 3D update result");
    }
  } finally {
    e.gl_cond3d_index_free(h3);
  }
})().catch((err) => { console.error(err); process.exit(1); });
JS
  WASM_STATUS="ok"
fi

# 4. Run M7 benchmark verification (25k records, 500 queries)
BENCH_JSON="$TMP_DIR/m7.json"
python3 -B "$ROOT/scripts/bench_m7.py" --n-records 25000 --n-queries 500 --json-out "$BENCH_JSON" >/dev/null
python3 -B - "$BENCH_JSON" <<'PY'
import json, pathlib, sys
rep = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
assert rep["live_policy_update"]["parity_mismatches"] == 0, rep
assert rep["live_policy_update"]["buckets_reused"] >= 2, rep
assert rep["rare_bucket_knn5"]["cliff_violations"] == 0, rep
assert rep["false_invariance_count"] == 0, rep
assert rep["news_fixture_update_check"]["parity_mismatches"] == 0, rep
PY

echo "[M7] PASS: cli=ok serve=ok wasm=${WASM_STATUS} bench=ok"
