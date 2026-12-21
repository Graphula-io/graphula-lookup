#!/bin/sh
set -eu

ROOT="$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)"
BIN="${GRAPHULA_LOOKUP_BIN:-$ROOT/target/release/graphula-lookup}"
WASM_PATH="$ROOT/target/wasm32-unknown-unknown/release/graphula_lookup_ffi.wasm"
NEWS_V1="$ROOT/fixtures/news-triage-3d-v1.json"
NEWS_V2="$ROOT/fixtures/news-triage-3d-v2.json"
NEWS_RECS="$ROOT/fixtures/news-triage-3d-records.jsonl"
A_V1="$ROOT/fixtures/tiered-slo-atlas2d.json"
A_V2="$ROOT/fixtures/tiered-slo-v2-atlas2d.json"
RECS_2D="$ROOT/fixtures/sample-records.jsonl"

if [ ! -x "$BIN" ]; then
  echo "FAIL: missing release binary $BIN" >&2
  exit 1
fi

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/glookup_m9.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

# 1. Rebuild showcase and verify M9 markers + offline zero-URL guarantee
STANDALONE_BYTES="0"
WASM_STATUS="skipped"
if [ -s "$WASM_PATH" ]; then
  python3 -B "$ROOT/scripts/build_showcase.py" \
    --wasm "$WASM_PATH" \
    --out-dir "$TMP_DIR/site" \
    --standalone "$TMP_DIR/showcase.html" >/dev/null

  STANDALONE_BYTES="$(python3 -B - "$TMP_DIR/site" "$TMP_DIR/showcase.html" <<'PY'
import pathlib, sys
site_dir = pathlib.Path(sys.argv[1])
st_path = pathlib.Path(sys.argv[2])
for rel in ("index.html", "style.css", "app.js", "graphula_lookup_ffi.wasm"):
    assert (site_dir / rel).is_file(), f"missing showcase output: {rel}"
html = st_path.read_text(encoding="utf-8")
for marker in (
    "window.__GRAPHULA_WASM_B64__",
    'data-mode="llm_batch"',
    'id="box-dx"',
    'id="live-thresh-slider"',
    'id="llm-batch-table"',
    'id="llm-cal-preset"',
):
    assert marker in html, f"missing M9 showcase marker: {marker}"
stripped = html.replace("http://www.w3.org/2000/svg", "")
assert "http://" not in stripped and "https://" not in stripped, "external URL found in standalone showcase"
print(len(html.encode("utf-8")))
PY
)"

  if command -v node >/dev/null 2>&1; then
    node --check "$ROOT/showcase/app.js"
    node - "$WASM_PATH" "$A_V1" "$A_V2" "$RECS_2D" "$NEWS_V1" "$NEWS_V2" "$NEWS_RECS" <<'JS'
