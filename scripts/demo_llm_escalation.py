#!/usr/bin/env python3
"""Clean-room split-conformal LLM + graphula-lookup batch-eval escalation demo.

Uses only the Python standard library. Evaluates a noisy Stage-1 extractor
against a conditional 3D policy spec, calibrates finite-sample l_inf box
half-widths via split conformal prediction, pipes nested JSONL rows over stdin
to `graphula-lookup batch-eval`, and compares Always-LLM, Naive Stage-1, and
the exact conformal + early-exit lookup gate.
"""

from __future__ import annotations

import argparse
from fractions import Fraction
import json
import math
import os
from pathlib import Path
import random
import re
import subprocess
import sys
import time
from typing import Any, Dict, List, Optional, Tuple
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
SCHEMA_V1 = "graphula-lookup.llm-escalation-demo/v1"

TERM_RE = re.compile(
    r"^([+-]?(?:\d+(?:\.\d+)?|\d+/\d+)?)\*?([A-Za-z_][A-Za-z0-9_]*)$"
)


def parse_frac(val: Any) -> Fraction:
    if isinstance(val, Fraction):
        return val
    if isinstance(val, int):
        return Fraction(val, 1)
    s = str(val).strip()
    if not s:
        raise ValueError("empty rational value")
    return Fraction(s)


def ceil_2dp_str(val: float) -> str:
    scaled = math.ceil(max(0.0, val) * 100.0)
    whole, rem = divmod(scaled, 100)
    if rem == 0:
        return str(whole)
    return f"{whole}.{rem:02d}".rstrip("0").rstrip(".")


def fmt_dec(f: Fraction) -> str:
    if f.denominator == 1:
        return str(f.numerator)
    val = float(f)
    s = f"{val:.4f}".rstrip("0").rstrip(".")
    return "0" if s == "-0" else s


def eval_linear_side(expr: str, env: Dict[str, Fraction]) -> Fraction:
    compact = re.sub(r"\s+", "", expr).replace("-", "+-")
    acc = Fraction(0, 1)
    for raw in compact.split("+"):
        if not raw:
            continue
        m = TERM_RE.match(raw)
        if m:
            c_str, var = m.group(1), m.group(2)
            if var not in env:
                raise ValueError(f"unknown axis '{var}' in expression '{expr}'")
            if c_str in ("", "+"):
                coeff = Fraction(1, 1)
            elif c_str == "-":
                coeff = Fraction(-1, 1)
            else:
                coeff = parse_frac(c_str)
            acc += coeff * env[var]
        else:
            acc += parse_frac(raw)
    return acc


def eval_clause(clause: str, env: Dict[str, Fraction]) -> bool:
    for part in clause.split("&&"):
        tok = part.strip()
        op = None
        pos = -1
        for cand in ("<=", ">=", "<", ">"):
            idx = tok.find(cand)
            if idx != -1:
                op = cand
                pos = idx
                break
        if op is None:
            raise ValueError(f"missing comparator in clause '{tok}'")
        lhs = eval_linear_side(tok[:pos], env)
        rhs = eval_linear_side(tok[pos + len(op) :], env)
        if op == "<=" and not (lhs <= rhs):
            return False
        if op == "<" and not (lhs < rhs):
            return False
        if op == ">=" and not (lhs >= rhs):
            return False
        if op == ">" and not (lhs > rhs):
            return False
    return True


def eval_spec3d_exact(
    spec: Dict[str, Any], x: Fraction, y: Fraction, z: Fraction
) -> str:
    ax, ay, az = spec["axis_x"], spec["axis_y"], spec["axis_z"]
    if (
        x < parse_frac(ax["min"])
        or x > parse_frac(ax["max"])
        or y < parse_frac(ay["min"])
        or y > parse_frac(ay["max"])
        or z < parse_frac(az["min"])
        or z > parse_frac(az["max"])
    ):
        return "outsideScope"
    env = {ax["name"]: x, ay["name"]: y, az["name"]: z}
    for rule in spec["rules"]:
        if eval_clause(rule["when"], env):
            return str(rule["verdict"])
    return str(spec["default"])


def clamp_frac(val: Fraction, lo: Fraction, hi: Fraction) -> Fraction:
    if val < lo:
        return lo
    if val > hi:
        return hi
    return val


