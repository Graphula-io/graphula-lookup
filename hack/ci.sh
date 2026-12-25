#!/bin/sh
set -eu

ROOT="$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$ROOT"

export PYTHONDONTWRITEBYTECODE=1

echo "=== Graphula-Lookup Local Gate ==="

# 1. Enforce zero GitHub Actions workflows policy
if [ -e "$ROOT/.github/workflows" ]; then
  echo "FAIL: .github/workflows must not exist (local gate policy)" >&2
  exit 1
fi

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

GO_BIN="${GO_BIN:-$(command -v go || true)}"
if [ -z "$GO_BIN" ] && [ -x "/usr/local/go/bin/go" ]; then
  GO_BIN="/usr/local/go/bin/go"
fi
if [ -z "$GO_BIN" ] && [ -x "/opt/homebrew/bin/go" ]; then
  GO_BIN="/opt/homebrew/bin/go"
fi
if [ -z "$GO_BIN" ]; then
  echo "FAIL: go not found" >&2
  exit 1
fi
GOFMT_BIN="$(dirname "$GO_BIN")/gofmt"

if command -v shellcheck >/dev/null 2>&1; then
  echo "[gate] shellcheck -s sh on gate scripts..."
  shellcheck -s sh hack/ci.sh hack/acceptance/m0.sh hack/acceptance/m1.sh hack/acceptance/m2.sh hack/acceptance/m3.sh hack/acceptance/m4.sh hack/acceptance/m5.sh hack/acceptance/m6.sh hack/acceptance/m7.sh hack/acceptance/m8.sh hack/acceptance/m9.sh hack/acceptance/m10.sh
fi

echo "[gate] Rust fmt, clippy, tests, release build..."
"$CARGO_BIN" fmt --all -- --check
"$CARGO_BIN" clippy --workspace --all-targets -- -D warnings
"$CARGO_BIN" test --workspace
"$CARGO_BIN" build --release -p graphula-lookup-cli -p graphula-lookup-ffi

echo "[gate] Go SDK gofmt, vet, CGO_ENABLED=0 tests..."
(
  cd "$ROOT/bindings/go"
  UNFMT="$("$GOFMT_BIN" -l .)"
  if [ -n "$UNFMT" ]; then
    echo "FAIL: unformatted Go files: $UNFMT" >&2
    exit 1
  fi
  "$GO_BIN" vet ./...
  CGO_ENABLED=0 GRAPHULA_LOOKUP_BIN="$ROOT/target/release/graphula-lookup" "$GO_BIN" test -count=1 ./...
  GRAPHULA_LOOKUP_BIN="$ROOT/target/release/graphula-lookup" "$GO_BIN" test -race -count=1 ./...
)

echo "[gate] Python wrapper syntax and unit tests..."
python3 -B - "$ROOT" <<'PY'
import ast, pathlib, sys
root = pathlib.Path(sys.argv[1])
for rel in (
    "bindings/python/graphula_lookup.py",
    "bindings/python/test_graphula_lookup.py",
    "scripts/bench_falsification.py",
    "scripts/bench_m7.py",
    "scripts/bench_realworld.py",
    "scripts/bench_m10.py",
    "scripts/bench_molecule.py",
    "scripts/build_showcase.py",
    "scripts/demo_llm_escalation.py",
):
    src = (root / rel).read_text(encoding="utf-8")
    ast.parse(src, filename=rel)
PY
(
  cd "$ROOT/bindings/python"
  GRAPHULA_LOOKUP_BIN="$ROOT/target/release/graphula-lookup" python3 -B -m unittest test_graphula_lookup.py
)

echo "[gate] Checking phases.json <-> docs/PHASES.md parity and executing phase gates..."
python3 -B - "$ROOT" <<'PY'
import json, pathlib, re, subprocess, sys

root = pathlib.Path(sys.argv[1])
phases = json.loads((root / "hack/acceptance/phases.json").read_text(encoding="utf-8"))["phases"]
md = (root / "docs/PHASES.md").read_text(encoding="utf-8")

