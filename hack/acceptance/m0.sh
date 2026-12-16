#!/bin/sh
set -eu

ROOT="$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)"
BIN="${GRAPHULA_LOOKUP_BIN:-$ROOT/target/release/graphula-lookup}"
ATLAS="$ROOT/fixtures/tiered-slo-atlas2d.json"
RECORDS="$ROOT/fixtures/sample-records.jsonl"

if [ ! -x "$BIN" ]; then
  echo "FAIL: missing release binary $BIN" >&2
  exit 1
fi

# 1. Verify live graphula atlas2d compilation if sibling public binary is present
GRAPHULA_BIN="${GRAPHULA_BIN:-$ROOT/../graphula/target/release/graphula}"
if [ -x "$GRAPHULA_BIN" ]; then
  TMP_ATLAS="$(mktemp "${TMPDIR:-/tmp}/glookup_atlas.XXXXXX.json")"
  trap 'rm -f "$TMP_ATLAS"' EXIT
  "$BIN" compile-atlas \
    --graph "$ROOT/fixtures/tiered-slo-policy.json" \
    --axis-x load_pct --min-x 0 --max-x 100 \
    --axis-y error_rate_bps --min-y 0 --max-y 100 \
    --output verdict --graphula-bin "$GRAPHULA_BIN" --out "$TMP_ATLAS" >/dev/null
  python3 -B - "$TMP_ATLAS" "$ATLAS" <<'PY'
import json, sys
a = json.load(open(sys.argv[1], "r", encoding="utf-8"))
b = json.load(open(sys.argv[2], "r", encoding="utf-8"))
assert a == b, "live graphula atlas2d compilation drifted from fixture"
PY
fi

# 2. Verify locate, partial, cliff-band, counterfactual, bench, and fail-closed raw float rejection
LOC_JSON="$("$BIN" locate --atlas "$ATLAS" --records "$RECORDS" --x 10 --y 10 --k 5 --json)"
PART_DET_JSON="$("$BIN" partial --atlas "$ATLAS" --records "$RECORDS" --y 80 --json)"
PART_UNR_JSON="$("$BIN" partial --atlas "$ATLAS" --records "$RECORDS" --x 50 --json)"
CB_JSON="$("$BIN" cliff-band --atlas "$ATLAS" --records "$RECORDS" --eps 5 --limit 10 --json)"
CF_JSON="$("$BIN" counterfactual --atlas "$ATLAS" --records "$RECORDS" --x 5 --y 5 --target shed --k 3 --json)"
BENCH_JSON="$("$BIN" bench --atlas "$ATLAS" --n-records 20000 --n-queries 1000 --eps 5 --json)"

python3 -B - "$LOC_JSON" "$PART_DET_JSON" "$PART_UNR_JSON" "$CB_JSON" "$CF_JSON" "$BENCH_JSON" <<'PY'
import json, sys

loc, pdet, punr, cb, cf, b = [json.loads(s) for s in sys.argv[1:]]
assert loc["status"] == "determined" and loc["verdict"] == "healthy" and loc["cliff_violations"] == 0, loc
assert pdet["status"] == "determined" and pdet["early_exit"] is True and pdet["verdict"] == "shed", pdet
assert punr["status"] == "unresolved" and punr["early_exit"] is False and len(punr["possible_verdicts"]) == 4, punr
assert cb["total_hits"] > 0 and len(cb["hits"]) > 0, cb
assert cf["status"] == "determined" and cf["certified_target_regime"] is True, cf
assert b["cliff_violations"] == 0 and b["partial_false_certainty"] == 0 and b["partial_early_exit_rate"] > 0.1, b
print(
    f"[M0] PASS: locate={b['locate_avg_us']}us knn5={b['neighbors_k5_avg_us']}us "
    f"cliff_band={b['cliff_band_avg_us']}us partial_early_exit={b['partial_early_exit_rate']*100:.1f}% "
    f"(0 violations, 0 false certainty)"
)
PY

# 3. Negative check: raw float in JSONL must fail closed
TMP_BAD="$(mktemp "${TMPDIR:-/tmp}/glookup_bad.XXXXXX.jsonl")"
printf '{"id":"bad","x":12.5,"y":"10"}\n' > "$TMP_BAD"
if "$BIN" locate --atlas "$ATLAS" --records "$TMP_BAD" --x 10 --y 10 --json >/dev/null 2>&1; then
  rm -f "$TMP_BAD"
  echo "FAIL: raw float JSONL unexpectedly succeeded" >&2
  exit 1
fi
rm -f "$TMP_BAD"