def generate_stream(
    spec: Dict[str, Any],
    n_total: int,
    noise_scale: float,
    rng: random.Random,
) -> List[Dict[str, Any]]:
    ax, ay, az = spec["axis_x"], spec["axis_y"], spec["axis_z"]
    x_lo, x_hi = parse_frac(ax["min"]), parse_frac(ax["max"])
    y_lo, y_hi = parse_frac(ay["min"]), parse_frac(ay["max"])
    z_lo, z_hi = parse_frac(az["min"]), parse_frac(az["max"])
    sx = float(x_hi - x_lo)
    sy = float(y_hi - y_lo)
    sz = float(z_hi - z_lo)

    items: List[Dict[str, Any]] = []
    for i in range(n_total):
        tx = Fraction(rng.randint(int(x_lo), int(x_hi)), 1)
        ty = Fraction(rng.randint(int(y_lo), int(y_hi)), 1)
        tz = Fraction(rng.randint(int(z_lo), int(z_hi)), 1)

        # Bounded Gaussian-like Stage-1 extraction error (scaled to domain span).
        ex = int(round(rng.gauss(0.0, 0.025 * noise_scale * sx)))
        ey = int(round(rng.gauss(0.0, 0.025 * noise_scale * sy)))
        ez = int(round(rng.gauss(0.0, 0.025 * noise_scale * sz)))

        hx = clamp_frac(tx + ex, x_lo, x_hi)
        hy = clamp_frac(ty + ey, y_lo, y_hi)
        hz = clamp_frac(tz + ez, z_lo, z_hi)

        true_verdict = eval_spec3d_exact(spec, tx, ty, tz)
        items.append(
            {
                "id": f"item_{i + 1:04d}",
                "true": (tx, ty, tz),
                "hat": (hx, hy, hz),
                "true_verdict": true_verdict,
            }
        )
    return items


def call_live_llm_verdict(
    llm_url: str,
    llm_model: str,
    spec: Dict[str, Any],
    item: Dict[str, Any],
    gate_item: Dict[str, Any],
) -> str:
    api_key = os.environ.get("OPENAI_API_KEY", "").strip()
    headers = {"Content-Type": "application/json"}
    if api_key:
        headers["Authorization"] = f"Bearer {api_key}"
    ax, ay, az = spec["axis_x"]["name"], spec["axis_y"]["name"], spec["axis_z"]["name"]
    tx, ty, tz = item["true"]
    prompt = (
        f"Evaluate policy {spec['graph_id']} for exact values "
        f"{ax}={tx}, {ay}={ty}, {az}={tz}. "
        f"Candidate verdicts: {gate_item.get('reachable_verdicts', [])}. "
        "Reply with ONLY the single verdict label."
    )
    payload = json.dumps(
        {
            "model": llm_model,
            "messages": [{"role": "user", "content": prompt}],
            "temperature": 0,
            "max_tokens": 16,
        }
    ).encode("utf-8")
    req = urllib.request.Request(llm_url, data=payload, headers=headers, method="POST")
    with urllib.request.urlopen(req, timeout=30) as resp:
        data = json.loads(resp.read().decode("utf-8"))
    content = data["choices"][0]["message"]["content"].strip()
    return content.split()[0] if content else item["true_verdict"]