const fs = require("fs");
const [wasmPath, a1P, a2P, r2P, n1P, n2P, nrP] = process.argv.slice(2);
(async () => {
  const mod = await WebAssembly.compile(fs.readFileSync(wasmPath));
  if (WebAssembly.Module.imports(mod).length !== 0) {
    throw new Error("Expected 0 host imports in wasm32 module");
  }
  const e = (await WebAssembly.instantiate(mod, {})).exports;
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

  const a1 = fs.readFileSync(a1P, "utf8");
  const a2 = fs.readFileSync(a2P, "utf8");
  const r2 = fs.readFileSync(r2P, "utf8");
  const n1 = fs.readFileSync(n1P, "utf8");
  const n2 = fs.readFileSync(n2P, "utf8");
  const nr = fs.readFileSync(nrP, "utf8");

  // 2D box-query + live update_atlas
  const h2 = withBytes(a1, (ap, al) => withBytes(r2, (rp, rl) => e.gl_index_new(ap, al, rp, rl) >>> 0));
  if (!h2) throw new Error("gl_index_new failed");
  const b2 = withBytes("5", (x0p, x0l) => withBytes("15", (x1p, x1l) =>
    withBytes("5", (y0p, y0l) => withBytes("15", (y1p, y1l) =>
      takeJson(e.gl_index_box_query_json(h2, x0p, x0l, x1p, x1l, y0p, y0l, y1p, y1l))))));
  if (!b2.invariant || b2.verdict !== "healthy") throw new Error("unexpected 2D box query result");
  const u2 = withBytes(a2, (ap, al) => takeJson(e.gl_index_update_atlas_json(h2, ap, al)));
  if (u2.kind !== "policy_update") throw new Error("unexpected 2D update_atlas result");
  e.gl_index_free(h2);

  // 3D box-query + live update_spec
  const h3 = withBytes(n1, (sp, sl) => withBytes(nr, (rp, rl) => e.gl_cond3d_index_new(sp, sl, rp, rl) >>> 0));
  if (!h3) throw new Error("gl_cond3d_index_new failed");
  const b3 = withBytes("84", (x0p, x0l) => withBytes("92", (x1p, x1l) =>
    withBytes("68", (y0p, y0l) => withBytes("76", (y1p, y1l) =>
      withBytes("4", (z0p, z0l) => withBytes("8", (z1p, z1l) =>
        takeJson(e.gl_cond3d_index_box_query_json(h3, x0p, x0l, x1p, x1l, y0p, y0l, y1p, y1l, z0p, z0l, z1p, z1l))))))));
  if (!b3.invariant || b3.verdict !== "auto_publish") throw new Error("unexpected 3D box query result");
  const u3 = withBytes(n2, (sp, sl) => takeJson(e.gl_cond3d_index_update_spec_json(h3, sp, sl)));
  if (u3.kind !== "cond3d_policy_update") throw new Error("unexpected 3D update_spec result");
  e.gl_cond3d_index_free(h3);

  // 2D & 3D batch-eval
  const rows2 = '{"id":"r1","params":{"load_pct":null,"error_rate_bps":"80"}}\n';
  const ev2 = withBytes(a1, (ap, al) => withBytes(rows2, (rp, rl) =>
    takeJson(e.gl_atlas_batch_eval_json(ap, al, 0, 0, rp, rl, 0))));
  if (ev2.kind !== "batch_eval" || ev2.early_exit_count !== 1) throw new Error("unexpected 2D batch_eval");

  const rows3 = '{"id":"w1","params":{"source_trust":"14","velocity":null,"age_hours":null}}\n' +
                '{"id":"w2","params":{"source_trust":"62","velocity":"58","age_hours":"6"},"uncertainty":{"source_trust":"4","velocity":"4","age_hours":"2"}}\n';
  const ev3 = withBytes(n1, (sp, sl) => withBytes(n2, (cp, cl) => withBytes(rows3, (rp, rl) =>
    takeJson(e.gl_cond3d_batch_eval_json(sp, sl, cp, cl, rp, rl, 0)))));
  if (ev3.kind !== "batch_eval_compare" || ev3.n_rows !== 2) throw new Error("unexpected 3D batch_eval compare");
})().catch((err) => { console.error(err); process.exit(1); });
JS
    WASM_STATUS="ok"
  fi
fi

# 2. Run clean-room conformal LLM escalation demo and check soundness invariants
DEMO_JSON="$(python3 -B "$ROOT/scripts/demo_llm_escalation.py" \
  --bin "$BIN" --n-items 150 --n-cal 100 --alpha 0.10 --json)"

SKIP_PCT="$(python3 -B - "$DEMO_JSON" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
assert d["schema"] == "graphula-lookup.llm-escalation-demo/v1", d
assert d["box_false_invariance_within_box"] == 0, d
assert d["partial_false_certainty"] == 0, d
assert d["llm_skip_rate"] > 0.30, d
assert d["llm_escalate_rate"] > 0.0, d
assert d["gate_error_rate"] < d["naive_error_rate"], d
print(f"{d['llm_skip_rate'] * 100:.1f}")
PY
)"

echo "[M9] PASS: standalone_html=${STANDALONE_BYTES}B llm_skip=${SKIP_PCT}% false_invariance=0 wasm=${WASM_STATUS}"
