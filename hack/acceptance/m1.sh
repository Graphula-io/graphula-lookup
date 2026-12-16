#!/bin/sh
set -eu

ROOT="$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)"
BIN="${GRAPHULA_LOOKUP_BIN:-$ROOT/target/release/graphula-lookup}"
ATLAS="$ROOT/fixtures/tiered-slo-atlas2d.json"
RECORDS="$ROOT/fixtures/sample-records.jsonl"

CARGO_BIN="${CARGO_BIN:-$(command -v cargo || true)}"
if [ -z "$CARGO_BIN" ] && [ -x "$HOME/.cargo/bin/cargo" ]; then
  CARGO_BIN="$HOME/.cargo/bin/cargo"
fi
if [ -z "$CARGO_BIN" ]; then
  echo "FAIL: cargo not found" >&2
  exit 1
fi
PATH="$(dirname "$CARGO_BIN"):$PATH"
export PATH

if [ ! -x "$BIN" ]; then
  echo "FAIL: missing release CLI binary $BIN" >&2
  exit 1
fi

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/glookup_m1.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

# 1. Build native shared/static FFI library and pure wasm32-unknown-unknown module
"$CARGO_BIN" build --release -p graphula-lookup-ffi >/dev/null
"$CARGO_BIN" build --release --target wasm32-unknown-unknown -p graphula-lookup-ffi >/dev/null

WASM_PATH="$ROOT/target/wasm32-unknown-unknown/release/graphula_lookup_ffi.wasm"
if [ ! -s "$WASM_PATH" ]; then
  echo "FAIL: missing wasm32 binary $WASM_PATH" >&2
  exit 1
fi
WASM_SIZE="$(wc -c < "$WASM_PATH" | tr -d ' ')"

# Check WASM magic header (\0asm = 00 61 73 6d)
python3 -B - "$WASM_PATH" <<'PY'
import pathlib, sys
hdr = pathlib.Path(sys.argv[1]).read_bytes()[:4]
assert hdr == b"\x00asm", f"invalid wasm magic header: {hdr!r}"
PY

# 2. Compile and execute C99 consumer against graphula_lookup.h
if [ -f "$ROOT/target/release/libgraphula_lookup_ffi.dylib" ]; then
  FFI_LIB="$ROOT/target/release/libgraphula_lookup_ffi.dylib"
elif [ -f "$ROOT/target/release/libgraphula_lookup_ffi.so" ]; then
  FFI_LIB="$ROOT/target/release/libgraphula_lookup_ffi.so"
else
  echo "FAIL: missing release FFI shared library under $ROOT/target/release" >&2
  exit 1
fi

CC_BIN="${CC:-cc}"
cat > "$TMP_DIR/smoke.c" <<'EOF'
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "graphula_lookup.h"

static uint8_t *read_all(const char *path, size_t *out_len) {
    FILE *f = fopen(path, "rb");
    assert(f != NULL);
    assert(fseek(f, 0, SEEK_END) == 0);
    long sz = ftell(f);
    assert(sz >= 0);
    rewind(f);
    uint8_t *buf = (uint8_t *)malloc((size_t)(sz > 0 ? sz : 1));
    assert(buf != NULL);
    if (sz > 0) {
        size_t n = fread(buf, 1, (size_t)sz, f);
        assert(n == (size_t)sz);
    }
    fclose(f);
    *out_len = (size_t)sz;
    return buf;
}