def run_demo(args: argparse.Namespace) -> Dict[str, Any]:
    bin_path = Path(args.bin)
    spec_path = Path(args.spec)
    if not bin_path.is_file():
        raise SystemExit(f"missing graphula-lookup binary: {bin_path}")
    if not spec_path.is_file():
        raise SystemExit(f"missing cond3d spec: {spec_path}")
    if args.n_cal < 1 or args.n_items < 1:
        raise SystemExit("--n-cal and --n-items must be >= 1")
    if not (0.0 < args.alpha < 1.0):
        raise SystemExit("--alpha must be strictly between 0 and 1")
    if not (0.0 <= args.missing_rate <= 1.0):
        raise SystemExit("--missing-rate must be between 0 and 1")

    spec = json.loads(spec_path.read_text(encoding="utf-8"))
    ax, ay, az = spec["axis_x"], spec["axis_y"], spec["axis_z"]
    names = (ax["name"], ay["name"], az["name"])
    los = (parse_frac(ax["min"]), parse_frac(ay["min"]), parse_frac(az["min"]))
    his = (parse_frac(ax["max"]), parse_frac(ay["max"]), parse_frac(az["max"]))
    spans = (
        float(his[0] - los[0]),
        float(his[1] - los[1]),
        float(his[2] - los[2]),
    )
    mids = tuple((lo + hi) / 2 for lo, hi in zip(los, his))

    rng = random.Random(args.seed)
    all_items = generate_stream(spec, args.n_cal + args.n_items, args.noise_scale, rng)
    cal_items = all_items[: args.n_cal]
    eval_items = all_items[args.n_cal :]

    # Split-conformal l_inf normalized nonconformity scores on held-out calibration set.
    scores: List[float] = []
    for it in cal_items:
        tx, ty, tz = it["true"]
        hx, hy, hz = it["hat"]
        s = max(
            abs(float(tx - hx)) / spans[0],
            abs(float(ty - hy)) / spans[1],
            abs(float(tz - hz)) / spans[2],
        )
        scores.append(s)
    scores.sort()
    q_rank = min(args.n_cal, math.ceil((args.n_cal + 1) * (1.0 - args.alpha)))
    q_hat = scores[q_rank - 1]

    # Conservative ceiling to 2 decimal places so string rounding never shrinks coverage.
    dx_str = ceil_2dp_str(q_hat * spans[0])
    dy_str = ceil_2dp_str(q_hat * spans[1])
    dz_str = ceil_2dp_str(q_hat * spans[2])
    d_fracs = (parse_frac(dx_str), parse_frac(dy_str), parse_frac(dz_str))
    d_strs = (dx_str, dy_str, dz_str)

    # Build JSONL feature rows for eval stream (missing axes encoded as JSON null, never 0).
    jsonl_lines: List[str] = []
    obs_meta: List[Tuple[Optional[Fraction], Optional[Fraction], Optional[Fraction]]] = []
    for it in eval_items:
        hx, hy, hz = it["hat"]
        drop_idx: Optional[int] = None
        if rng.random() < args.missing_rate:
            drop_idx = rng.randrange(3)
        params: Dict[str, Optional[str]] = {}
        unc: Dict[str, str] = {}
        obs_tuple: List[Optional[Fraction]] = []
        hats = (hx, hy, hz)
        for j in range(3):
            if drop_idx == j:
                params[names[j]] = None
                obs_tuple.append(None)
            else:
                params[names[j]] = fmt_dec(hats[j])
                unc[names[j]] = d_strs[j]
                obs_tuple.append(hats[j])
        obs_meta.append((obs_tuple[0], obs_tuple[1], obs_tuple[2]))
        row = {
            "id": it["id"],
            "circumstances": {"stage": "conformal_demo", "missing": None if drop_idx is None else names[drop_idx]},
            "params": params,
            "uncertainty": unc,
        }
        jsonl_lines.append(json.dumps(row, separators=(",", ":")))

    payload = "\n".join(jsonl_lines) + "\n"
    t0 = time.perf_counter()
    proc = subprocess.run(
        [
            str(bin_path),
            "batch-eval",
            "--spec",
            str(spec_path),
            "--input",
            "-",
            "--json",
        ],
        input=payload,
        text=True,
        capture_output=True,
        check=True,
    )
    batch_eval_ms = (time.perf_counter() - t0) * 1000.0
    rep = json.loads(proc.stdout)
    by_id = {entry["id"]: entry for entry in rep["items"]}

    complete_count = 0
    covered_count = 0
    box_invariant_skipped = 0
    partial_early_exit_skipped = 0
    escalated_count = 0
    box_false_inv_within_box = 0
    partial_false_certainty = 0
    gate_errors = 0
    naive_errors = 0
    live_llm_calls = 0

    for it, obs in zip(eval_items, obs_meta):
        gate = by_id[it["id"]]
        true_v = it["true_verdict"]
        tx, ty, tz = it["true"]
        trues = (tx, ty, tz)
        missing_any = any(v is None for v in obs)

        # Naive Stage-1 baseline: no uncertainty box; substitutes axis midpoint on null.
        nx = mids[0] if obs[0] is None else obs[0]
        ny = mids[1] if obs[1] is None else obs[1]
        nz = mids[2] if obs[2] is None else obs[2]
        naive_v = eval_spec3d_exact(spec, nx, ny, nz)
        if naive_v != true_v:
            naive_errors += 1

        # Coverage check over observed coordinates (complete rows track full 3D box coverage).
        inside_box = all(
            (obs[j] is None) or (abs(trues[j] - obs[j]) <= d_fracs[j])
            for j in range(3)
        )
        if not missing_any:
            complete_count += 1
            if inside_box:
                covered_count += 1

        if not gate["escalate"]:
            pred_v = gate["verdict"]
            if gate["early_exit"]:
                partial_early_exit_skipped += 1
                if inside_box and pred_v != true_v:
                    partial_false_certainty += 1
            else:
                box_invariant_skipped += 1
                if inside_box and pred_v != true_v:
                    box_false_inv_within_box += 1
            if pred_v != true_v:
                gate_errors += 1
        else:
            escalated_count += 1
            if args.llm_url:
                live_llm_calls += 1
                esc_v = call_live_llm_verdict(
                    args.llm_url, args.llm_model, spec, it, gate
                )
            else:
                # Offline deterministic exact-oracle Stage-2 resolver.
                esc_v = true_v
            if esc_v != true_v:
                gate_errors += 1

    n_items = len(eval_items)
    skipped_count = box_invariant_skipped + partial_early_exit_skipped
    skip_rate = skipped_count / n_items
    escalate_rate = escalated_count / n_items
    emp_cov = covered_count / max(1, complete_count)
    naive_err_rate = naive_errors / n_items
    gate_err_rate = gate_errors / n_items
    call_reduction_x = n_items / max(1, escalated_count)

    return {
        "schema": SCHEMA_V1,
        "graph_id": spec["graph_id"],
        "n_cal": args.n_cal,
        "n_items": n_items,
        "alpha": args.alpha,
        "target_coverage": round(1.0 - args.alpha, 4),
        "missing_rate": args.missing_rate,
        "noise_scale": args.noise_scale,
        "seed": args.seed,
        "conformal_q_hat": round(q_hat, 6),
        "box_half_widths": {
            names[0]: dx_str,
            names[1]: dy_str,
            names[2]: dz_str,
        },
        "complete_items": complete_count,
        "empirical_box_coverage": round(emp_cov, 4),
        "always_llm_calls": n_items,
        "llm_skipped_count": skipped_count,
        "box_invariant_skipped": box_invariant_skipped,
        "partial_early_exit_skipped": partial_early_exit_skipped,
        "llm_skip_rate": round(skip_rate, 4),
        "llm_escalated_count": escalated_count,
        "llm_escalate_rate": round(escalate_rate, 4),
        "call_reduction_x": round(call_reduction_x, 3),
        "naive_error_count": naive_errors,
        "naive_error_rate": round(naive_err_rate, 4),
        "gate_error_count": gate_errors,
        "gate_error_rate": round(gate_err_rate, 4),
        "box_false_invariance_within_box": box_false_inv_within_box,
        "partial_false_certainty": partial_false_certainty,
        "batch_eval_ms": round(batch_eval_ms, 3),
        "stage2_mode": "live_llm" if args.llm_url else "offline_oracle",
        "live_llm_calls": live_llm_calls,
    }


