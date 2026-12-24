#!/bin/sh
set -eu

ROOT="$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)"
BIN="${GRAPHULA_LOOKUP_BIN:-$ROOT/target/release/graphula-lookup}"
WASM_PATH="$ROOT/target/wasm32-unknown-unknown/release/graphula_lookup_ffi.wasm"
OB_ATLAS="$ROOT/fixtures/oblique-risk-atlas2d.json"
NEWS_V1="$ROOT/fixtures/news-triage-3d-v1.json"
NEWS_TIERS="$ROOT/fixtures/news-triage-3d-tiers.json"
NEWS_SCHEMA="$ROOT/fixtures/news-triage-extract-schema.json"

if [ ! -x "$BIN" ]; then
  echo "FAIL: missing release binary $BIN" >&2
  exit 1
fi

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/glookup_m10.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

# 1. Fail-closed CLI check on non-convex polygon & invalid rational alpha,
#    plus regression checks for exact 3D point extract and rational calibrate --alpha
if printf '[["0","0"],["10","0"],["5","3"],["10","10"],["0","10"]]\n' \
  | "$BIN" convex-query --atlas "$OB_ATLAS" --polygon-file - --json >/dev/null 2>&1; then
  echo "FAIL: non-convex polygon must fail closed" >&2
  exit 1
fi

printf '{"id":"a","actual":{"signal_a":"2","signal_b":"-2"},"predicted":{"signal_a":"0","signal_b":"0"}}\n{"id":"b","actual":{"signal_a":"-2","signal_b":"2"},"predicted":{"signal_a":"0","signal_b":"0"}}\n' > "$TMP_DIR/cal_pairs.jsonl"
CAL_DEC="$("$BIN" calibrate --dim 2 --axis-x signal_a --axis-y signal_b --shape box --alpha 0.1 --input "$TMP_DIR/cal_pairs.jsonl" --json)"
CAL_RAT="$("$BIN" calibrate --dim 2 --axis-x signal_a --axis-y signal_b --shape box --alpha 1/10 --input "$TMP_DIR/cal_pairs.jsonl" --json)"
if [ "$CAL_DEC" != "$CAL_RAT" ]; then
  echo "FAIL: calibrate --alpha 1/10 did not match --alpha 0.1" >&2
  exit 1
fi
if "$BIN" calibrate --dim 2 --axis-x signal_a --axis-y signal_b --shape box --alpha 1/0 --input "$TMP_DIR/cal_pairs.jsonl" --json >/dev/null 2>&1; then
  echo "FAIL: calibrate --alpha 1/0 must fail closed" >&2
  exit 1
fi

printf 'trust: 86 pts, velocity: 74 %%, age: 5 hours\n' \
  | "$BIN" extract --schema "$NEWS_SCHEMA" --spec "$NEWS_V1" --input - --json > "$TMP_DIR/ext_pt.json"
python3 -B - "$TMP_DIR/ext_pt.json" <<'PY'
import json, pathlib, sys
d = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
ev = d["eval"]
assert ev["determined_count"] == 1 and ev["escalated_count"] == 0, ev
it = ev["items"][0]
assert it["mode"] == "point" and it["status"] == "determined", it
assert it["invariant"] is True and it["escalate"] is False and it["verdict"] == "auto_publish", it
PY

# 2. Rebuild showcase and confirm fake NL bar is gone & M10 controls present
WASM_STATUS="skipped"
if [ -s "$WASM_PATH" ]; then
  python3 -B "$ROOT/scripts/build_showcase.py" \
    --wasm "$WASM_PATH" \
    --out-dir "$TMP_DIR/site" \
    --standalone "$TMP_DIR/showcase.html" >/dev/null

  python3 -B - "$TMP_DIR/showcase.html" <<'PY'
import pathlib, sys
html = pathlib.Path(sys.argv[1]).read_text(encoding="utf-8")
for forbidden in ('id="ask-input"', 'id="ask-form"', 'id="answer-card"'):
    assert forbidden not in html, f"removed NL bar marker still present: {forbidden}"
for marker in (
    "window.__GRAPHULA_WASM_B64__",
    'id="scenario-bar"',
    'id="engine-summary"',
    'id="convex-shape-select"',
    'id="tier-panel"',
    'id="extract-panel"',
):
    assert marker in html, f"missing M10 showcase marker: {marker}"
stripped = html.replace("http://www.w3.org/2000/svg", "")
assert "http://" not in stripped and "https://" not in stripped, "external URL found in standalone showcase"
PY

  if command -v node >/dev/null 2>&1; then
    node --check "$ROOT/showcase/app.js"
    node - "$WASM_PATH" "$OB_ATLAS" "$NEWS_V1" "$NEWS_TIERS" "$NEWS_SCHEMA" <<'JS'