int main(int argc, char **argv) {
    assert(argc == 3);
    size_t alen = 0, rlen = 0;
    uint8_t *atlas = read_all(argv[1], &alen);
    uint8_t *recs = read_all(argv[2], &rlen);

    GlIndex *idx = gl_index_new(atlas, alen, recs, rlen);
    assert(idx != NULL);
    assert(gl_last_error_len() == 0);

    assert(gl_index_locate_regime_rat(idx, 52, 1, 174, 7) == 3);
    assert(gl_index_locate_regime_rat(idx, 150, 1, 10, 1) == -1);
    assert(gl_index_locate_regime_rat(idx, 10, 0, 10, 1) == -2);
    assert(gl_last_error_len() > 0);
    assert(strstr(gl_last_error_ptr(), "denominator") != NULL);

    GlRawNeighbor out[5];
    int32_t rid = -99;
    int32_t cnt = gl_index_locate_knn_raw_rat(idx, 10, 1, 10, 1, 5, out, 5, &rid);
    assert(rid == 0);
    assert(cnt >= 1);

    int64_t xn[3] = {10, 95, 150};
    int64_t xd[3] = {1, 1, 1};
    int64_t yn[3] = {10, 10, 50};
    int64_t yd[3] = {1, 1, 1};
    int32_t brids[3] = {0, 0, 0};
    uint32_t bcnts[3] = {0, 0, 0};
    GlRawNeighbor bnbrs[9];
    assert(gl_index_batch_locate_knn_raw_rat(idx, xn, xd, yn, yd, 3, 3, brids, bcnts, bnbrs) == 0);
    assert(brids[0] == 0 && brids[1] == 5 && brids[2] == -1);
    assert(bcnts[2] == 0);

    char *loc = gl_index_locate_json(idx, (const uint8_t *)"10", 2, (const uint8_t *)"10", 2, 3, NULL, 0);
    assert(loc != NULL && strstr(loc, "\"verdict\":\"healthy\"") != NULL);
    gl_string_free(loc);

    char *part = gl_index_partial_json(idx, 1, (const uint8_t *)"80", 2);
    assert(part != NULL && strstr(part, "\"early_exit\":true") != NULL);
    gl_string_free(part);

    char *cb = gl_index_cliff_band_json(idx, (const uint8_t *)"5", 1, 10);
    assert(cb != NULL && strstr(cb, "\"kind\":\"cliff_band\"") != NULL);
    gl_string_free(cb);

    char *cf = gl_index_counterfactual_json(idx, (const uint8_t *)"5", 1, (const uint8_t *)"5", 1, (const uint8_t *)"shed", 4, 3);
    assert(cf != NULL && strstr(cf, "\"certified_target_regime\":true") != NULL);
    gl_string_free(cf);

    char *st = gl_index_stats_json(idx);
    assert(st != NULL && strstr(st, "\"n_regimes\":6") != NULL);
    gl_string_free(st);

    gl_index_free(idx);
    free(atlas);
    free(recs);
    return 0;
}
EOF

"$CC_BIN" -std=c99 -Wall -Wextra -Werror \
  -I"$ROOT/crates/graphula-lookup-ffi/include" \
  "$TMP_DIR/smoke.c" \
  -L"$ROOT/target/release" -lgraphula_lookup_ffi -Wl,-rpath,"$ROOT/target/release" \
  -o "$TMP_DIR/smoke"
"$TMP_DIR/smoke" "$ATLAS" "$RECORDS"

# 3. Verify Python ctypes binding parity
GRAPHULA_LOOKUP_BIN="$BIN" \
GRAPHULA_LOOKUP_FFI_LIB="$FFI_LIB" \
PYTHONPATH="$ROOT/bindings/python" \
python3 -B - "$ATLAS" "$RECORDS" <<'PY'
import sys
from graphula_lookup import GraphulaLookupClient, NativeRegimeIndex

atlas, recs = sys.argv[1], sys.argv[2]
cli = GraphulaLookupClient()
with NativeRegimeIndex.from_files(atlas, recs) as nat:
    assert nat.locate("10", "10", k=5) == cli.locate(atlas, "10", "10", records=recs, k=5)
    assert nat.partial("y", "80") == cli.partial(atlas, "y", "80", records=recs)
    assert nat.cliff_band("5", limit=10) == cli.cliff_band(atlas, recs, "5", limit=10)
    assert nat.counterfactual("5", "5", "shed", k=3) == cli.counterfactual(atlas, "5", "5", "shed", records=recs, k=3)
    assert nat.stats() == cli.stats(atlas, records=recs)
    rids, cnts, _ = nat.batch_locate_knn_raw_rat([10, 95, 150], [1, 1, 1], [10, 10, 50], [1, 1, 1], k=2)
    assert list(rids) == [0, 5, -1] and cnts[2] == 0
PY

# 4. Verify pure wasm32 execution in Node when available
NODE_WASM_STATUS="skipped"
if command -v node >/dev/null 2>&1; then
  node - "$WASM_PATH" "$ATLAS" "$RECORDS" <<'JS'
const fs = require("fs");
const [wasmPath, atlasPath, recPath] = process.argv.slice(2);
const wasmBytes = fs.readFileSync(wasmPath);
const atlasBytes = fs.readFileSync(atlasPath);
const recBytes = fs.readFileSync(recPath);