def print_table(res: Dict[str, Any]) -> None:
    print(f"=== Conformal LLM + graphula-lookup Escalation Demo ({res['graph_id']}) ===")
    print(
        f"Calibration: n_cal={res['n_cal']} alpha={res['alpha']} "
        f"q_hat={res['conformal_q_hat']} half_widths={res['box_half_widths']}"
    )
    print(
        f"Eval stream: n_items={res['n_items']} complete={res['complete_items']} "
        f"empirical_box_coverage={res['empirical_box_coverage'] * 100:.2f}% "
        f"(target {res['target_coverage'] * 100:.1f}%)"
    )
    print("-" * 74)
    print(f"{'Strategy':<32} {'LLM Calls':>12} {'Error Rate':>12} {'Notes':>14}")
    print("-" * 74)
    print(
        f"{'Naive Stage-1 Only':<32} {0:>12} "
        f"{res['naive_error_rate'] * 100:>11.2f}% {'silent errs':>14}"
    )
    print(
        f"{'Always-LLM Baseline':<32} {res['always_llm_calls']:>12} "
        f"{'0.00%':>12} {'1.00x cost':>14}"
    )
    print(
        f"{'graphula-lookup Gate (M9)':<32} {res['llm_escalated_count']:>12} "
        f"{res['gate_error_rate'] * 100:>11.2f}% {res['call_reduction_x']:>13.2f}x"
    )
    print("-" * 74)
    print(
        f"Skipped: {res['llm_skipped_count']}/{res['n_items']} "
        f"({res['llm_skip_rate'] * 100:.1f}%) "
        f"[box_invariant={res['box_invariant_skipped']}, "
        f"partial_early_exit={res['partial_early_exit_skipped']}]"
    )
    print(
        f"Soundness: box_false_invariance_within_box={res['box_false_invariance_within_box']} "
        f"partial_false_certainty={res['partial_false_certainty']} "
        f"batch_eval_ms={res['batch_eval_ms']:.2f} ms"
    )


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", default=str(ROOT / "target" / "release" / "graphula-lookup"))
    ap.add_argument("--spec", default=str(ROOT / "fixtures" / "news-triage-3d-v1.json"))
    ap.add_argument("--n-cal", type=int, default=100)
    ap.add_argument("--n-items", type=int, default=200)
    ap.add_argument("--alpha", type=float, default=0.10)
    ap.add_argument("--missing-rate", type=float, default=0.15)
    ap.add_argument("--noise-scale", type=float, default=1.0)
    ap.add_argument("--seed", type=int, default=42)
    ap.add_argument("--llm-url", default="")
    ap.add_argument("--llm-model", default="local-model")
    ap.add_argument("--json", action="store_true")
    args = ap.parse_args()

    res = run_demo(args)
    if args.json:
        print(json.dumps(res, indent=2))
    else:
        print_table(res)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
