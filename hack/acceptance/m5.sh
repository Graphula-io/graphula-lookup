#!/bin/sh
set -eu

ROOT="$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)"
BIN="${GRAPHULA_LOOKUP_BIN:-$ROOT/target/release/graphula-lookup}"
NEWS_V1="$ROOT/fixtures/news-triage-3d-v1.json"
NEWS_V2="$ROOT/fixtures/news-triage-3d-v2.json"
NEWS_RECS="$ROOT/fixtures/news-triage-3d-records.jsonl"
RULES_CSV="$ROOT/fixtures/tiered-slo-rules.csv"
RECS_2D="$ROOT/fixtures/sample-records.jsonl"
WASM_PATH="$ROOT/target/wasm32-unknown-unknown/release/graphula_lookup_ffi.wasm"

if [ ! -x "$BIN" ]; then
  echo "FAIL: missing release binary $BIN" >&2
  exit 1
fi

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/glookup_m5.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

# 1. Verify news/archive conditional 3D triage fixtures
SLICE_JSON="$("$BIN" cond3d-slice --spec "$NEWS_V1" --z 12 --json)"
PART1_JSON="$("$BIN" cond3d-partial --spec "$NEWS_V1" --x 15 --json)"
PART2_JSON="$("$BIN" cond3d-partial --spec "$NEWS_V1" --x 70 --z 64 --json)"
DIFF_JSON="$("$BIN" cond3d-diff --old-spec "$NEWS_V1" --new-spec "$NEWS_V2" --records "$NEWS_RECS" --eps 5 --json)"
CF_JSON="$("$BIN" cond3d-counterfactual --spec "$NEWS_V1" --records "$NEWS_RECS" --x 60 --y 40 --z 12 --target auto_publish --k 5 --json)"

NEWS_FLIPS="$(python3 -B - "$SLICE_JSON" "$PART1_JSON" "$PART2_JSON" "$DIFF_JSON" "$CF_JSON" <<'PY'
import json, sys
sl, p1, p2, df, cf = [json.loads(s) for s in sys.argv[1:]]
assert sl["kind"] == "cond3d_slice" and len(sl["critical_z"]) >= 3, sl
assert p1["early_exit"] is True and p1["verdict"] == "suppress", p1
assert p2["early_exit"] is True and p2["verdict"] == "archive_only", p2
assert df["kind"] == "cond3d_diff" and df["flipped_count"] > 0, df
assert cf["certified_target_regime"] is True and cf["target_verdict"] == "auto_publish", cf
print(df["flipped_count"])
PY
)"

# 2. Verify showcase builder produces offline zero-URL site & standalone bundle
NODE_STATUS="skipped"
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
for marker in ("window.__GRAPHULA_WASM_B64__", 'id="scenario-bar"', 'id="engine-summary"'):
    assert marker in html, f"missing showcase marker: {marker}"
stripped = html.replace("http://www.w3.org/2000/svg", "")
assert "http://" not in stripped and "https://" not in stripped, "external URL found in standalone showcase"
print(len(html.encode("utf-8")))
PY
)"
else
  STANDALONE_BYTES="0"
fi

# 3. Verify showcase JS syntax & WASM e2e calls when Node is available
if command -v node >/dev/null 2>&1; then
  node --check "$ROOT/showcase/app.js"
  if [ -s "$WASM_PATH" ]; then
    node - "$WASM_PATH" "$NEWS_V1" "$NEWS_V2" "$NEWS_RECS" "$RULES_CSV" "$RECS_2D" <<'JS'
