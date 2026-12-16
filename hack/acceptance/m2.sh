#!/bin/sh
set -eu

ROOT="$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)"
BIN="${GRAPHULA_LOOKUP_BIN:-$ROOT/target/release/graphula-lookup}"
V1_ATLAS="$ROOT/fixtures/tiered-slo-atlas2d.json"
V2_POLICY="$ROOT/fixtures/tiered-slo-v2-policy.json"
V2_ATLAS="$ROOT/fixtures/tiered-slo-v2-atlas2d.json"
RECORDS="$ROOT/fixtures/sample-records.jsonl"
MANIFEST="$ROOT/fixtures/multi-4d-fleet.json"
MULTI_RECS="$ROOT/fixtures/multi-4d-records.jsonl"

if [ ! -x "$BIN" ]; then
  echo "FAIL: missing release binary $BIN" >&2
  exit 1
fi

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/glookup_m2.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

# 1. Verify live compilation of v2 SLO policy when sibling graphula binary is present
GRAPHULA_BIN="${GRAPHULA_BIN:-$ROOT/../graphula/target/release/graphula}"
if [ -x "$GRAPHULA_BIN" ]; then
  "$BIN" compile-atlas \
    --graph "$V2_POLICY" \
    --axis-x load_pct --min-x 0 --max-x 100 \
    --axis-y error_rate_bps --min-y 0 --max-y 100 \
    --output verdict --graphula-bin "$GRAPHULA_BIN" --out "$TMP_DIR/v2.json" >/dev/null
  python3 -B - "$TMP_DIR/v2.json" "$V2_ATLAS" <<'PY'
import json, sys
a = json.load(open(sys.argv[1], "r", encoding="utf-8"))
b = json.load(open(sys.argv[2], "r", encoding="utf-8"))
assert a == b, "live v2 graphula atlas2d compilation drifted from fixture"
PY
fi

# 2. Verify diff-atlas blast-radius audit + offline diff HTML view
DIFF_HTML="$TMP_DIR/diff.html"
DIFF_JSON="$("$BIN" diff-atlas \
  --old-atlas "$V1_ATLAS" \
  --new-atlas "$V2_ATLAS" \
  --records "$RECORDS" \
  --eps 5 --limit 25 --out-html "$DIFF_HTML" --json)"

DIFF_FLIPS="$(python3 -B - "$DIFF_JSON" "$DIFF_HTML" <<'PY'
import json, pathlib, sys
d = json.loads(sys.argv[1])
html = pathlib.Path(sys.argv[2]).read_text(encoding="utf-8")
assert d["kind"] == "diff_atlas", d
assert d["flipped_count"] > 0, d
assert d["newly_near_cliff_count"] > 0, d
assert len(d["transition_matrix"]) >= 2, d
assert '<svg id="diff-svg"' in html
for layer in ("layer-new-polygons", "layer-old-cliffs", "layer-new-cliffs", "layer-flipped", "layer-newly-fragile"):
    assert layer in html, f"missing diff HTML layer {layer}"
stripped = html.replace('xmlns="http://www.w3.org/2000/svg"', "")
assert "http://" not in stripped and "https://" not in stripped
print(d["flipped_count"])
PY
)"

# 3. Verify multi-atlas N-D locate, cross-plane early-exit, pruning, and outsideScope
MULTI_LOC="$("$BIN" multi-locate \
  --manifest "$MANIFEST" --records "$MULTI_RECS" \
  --axis load_pct=11 --axis error_rate_bps=11 --axis queue_depth=11 --axis retry_rate_bps=11 \
  --circumstance service_tier=standard --k 5 --json)"

MULTI_EARLY="$("$BIN" multi-partial \
  --manifest "$MANIFEST" \
  --axis error_rate_bps=80 \
  --circumstance service_tier=standard --json)"

MULTI_PRUNE="$("$BIN" multi-partial \
  --manifest "$MANIFEST" \
  --axis load_pct=60 --axis error_rate_bps=15 \
  --circumstance service_tier=standard --json)"

MULTI_OOS="$("$BIN" multi-partial \
  --manifest "$MANIFEST" \
  --axis error_rate_bps=80 \
  --circumstance service_tier=maintenance --json)"

python3 -B - "$MULTI_LOC" "$MULTI_EARLY" "$MULTI_PRUNE" "$MULTI_OOS" <<'PY'
import json, sys
loc, early, prune, oos = [json.loads(s) for s in sys.argv[1:]]
assert loc["schema"] == "graphula-lookup.multi/v1", loc
assert loc["status"] == "determined" and loc["verdict"] == "healthy", loc
assert loc["cliff_violations"] == 0 and loc["crowd_k_joint"] > 0 and len(loc["neighbors"]) > 0, loc
assert early["status"] == "determined" and early["early_exit"] is True and early["verdict"] == "shed", early
assert prune["status"] == "unresolved" and prune["early_exit"] is False, prune
assert "clear" not in prune["possible_verdicts"] and "healthy" not in prune["possible_verdicts"], prune
assert oos["status"] == "outsideScope", oos
PY

# Negative check: raw float in multi JSONL must fail closed
printf '{"id":"bad","axes":{"load_pct":12.5,"error_rate_bps":"10"}}\n' > "$TMP_DIR/bad_multi.jsonl"
if "$BIN" multi-locate --manifest "$MANIFEST" --records "$TMP_DIR/bad_multi.jsonl" \
  --axis load_pct=10 --axis error_rate_bps=10 --circumstance service_tier=standard --json >/dev/null 2>&1; then
  echo "FAIL: raw float multi JSONL unexpectedly succeeded" >&2
  exit 1
fi

# 4. Verify mine-boundary JSONL bridge (strict schema & certified counterfactuals)
MINED_JSONL="$TMP_DIR/mined.jsonl"
"$BIN" mine-boundary \
  --atlas "$V1_ATLAS" \
  --records "$RECORDS" \
  --eps 5 --limit 10 --k 2 --jsonl --out "$MINED_JSONL"

MINED_CNT="$(python3 -B - "$MINED_JSONL" <<'PY'
import json, pathlib, sys
lines = [ln for ln in pathlib.Path(sys.argv[1]).read_text(encoding="utf-8").splitlines() if ln.strip()]
assert len(lines) > 0, "expected non-empty mine-boundary JSONL"
for ln in lines:
    obj = json.loads(ln)
    assert obj["schema"] == "graphula-lookup.boundary/v1", obj
    assert obj["certified_target_regime"] is True, obj
    assert all(isinstance(v, str) for v in obj["params"].values()), obj
    assert all(isinstance(v, str) for v in obj["counterfactual_params"].values()), obj
print(len(lines))
PY
)"

echo "[M2] PASS: diff_flips=${DIFF_FLIPS} multi_4d_early_exit=ok mine_boundary=${MINED_CNT} certified"