json_map = {}
for p in phases:
    pid = p["id"]
    status = p["status"]
    gate = p["gate"]
    if pid in json_map:
        raise SystemExit(f"FAIL: duplicate phase id '{pid}' in phases.json")
    if status not in ("done", "planned"):
        raise SystemExit(f"FAIL: unsupported phase status '{status}' for {pid}")
    if not (root / gate).is_file():
        raise SystemExit(f"FAIL: missing gate script {gate} for {pid}")
    json_map[pid] = (status, gate)

yaml_map = {}
cur_id = None
for line in md.splitlines():
    if line.strip() == "---" and yaml_map:
        break
    m_id = re.match(r"^  - id:\s*(M\d+)\s*$", line)
    if m_id:
        cur_id = m_id.group(1)
    elif cur_id:
        m_st = re.match(r"^    status:\s*(\S+)\s*$", line)
        if m_st:
            yaml_map[cur_id] = m_st.group(1)
            cur_id = None

md_map = {}
for line in md.splitlines():
    m = re.match(r"^\|\s*`(M\d+)`\s*\|\s*[^|]+\|\s*`([^`]+)`\s*\|\s*`([^`]+)`\s*\|", line)
    if m:
        pid = m.group(1)
        if pid in md_map:
            raise SystemExit(f"FAIL: duplicate phase id '{pid}' in docs/PHASES.md")
        md_map[pid] = (m.group(2), m.group(3))

if json_map != md_map:
    raise SystemExit(f"FAIL: phases table mismatch!\n  phases.json: {json_map}\n  docs/PHASES.md: {md_map}")
if {k: v[0] for k, v in json_map.items()} != yaml_map:
    raise SystemExit(f"FAIL: phases YAML frontmatter mismatch!\n  phases.json: {json_map}\n  YAML: {yaml_map}")
print(f"OK: bidirectional YAML+table phase parity verified ({len(json_map)} phases)")

for p in phases:
    pid = p["id"]
    status = p["status"]
    gate_path = root / p["gate"]
    proc = subprocess.run(["sh", str(gate_path)], capture_output=True, text=True)
    if status == "done":
        if proc.stdout:
            sys.stdout.write(proc.stdout)
        if proc.returncode != 0:
            if proc.stderr:
                sys.stderr.write(proc.stderr)
            raise SystemExit(f"FAIL: done phase {pid} gate {p['gate']} exited {proc.returncode}")
    else:
        combined = (proc.stdout or "") + (proc.stderr or "")
        if proc.returncode == 0:
            raise SystemExit(f"FAIL: planned phase {pid} gate {p['gate']} unexpectedly exited 0")
        if "GRAPHULA-LOOKUP-SKELETON" not in combined:
            raise SystemExit(f"FAIL: planned phase {pid} missing GRAPHULA-LOOKUP-SKELETON marker")
        print(f"[{pid}] planned skeleton gate honestly failed (exit {proc.returncode})")
PY

echo "[gate] Running structural hygiene scanner (with negative self-test)..."
python3 -B - "$ROOT" <<'PY'
import os, pathlib, re, sys

root = pathlib.Path(sys.argv[1])
slash = chr(47)
home_re = re.compile(slash + r"(?:Users|home)" + slash + r"[A-Za-z0-9._-]+" + slash)
trailer_re = re.compile(r"(?i)(?:co-authored|generated|authored)" + r"-by:")

extra_terms = []
blocklist_env = os.environ.get("GRAPHULA_PRIVACY_BLOCKLIST", "").strip()
if blocklist_env:
    bp = pathlib.Path(blocklist_env)
    if not bp.is_file():
        raise SystemExit(f"FAIL: GRAPHULA_PRIVACY_BLOCKLIST not found: {bp}")
    for ln in bp.read_text(encoding="utf-8").splitlines():
        term = ln.strip().lower()
        if term and not term.startswith("#"):
            extra_terms.append(term)