const fs = require("fs");
const [wasmPath, v1Path, v2Path, recs3dPath, csvPath, recs2dPath] = process.argv.slice(2);
(async () => {
  const wasmBytes = fs.readFileSync(wasmPath);
  const mod = await WebAssembly.compile(wasmBytes);
  if (WebAssembly.Module.imports(mod).length !== 0) {
    throw new Error("Expected zero host imports in wasm32 module");
  }
  const e = (await WebAssembly.instantiate(mod, {})).exports;
  const enc = new TextEncoder();
  const dec = new TextDecoder("utf-8");
  const withBytes = (s, fn) => {
    const b = enc.encode(s);
    if (!b.length) return fn(0, 0);
    const p = e.gl_alloc(b.length);
    if (!p) throw new Error("gl_alloc failed");
    new Uint8Array(e.memory.buffer, p, b.length).set(b);
    try { return fn(p, b.length); } finally { e.gl_dealloc(p, b.length); }
  };
  const takeJson = (p) => {
    if (!p) {
      const elen = e.gl_last_error_len();
      const eptr = e.gl_last_error_ptr();
      throw new Error(elen ? dec.decode(new Uint8Array(e.memory.buffer, eptr, elen)) : "wasm error");
    }
    try {
      const n = e.gl_cstr_len(p);
      return JSON.parse(dec.decode(new Uint8Array(e.memory.buffer, p, n)));
    } finally { e.gl_string_free(p); }
  };

  const v1 = fs.readFileSync(v1Path, "utf8");
  const v2 = fs.readFileSync(v2Path, "utf8");
  const r3 = fs.readFileSync(recs3dPath, "utf8");
  const csv = fs.readFileSync(csvPath, "utf8");
  const r2 = fs.readFileSync(recs2dPath, "utf8");

  const sl = withBytes(v1, (sp, slen) => withBytes("12", (vp, vlen) => takeJson(e.gl_cond3d_slice_json(sp, slen, 2, vp, vlen))));
  const loc = withBytes(v1, (sp, slen) => withBytes(r3, (rp, rlen) => withBytes("60", (xp, xlen) => withBytes("40", (yp, ylen) => withBytes("12", (zp, zlen) => takeJson(e.gl_cond3d_locate_json(sp, slen, rp, rlen, xp, xlen, yp, ylen, zp, zlen, 5)))))));
  const part = withBytes(v1, (sp, slen) => withBytes("15", (xp, xlen) => takeJson(e.gl_cond3d_partial_json(sp, slen, xp, xlen, 0, 0, 0, 0))));
  const diff = withBytes(v1, (op, olen) => withBytes(v2, (np, nlen) => withBytes(r3, (rp, rlen) => withBytes("5", (ep, elen) => takeJson(e.gl_cond3d_diff_json(op, olen, np, nlen, rp, rlen, ep, elen, 15))))));
  const cf = withBytes(v1, (sp, slen) => withBytes(r3, (rp, rlen) => withBytes("60", (xp, xlen) => withBytes("40", (yp, ylen) => withBytes("12", (zp, zlen) => withBytes("auto_publish", (tp, tlen) => takeJson(e.gl_cond3d_counterfactual_json(sp, slen, rp, rlen, xp, xlen, yp, ylen, zp, zlen, tp, tlen, 5))))))));

  if (sl.critical_z.length < 3 || loc.cliff_violations !== 0 || !part.early_exit || diff.flipped_count <= 0 || !cf.certified_target_regime) {
    throw new Error("unexpected news3d wasm showcase result");
  }

  const atlas = withBytes(csv, (cp, clen) => takeJson(e.gl_compile_rules_json(cp, clen)));
  const h = withBytes(JSON.stringify(atlas), (ap, alen) => withBytes(r2, (rp, rlen) => e.gl_index_new(ap, alen, rp, rlen)));
  if (!h) throw new Error("gl_index_new failed in showcase gate");
  const cb = withBytes("6", (ep, elen) => takeJson(e.gl_index_cliff_band_json(h, ep, elen, 10)));
  e.gl_index_free(h);
  if (cb.total_hits <= 0) throw new Error("expected positive 2D cliff-band hits");

  let failedClosed = false;
  try {
    withBytes(csv + "\nbad,shed,load_pct * error_rate_bps >= 10\n", (cp, clen) => takeJson(e.gl_compile_rules_json(cp, clen)));
  } catch (_) {
    failedClosed = true;
  }
  if (!failedClosed) throw new Error("non-linear rule did not fail closed");
})().catch((err) => {
  console.error(err);
  process.exit(1);
});
JS
    NODE_STATUS="ok"
  fi
fi

echo "[M5] PASS: news_flips=${NEWS_FLIPS} standalone_html=${STANDALONE_BYTES}B node_wasm=${NODE_STATUS}"