const fs = require("fs");
const [wasmPath, obP, n1P, tP, sP] = process.argv.slice(2);
(async () => {
  const mod = await WebAssembly.compile(fs.readFileSync(wasmPath));
  if (WebAssembly.Module.imports(mod).length !== 0) {
    throw new Error("Expected 0 host imports in wasm32 module");
  }
  const e = (await WebAssembly.instantiate(mod, {})).exports;
  for (const sym of [
    "gl_index_convex_query_json",
    "gl_calibrate_2d_json",
    "gl_cond3d_tier_eval_json",
    "gl_extract_facets_json",
  ]) {
    if (typeof e[sym] !== "function") throw new Error(`Missing WASM export: ${sym}`);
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

  const ob = fs.readFileSync(obP, "utf8");
  const n1 = fs.readFileSync(n1P, "utf8");
  const tiers = fs.readFileSync(tP, "utf8");
  const schema = fs.readFileSync(sP, "utf8");

  const h = withBytes(ob, (ap, al) => e.gl_index_new(ap, al, 0, 0) >>> 0);
  const poly = '[["40","15"],["44","19"],["20","41"],["16","37"]]';
  const cq = withBytes(poly, (pp, pl) => takeJson(e.gl_index_convex_query_json(h, pp, pl)));
  e.gl_index_free(h);
  if (!cq.invariant || cq.verdict !== "clear") throw new Error("unexpected convex_query result");

  let pairs = "";
  for (let i = 0; i < 24; i++) {
    const t = (i % 12) - 6;
    const n = (i % 3) - 1;
    pairs += JSON.stringify({ id: `c${i}`, actual: { signal_a: String(t * 2), signal_b: String(-t * 2 + n) }, predicted: { signal_a: "0", signal_b: "0" } }) + "\n";
  }
  const cal = withBytes(pairs, (pp, pl) => withBytes("signal_a", (axp, axl) =>
    withBytes("signal_b", (ayp, ayl) => withBytes("0.10", (ap, al) =>
      takeJson(e.gl_calibrate_2d_json(pp, pl, axp, axl, ayp, ayl, ap, al, 2))))));
  if (cal.kind !== "calibrate_2d" || cal.shape !== "hull") throw new Error("unexpected calibrate_2d result");
  const calRat = withBytes(pairs, (pp, pl) => withBytes("signal_a", (axp, axl) =>
    withBytes("signal_b", (ayp, ayl) => withBytes("1/10", (ap, al) =>
      takeJson(e.gl_calibrate_2d_json(pp, pl, axp, axl, ayp, ayl, ap, al, 2))))));
  if (JSON.stringify(calRat) !== JSON.stringify(cal)) throw new Error("rational alpha 1/10 mismatch in WASM calibrate");

  const trows = '{"id":"t1","tiers":{"source_trust":"untrusted","velocity":null,"age_hours":null}}\n';
  const te = withBytes(n1, (sp, sl) => withBytes(tiers, (tp, tl) =>
    withBytes(trows, (rp, rl) => takeJson(e.gl_cond3d_tier_eval_json(sp, sl, tp, tl, rp, rl)))));
  if (te.coarse_early_exit_count !== 1) throw new Error("unexpected tier_eval result");

  const doc = "trust: 75 pts, velocity: n/a, age: 12h\n";
  const ex = withBytes(schema, (sp, sl) => withBytes(doc, (tp, tl) =>
    withBytes("w1", (ip, il) => takeJson(e.gl_extract_facets_json(sp, sl, tp, tl, ip, il)))));
  if (ex.extracted_count !== 2 || ex.missing_count !== 1) throw new Error("unexpected extract_facets result");

  const exPt = withBytes(schema, (sp, sl) => withBytes("trust: 86 pts, velocity: 74 %, age: 5 hours\n", (tp, tl) =>
    withBytes("w2", (ip, il) => takeJson(e.gl_extract_facets_json(sp, sl, tp, tl, ip, il)))));
  const ptRow = JSON.stringify(exPt.feature_row) + "\n";
  const ptEv = withBytes(n1, (sp, sl) => withBytes(ptRow, (rp, rl) =>
    takeJson(e.gl_cond3d_batch_eval_json(sp, sl, 0, 0, rp, rl, 0))));
  const ptItem = ptEv.items[0];
  if (ptItem.status !== "determined" || !ptItem.invariant || ptItem.escalate || ptItem.verdict !== "auto_publish") {
    throw new Error("unexpected 3D exact point eval in WASM: " + JSON.stringify(ptItem));
  }
})().catch((err) => { console.error(err); process.exit(1); });
JS
    WASM_STATUS="ok"
  fi
fi

# 3. Run M10 benchmark and assert hull beats box with 0 false invariance
BENCH_JSON="$(python3 -B "$ROOT/scripts/bench_m10.py" --bin "$BIN" --json)"
SUMMARY="$(python3 -B - "$BENCH_JSON" <<'PY'
import json, sys
b = json.loads(sys.argv[1])
assert b["schema"] == "graphula-lookup.m10-bench/v1", b
assert b["hull_area"] < b["box_area"], b
assert b["hull_skip_rate"] > b["box_skip_rate"], b
assert b["hull_false_invariance"] == 0, b
assert b["box_false_invariance"] == 0, b
assert b["tier_false_certainty"] == 0, b
assert b["extract_quote_verified"] is True, b
print(
    f"hull_area_ratio={b['hull_area_ratio']:.4f} "
    f"hull_skip={b['hull_skip_rate'] * 100:.1f}% "
    f"box_skip={b['box_skip_rate'] * 100:.1f}%"
)
PY
)"

echo "[M10] PASS: ${SUMMARY} false_invariance=0 wasm=${WASM_STATUS}"
