#!/bin/sh
set -eu

ROOT="$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)"
BIN="${GRAPHULA_LOOKUP_BIN:-$ROOT/target/release/graphula-lookup}"
WASM_PATH="$ROOT/target/wasm32-unknown-unknown/release/graphula_lookup_ffi.wasm"
A_V1="$ROOT/fixtures/tiered-slo-atlas2d.json"
S_V1="$ROOT/fixtures/fleet-3d-policy.json"
S_V2="$ROOT/fixtures/fleet-3d-v2-policy.json"

if [ ! -x "$BIN" ]; then
  echo "FAIL: missing release binary $BIN" >&2
  exit 1
fi

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/glookup_m8.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

# 1. Named-axis 2D JSONL via stdin (`--records -`)
printf '{"id":"n1","load_pct":"10","error_rate_bps":"10"}\n{"id":"n2","load_pct":"90","error_rate_bps":"10"}\n' \
  | "$BIN" locate --atlas "$A_V1" --records - --x 12 --y 12 --k 1 --json > "$TMP_DIR/named_loc.json"

# 2. Nested {id, circumstances?, params, uncertainty?} batch-eval over stdin (2D and 3D compare)
cat <<'JSONL' > "$TMP_DIR/rows2.jsonl"
{"id":"pt_ok","circumstances":{"tier":"std"},"params":{"load_pct":"10","error_rate_bps":"10"}}
{"id":"part_exit","params":{"load_pct":null,"error_rate_bps":"80"}}
{"id":"part_unres","params":{"load_pct":"50","error_rate_bps":null}}
{"id":"box_inv","params":{"load_pct":"10","error_rate_bps":"10"},"uncertainty":{"load_pct":"5","error_rate_bps":"5"}}
{"id":"box_cliff","params":{"load_pct":"90","error_rate_bps":"10"},"uncertainty":{"load_pct":"5","error_rate_bps":"5"}}
JSONL

"$BIN" batch-eval --atlas "$A_V1" --input - --json < "$TMP_DIR/rows2.jsonl" > "$TMP_DIR/eval2.json"

cat <<'JSONL' > "$TMP_DIR/rows3.jsonl"
{"id":"p3","params":{"error_rate":"20","latency":"20","queue_depth":"10"}}
{"id":"q_exit","params":{"error_rate":null,"latency":null,"queue_depth":"90"}}
{"id":"b_inv","params":{"error_rate":"15","latency":"15","queue_depth":"10"},"uncertainty":{"error_rate":"5","latency":"5","queue_depth":"5"}}
{"id":"b_cliff","params":{"error_rate":"85","latency":"15","queue_depth":"15"},"uncertainty":{"error_rate":"5","latency":"5","queue_depth":"5"}}
JSONL

"$BIN" batch-eval --spec "$S_V1" --input - --json < "$TMP_DIR/rows3.jsonl" > "$TMP_DIR/eval3.json"
"$BIN" batch-eval --spec "$S_V1" --compare "$S_V2" --drifted-only --input - --json < "$TMP_DIR/rows3.jsonl" > "$TMP_DIR/cmp3.json"

# Fail-closed check: raw float in params must exit non-zero
if printf '{"id":"bad","params":{"load_pct":1.25,"error_rate_bps":"10"}}\n' \
  | "$BIN" batch-eval --atlas "$A_V1" --input - --json >/dev/null 2>&1; then
  echo "FAIL: raw float parameter in batch-eval should fail closed" >&2
  exit 1
fi

python3 -B - "$TMP_DIR/named_loc.json" "$TMP_DIR/eval2.json" "$TMP_DIR/eval3.json" "$TMP_DIR/cmp3.json" <<'PY'
import json, pathlib, sys

loc = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
ev2 = json.loads(pathlib.Path(sys.argv[2]).read_text(encoding="utf-8"))
ev3 = json.loads(pathlib.Path(sys.argv[3]).read_text(encoding="utf-8"))
cm3 = json.loads(pathlib.Path(sys.argv[4]).read_text(encoding="utf-8"))

assert loc["verdict"] == "healthy" and loc["cliff_violations"] == 0, loc
assert loc["neighbors"][0]["id"] == "n1", loc

assert ev2["kind"] == "batch_eval" and ev2["n_rows"] == 5, ev2
by_id = {it["id"]: it for it in ev2["items"]}
assert by_id["pt_ok"]["mode"] == "point" and by_id["pt_ok"]["status"] == "determined", by_id
assert by_id["part_exit"]["early_exit"] is True and by_id["part_exit"]["verdict"] == "shed", by_id
assert by_id["part_unres"]["status"] == "unresolved" and by_id["part_unres"]["escalate"] is True, by_id
assert by_id["box_inv"]["invariant"] is True and by_id["box_inv"]["escalate"] is False, by_id
assert by_id["box_cliff"]["escalate"] is True and by_id["box_cliff"]["box_entropy_bits"] > 0.0, by_id

assert ev3["kind"] == "batch_eval" and ev3["n_rows"] == 4, ev3
by_id3 = {it["id"]: it for it in ev3["items"]}
assert by_id3["p3"]["mode"] == "point" and by_id3["p3"]["status"] == "determined", by_id3
assert by_id3["p3"]["invariant"] is True and by_id3["p3"]["escalate"] is False, by_id3

assert cm3["kind"] == "batch_eval_compare" and cm3["n_rows"] == 4, cm3
assert len(cm3["items"]) == cm3["drifted_count"], cm3
PY

# 3. WASM export & runtime checks
WASM_STATUS="skipped"
if command -v node >/dev/null 2>&1 && [ -s "$WASM_PATH" ]; then
  node - "$WASM_PATH" "$A_V1" "$S_V1" "$S_V2" "$TMP_DIR/rows2.jsonl" "$TMP_DIR/rows3.jsonl" <<'JS'
const fs = require("fs");
const [wasmPath, a1P, s1P, s2P, r2P, r3P] = process.argv.slice(2);
(async () => {
  const mod = await WebAssembly.compile(fs.readFileSync(wasmPath));
  if (WebAssembly.Module.imports(mod).length !== 0) {
    throw new Error("Expected 0 host imports in wasm32 module");
  }
  const e = (await WebAssembly.instantiate(mod, {})).exports;
  for (const sym of ["gl_atlas_batch_eval_json", "gl_cond3d_batch_eval_json"]) {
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

  const ev2 = withBytes(fs.readFileSync(a1P, "utf8"), (ap, al) =>
    withBytes(fs.readFileSync(r2P, "utf8"), (rp, rl) =>
      takeJson(e.gl_atlas_batch_eval_json(ap, al, 0, 0, rp, rl, 0))));
  if (ev2.kind !== "batch_eval" || ev2.early_exit_count !== 1) {
    throw new Error("unexpected 2D wasm batch_eval result");
  }

  const cm3 = withBytes(fs.readFileSync(s1P, "utf8"), (sp, sl) =>
    withBytes(fs.readFileSync(s2P, "utf8"), (cp, cl) =>
      withBytes(fs.readFileSync(r3P, "utf8"), (rp, rl) =>
        takeJson(e.gl_cond3d_batch_eval_json(sp, sl, cp, cl, rp, rl, 1)))));
  if (cm3.kind !== "batch_eval_compare" || cm3.items.length !== cm3.drifted_count) {
    throw new Error("unexpected 3D wasm batch_eval compare result");
  }
})().catch((err) => { console.error(err); process.exit(1); });
JS
  WASM_STATUS="ok"
fi

echo "[M8] PASS: cli=ok stdin=ok wasm=${WASM_STATUS}"