def scan_text(text: str, rel: str):
    hits = []
    if home_re.search(text):
        hits.append((rel, "local_home_path"))
    if trailer_re.search(text):
        hits.append((rel, "attribution_trailer"))
    if extra_terms:
        low = text.lower()
        for term in extra_terms:
            if term in low:
                hits.append((rel, "external_blocklist_term"))
    return hits

synthetic = (
    "leaky example "
    + slash + "Users" + slash + "example_user" + slash + "src "
    + "Co-Authored" + "-By: Example <e@example.com>"
)
self_tags = {tag for _, tag in scan_text(synthetic, "<self-test>")}
assert {"local_home_path", "attribution_trailer"}.issubset(self_tags), "FAIL: hygiene scanner self-test failed"

all_hits = []
skip_dirs = {".git", "target"}
skip_exts = {".png", ".jpg", ".jpeg", ".gif", ".pdf", ".wasm", ".bin", ".o", ".a", ".so", ".dylib"}
for p in sorted(root.rglob("*")):
    if not p.is_file():
        continue
    rel = p.relative_to(root).as_posix()
    if any(part in skip_dirs for part in p.relative_to(root).parts):
        continue
    if p.suffix.lower() in skip_exts:
        continue
    try:
        txt = p.read_text(encoding="utf-8")
    except UnicodeDecodeError:
        continue
    all_hits.extend(scan_text(txt, rel))

if all_hits:
    for rel, tag in all_hits:
        print(f"FAIL: clean-room hygiene hit [{tag}] in {rel}", file=sys.stderr)
    raise SystemExit(1)
print("OK: zero structural path/trailer/blocklist leaks across repository")
PY

if [ -e "$ROOT/.git" ]; then
  echo "[gate] Checking DCO sign-offs, Conventional Commits, and trailer hygiene..."
  GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null python3 -B - "$ROOT" <<'PY'
import re, subprocess, sys

root = sys.argv[1]
revs = subprocess.check_output(
    ["git", "-C", root, "rev-list", "HEAD"], text=True
).splitlines()
cc_re = re.compile(r"^(feat|fix|docs|test|refactor|perf|build|ci|chore)(\([a-z0-9_./-]+\))?: [a-z0-9].*$")
forbidden_prefixes = ("co-authored-" + "by:", "generated-" + "by:", "authored-" + "by:")
# Published historical commit on main whose subject predates running the full local gate.
grandfathered_and_subjects = {
    "501d3a4df348db6f7f84ea7607653c5c8fc6bd57",
}

for sha in revs:
    author = subprocess.check_output(
        ["git", "-C", root, "show", "-s", "--format=%an <%ae>", sha], text=True
    ).strip()
    subject = subprocess.check_output(
        ["git", "-C", root, "show", "-s", "--format=%s", sha], text=True
    ).strip()
    body = subprocess.check_output(
        ["git", "-C", root, "show", "-s", "--format=%B", sha], text=True
    )
    if len(subject) > 72:
        raise SystemExit(f"FAIL: commit {sha[:8]} subject exceeds 72 chars ({len(subject)}): {subject}")
    if not cc_re.match(subject):
        raise SystemExit(f"FAIL: commit {sha[:8]} violates Conventional Commits: {subject}")
    if " and " in subject.lower() and sha not in grandfathered_and_subjects:
        raise SystemExit(f"FAIL: commit {sha[:8]} subject contains 'and' (split commit): {subject}")

    lines = [ln.strip() for ln in body.splitlines()]
    expected = f"Signed-off-by: {author}"
    if expected not in lines:
        raise SystemExit(f"FAIL: commit {sha[:8]} missing exact trailer line '{expected}'")
    for ln in lines:
        low = ln.lower()
        if any(low.startswith(pref) for pref in forbidden_prefixes):
            raise SystemExit(f"FAIL: commit {sha[:8]} contains forbidden attribution trailer: {ln}")

print(f"OK: {len(revs)} commits passed DCO, Conventional Commits, and trailer checks")
PY
fi

echo "=== ALL GATES GREEN ==="