(async () => {
  const { instance } = await WebAssembly.instantiate(wasmBytes, {});
  const e = instance.exports;
  const memBytes = () => new Uint8Array(e.memory.buffer);
  const allocCopy = (buf) => {
    const p = e.gl_alloc(buf.length);
    if (!p) throw new Error("gl_alloc failed");
    memBytes().set(buf, p);
    return p;
  };
  const readCstr = (ptr) => {
    const len = e.gl_cstr_len(ptr);
    return Buffer.from(e.memory.buffer, ptr, len).toString("utf8");
  };

  const aPtr = allocCopy(atlasBytes);
  const rPtr = allocCopy(recBytes);
  const handle = e.gl_index_new(aPtr, atlasBytes.length, rPtr, recBytes.length);
  e.gl_dealloc(aPtr, atlasBytes.length);
  e.gl_dealloc(rPtr, recBytes.length);
  if (!handle) throw new Error("wasm gl_index_new returned null");

  const reg = e.gl_index_locate_regime_rat(handle, 52n, 1n, 174n, 7n);
  if (reg !== 3) throw new Error("unexpected wasm regime: " + reg);

  const enc = new TextEncoder();
  const xb = enc.encode("10");
  const yb = enc.encode("10");
  const xp = allocCopy(xb);
  const yp = allocCopy(yb);
  const locPtr = e.gl_index_locate_json(handle, xp, xb.length, yp, yb.length, 3, 0, 0);
  e.gl_dealloc(xp, xb.length);
  e.gl_dealloc(yp, yb.length);
  const locObj = JSON.parse(readCstr(locPtr));
  e.gl_string_free(locPtr);
  if (locObj.verdict !== "healthy" || locObj.cliff_violations !== 0) {
    throw new Error("unexpected wasm locate: " + JSON.stringify(locObj));
  }

  const pb = enc.encode("80");
  const pp = allocCopy(pb);
  const partPtr = e.gl_index_partial_json(handle, 1, pp, pb.length);
  e.gl_dealloc(pp, pb.length);
  const partObj = JSON.parse(readCstr(partPtr));
  e.gl_string_free(partPtr);
  if (!partObj.early_exit || partObj.verdict !== "shed") {
    throw new Error("unexpected wasm partial: " + JSON.stringify(partObj));
  }

  const stPtr = e.gl_index_stats_json(handle);
  const stObj = JSON.parse(readCstr(stPtr));
  e.gl_string_free(stPtr);
  if (stObj.n_regimes !== 6) throw new Error("unexpected wasm stats");

  e.gl_index_free(handle);
})().catch((err) => {
  console.error(err);
  process.exit(1);
});
JS
  NODE_WASM_STATUS="ok"
fi

# 5. Verify offline HTML+SVG explorer export
HTML_OUT="$TMP_DIR/explorer.html"
"$BIN" export-html \
  --atlas "$ATLAS" \
  --records "$RECORDS" \
  --eps 5 \
  --query-x 45 --query-y 74.5 --k 5 \
  --partial-y 80 --target shed \
  --out "$HTML_OUT" >/dev/null

python3 -B - "$HTML_OUT" <<'PY'
import pathlib, sys
html = pathlib.Path(sys.argv[1]).read_text(encoding="utf-8")
for marker in (
    "<svg id=\"atlas-svg\"",
    "id=\"layer-polygons\"",
    "id=\"layer-cliff-band\"",
    "id=\"layer-cliffs\"",
    "id=\"layer-records\"",
    "id=\"layer-safe-knn\"",
    "id=\"layer-blind-knn\"",
    "id=\"layer-partial\"",
    "id=\"layer-counterfactual\"",
):
    assert marker in html, f"missing explorer marker: {marker}"
stripped = html.replace('xmlns="http://www.w3.org/2000/svg"', "")
assert "http://" not in stripped and "https://" not in stripped, "unexpected external URL in offline explorer"
PY
HTML_SIZE="$(wc -c < "$HTML_OUT" | tr -d ' ')"

echo "[M1] PASS: c99=ok python_ctypes=ok wasm32=${WASM_SIZE}B node_wasm=${NODE_WASM_STATUS} explorer=${HTML_SIZE}B"
