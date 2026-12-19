#!/usr/bin/env python3
"""Milestone M7 benchmark: diff-guided live policy updates, rare-bucket <1% k-NN,
and exact box-through-cliff extraction uncertainty verification.

Clean-room stdlib script (optional numpy/scipy for per-verdict cKDTree rebuild comparison).
"""

from __future__ import annotations

import argparse
import json
import pathlib
import random
import sys
import time
from fractions import Fraction
from typing import Any, Dict, List, Optional, Tuple

ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "bindings" / "python"))

from graphula_lookup import NativeCond3DIndex  # noqa: E402


def _make_rare_policy_pair(threshold_shift: int = 2) -> Tuple[Dict[str, Any], Dict[str, Any]]:
    v1_rules = [
        {
            "id": "rare_critical",
            "verdict": "critical",
            "when": "load >= 93 && err >= 92 && age >= 85",
        },
        {
            "id": "shed_load",
            "verdict": "shed",
            "when": "load >= 82",
        },
        {
            "id": "shed_age",
            "verdict": "shed",
            "when": "age >= 88",
        },
        {
            "id": "throttle_load",
            "verdict": "throttle",
            "when": "load >= 60",
        },
        {
            "id": "throttle_diag",
            "verdict": "throttle",
            "when": "load + err >= 115",
        },
    ]
    v2_rules = [
        {
            "id": "rare_critical",
            "verdict": "critical",
            "when": "load >= 93 && err >= 92 && age >= 85",
        },
        {
            "id": "shed_load",
            "verdict": "shed",
            "when": f"load >= {82 - threshold_shift}",
        },
        {
            "id": "shed_age",
            "verdict": "shed",
            "when": "age >= 88",
        },
        {
            "id": "throttle_load",
            "verdict": "throttle",
            "when": "load >= 60",
        },
        {
            "id": "throttle_diag",
            "verdict": "throttle",
            "when": "load + err >= 115",
        },
    ]
    common = {
        "schema": "graphula-lookup.cond3d/v1",
        "output": "verdict",
        "axis_x": {"name": "load", "min": "0", "max": "100"},
        "axis_y": {"name": "err", "min": "0", "max": "100"},
        "axis_z": {"name": "age", "min": "0", "max": "100"},
        "default": "healthy",
    }
    v1 = {**common, "graph_id": "m7-rare-v1", "rules": v1_rules}
    v2 = {**common, "graph_id": "m7-rare-v2", "rules": v2_rules}
    return v1, v2


def _eval_rare_verdict(spec: Dict[str, Any], x: Any, y: Any, z: Any) -> str:
    # Matches _make_rare_policy_pair exact semantics for synthetic verification
    if isinstance(x, Fraction):
        shed_t: Any = Fraction(80) if spec["graph_id"] == "m7-rare-v2" else Fraction(82)
        if x >= 93 and y >= 92 and z >= 85:
            return "critical"
        if x >= shed_t or z >= 88:
            return "shed"
        if x >= 60 or (x + y) >= 115:
            return "throttle"
        return "healthy"
    shed_f = 80.0 if spec["graph_id"] == "m7-rare-v2" else 82.0
    if x >= 93.0 and y >= 92.0 and z >= 85.0:
        return "critical"
    if x >= shed_f or z >= 88.0:
        return "shed"
    if x >= 60.0 or (x + y) >= 115.0:
        return "throttle"
    return "healthy"


def _bench_news_diff_update() -> Dict[str, Any]:
    v1_bytes = (ROOT / "fixtures" / "news-triage-3d-v1.json").read_bytes()
    v2_bytes = (ROOT / "fixtures" / "news-triage-3d-v2.json").read_bytes()
    rows = [
        json.loads(line)
        for line in (ROOT / "fixtures" / "news-triage-3d-records.jsonl")
        .read_text(encoding="utf-8")
        .splitlines()
        if line.strip()
    ]
    fx = [Fraction(str(r["source_trust"])) for r in rows]
    fy = [Fraction(str(r["velocity"])) for r in rows]
    fz = [Fraction(str(r["age_hours"])) for r in rows]
    xn = [f.numerator for f in fx]
    xd = [f.denominator for f in fx]
    yn = [f.numerator for f in fy]
    yd = [f.denominator for f in fy]
    zn = [f.numerator for f in fz]
    zd = [f.denominator for f in fz]

    with NativeCond3DIndex.from_rational_arrays(v1_bytes, xn, xd, yn, yd, zn, zd) as inc:
        t0 = time.perf_counter()
        rep = inc.update_spec(v2_bytes)
        inc_ms = (time.perf_counter() - t0) * 1000.0

        t1 = time.perf_counter()
        fresh = NativeCond3DIndex.from_rational_arrays(v2_bytes, xn, xd, yn, yd, zn, zd)
        full_ms = (time.perf_counter() - t1) * 1000.0
        try:
            va, ca, na = inc.batch_locate_knn_raw_rat(xn, xd, yn, yd, zn, zd, k=5)
            vb, cb, nb = fresh.batch_locate_knn_raw_rat(xn, xd, yn, yd, zn, zd, k=5)
            mismatches = 0
            for i in range(len(rows)):
                if int(va[i]) != int(vb[i]) or int(ca[i]) != int(cb[i]):
                    mismatches += 1
                    continue
                for s in range(int(ca[i])):
                    if int(na[i * 5 + s].rec_idx) != int(nb[i * 5 + s].rec_idx):
                        mismatches += 1
                        break
        finally:
            fresh.close()

    return {
        "n_records": len(rows),
        "full_build_ms": round(full_ms, 4),
        "incremental_update_ms": round(inc_ms, 4),
        "records_flipped": rep["records_flipped"],
        "cells_skipped_locked": rep["cells_skipped_locked"],
        "cells_total": rep["cells_total"],
        "buckets_reused": rep["buckets_reused"],
        "buckets_total": rep["buckets_total"],
        "parity_mismatches": mismatches,
    }


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--n-records", type=int, default=100_000)
    ap.add_argument("--n-queries", type=int, default=2_000)
    ap.add_argument("--json-out", type=pathlib.Path, default=None)
    args = ap.parse_args()

    rng = random.Random(20261218)
    n = args.n_records
    q = args.n_queries

    v1_spec, v2_spec = _make_rare_policy_pair(threshold_shift=2)
    v1_bytes = json.dumps(v1_spec).encode("utf-8")
    v2_bytes = json.dumps(v2_spec).encode("utf-8")

    # Deterministic integer coordinates in [0, 100] (scale 10 => tenths)
    # Seed 80 records explicitly inside rare "critical" chamber (< 1% for N >= 10,000)
    xs_i: List[int] = []
    ys_i: List[int] = []
    zs_i: List[int] = []
    rare_target = min(80, max(10, n // 500))
    for _ in range(rare_target):
        xs_i.append(rng.randint(931, 999))
        ys_i.append(rng.randint(921, 999))
        zs_i.append(rng.randint(851, 999))
    while len(xs_i) < n:
        x = rng.randint(0, 1000)
        y = rng.randint(0, 1000)
        z = rng.randint(0, 1000)
        if x >= 930 and y >= 920 and z >= 850:
            x = rng.randint(0, 920)
        xs_i.append(x)
        ys_i.append(y)
        zs_i.append(z)
    dens = [10] * n

    # Optional SciPy cKDTree baseline (per-verdict rebuild)
    scipy_rebuild_ms: Optional[float] = None
    try:
        import numpy as np  # type: ignore
        from scipy.spatial import cKDTree  # type: ignore

        pts_np = np.column_stack(
            [np.asarray(xs_i, dtype=np.float64) / 10.0,
             np.asarray(ys_i, dtype=np.float64) / 10.0,
             np.asarray(zs_i, dtype=np.float64) / 10.0]
        )
        t_sp0 = time.perf_counter()
        x_a, y_a, z_a = pts_np[:, 0], pts_np[:, 1], pts_np[:, 2]
        crit = (x_a >= 93.0) & (y_a >= 92.0) & (z_a >= 85.0)
        shed = (~crit) & ((x_a >= 80.0) | (z_a >= 88.0))
        thr = (~crit) & (~shed) & ((x_a >= 60.0) | ((x_a + y_a) >= 115.0))
        hlth = (~crit) & (~shed) & (~thr)
        _trees = [cKDTree(pts_np[m]) for m in (crit, shed, thr, hlth) if np.any(m)]
        scipy_rebuild_ms = (time.perf_counter() - t_sp0) * 1000.0
    except Exception:
        scipy_rebuild_ms = None

    # Benchmark A: diff-guided live policy update vs full build
    t_fb0 = time.perf_counter()
    fresh_v2 = NativeCond3DIndex.from_rational_arrays(v2_bytes, xs_i, dens, ys_i, dens, zs_i, dens)
    full_build_ms = (time.perf_counter() - t_fb0) * 1000.0

    with NativeCond3DIndex.from_rational_arrays(v1_bytes, xs_i, dens, ys_i, dens, zs_i, dens) as inc_idx:
        t_inc0 = time.perf_counter()
        upd_rep = inc_idx.update_spec(v2_bytes)
        inc_update_ms = (time.perf_counter() - t_inc0) * 1000.0

        # Parity check over 500 verification queries
        v_n = 500
        vx = [rng.randint(0, 1000) for _ in range(v_n)]
        vy = [rng.randint(0, 1000) for _ in range(v_n)]
        vz = [rng.randint(0, 1000) for _ in range(v_n)]
        vd = [10] * v_n
        va, ca, na = inc_idx.batch_locate_knn_raw_rat(vx, vd, vy, vd, vz, vd, k=5)
        vb, cb, nb = fresh_v2.batch_locate_knn_raw_rat(vx, vd, vy, vd, vz, vd, k=5)
        parity_mismatches = 0
        for i in range(v_n):
            if int(va[i]) != int(vb[i]) or int(ca[i]) != int(cb[i]):
                parity_mismatches += 1
                continue
            for s in range(int(ca[i])):
                if int(na[i * 5 + s].rec_idx) != int(nb[i * 5 + s].rec_idx):
                    parity_mismatches += 1
                    break

        # Benchmark B: rare-bucket (< 1% selectivity) k-NN latency
        rq = min(500, q)
        rx = [rng.randint(931, 999) for _ in range(rq)]
        ry = [rng.randint(921, 999) for _ in range(rq)]
        rz = [rng.randint(851, 999) for _ in range(rq)]
        rd = [10] * rq
        t_rb0 = time.perf_counter()
        rv, rc, rn = inc_idx.batch_locate_knn_raw_rat(rx, rd, ry, rd, rz, rd, k=5)
        rare_knn5_avg_us = ((time.perf_counter() - t_rb0) * 1e6) / rq
        rare_violations = 0
        for i in range(rq):
            for s in range(int(rc[i])):
                r_idx = int(rn[i * 5 + s].rec_idx)
                got_v = _eval_rare_verdict(
                    v2_spec,
                    Fraction(xs_i[r_idx], 10),
                    Fraction(ys_i[r_idx], 10),
                    Fraction(zs_i[r_idx], 10),
                )
                if got_v != "critical":
                    rare_violations += 1

        # Benchmark C: box-through-cliff extraction uncertainty (+/-1%, +/-3%, +/-5%)
        box_results: Dict[str, Any] = {}
        total_false_invariance = 0
        q_centers = [
            (
                Fraction(rng.randint(50, 950), 10),
                Fraction(rng.randint(50, 950), 10),
                Fraction(rng.randint(50, 950), 10),
            )
            for _ in range(q)
        ]
        for pct in (1, 3, 5):
            r = Fraction(pct)
            invariants = 0
            false_inv = 0
            center_errors_prevented = 0
            t_bx0 = time.perf_counter()
            for cx, cy, cz in q_centers:
                x0 = max(Fraction(0), cx - r)
                x1 = min(Fraction(100), cx + r)
                y0 = max(Fraction(0), cy - r)
                y1 = min(Fraction(100), cy + r)
                z0 = max(Fraction(0), cz - r)
                z1 = min(Fraction(100), cz + r)
                rep = inc_idx.box_query(
                    f"{x0.numerator}/{x0.denominator}",
                    f"{x1.numerator}/{x1.denominator}",
                    f"{y0.numerator}/{y0.denominator}",
                    f"{y1.numerator}/{y1.denominator}",
                    f"{z0.numerator}/{z0.denominator}",
                    f"{z1.numerator}/{z1.denominator}",
                )
                # Verify 27-point grid inside box using exact Fractions
                grid_vs = set()
                for ix in (x0, (x0 + x1) / 2, x1):
                    for iy in (y0, (y0 + y1) / 2, y1):
                        for iz in (z0, (z0 + z1) / 2, z1):
                            grid_vs.add(_eval_rare_verdict(v2_spec, ix, iy, iz))
                if rep["invariant"]:
                    invariants += 1
                    if len(grid_vs) > 1 or rep["verdict"] not in grid_vs:
                        false_inv += 1
                else:
                    if len(grid_vs) > 1:
                        center_errors_prevented += 1
            box_avg_us = ((time.perf_counter() - t_bx0) * 1e6) / q
            total_false_invariance += false_inv
            box_results[f"pm_{pct}pct"] = {
                "n_queries": q,
                "invariant_count": invariants,
                "invariant_skip_rate": round(invariants / q, 6),
                "escalated_count": q - invariants,
                "cliff_crossings_caught": center_errors_prevented,
                "false_invariance_count": false_inv,
                "box_query_avg_us": round(box_avg_us, 3),
            }
    fresh_v2.close()

    news_check = _bench_news_diff_update()
    speedup = (full_build_ms / inc_update_ms) if inc_update_ms > 0 else 0.0
    cells_locked_pct = (
        (upd_rep["cells_skipped_locked"] / upd_rep["cells_total"]) * 100.0
        if upd_rep["cells_total"] > 0
        else 0.0
    )
    recs_locked_pct = (
        (upd_rep["records_skipped_locked"] / upd_rep["n_records"]) * 100.0
        if upd_rep["n_records"] > 0
        else 0.0
    )

    out = {
        "schema": "graphula-lookup.bench-m7/v1",
        "n_records": n,
        "n_queries": q,
        "rare_bucket_count": rare_target,
        "rare_bucket_share_pct": round(rare_target * 100.0 / n, 4),
        "live_policy_update": {
            "full_build_ms": round(full_build_ms, 4),
            "incremental_update_ms": round(inc_update_ms, 4),
            "speedup_vs_full_build": round(speedup, 2),
            "scipy_ckdtree_per_verdict_rebuild_ms": (
                round(scipy_rebuild_ms, 4) if scipy_rebuild_ms is not None else None
            ),
            "cells_total": upd_rep["cells_total"],
            "cells_skipped_locked": upd_rep["cells_skipped_locked"],
            "cells_skipped_locked_pct": round(cells_locked_pct, 2),
            "records_skipped_locked": upd_rep["records_skipped_locked"],
            "records_skipped_locked_pct": round(recs_locked_pct, 2),
            "records_reclassified": upd_rep["records_reclassified"],
            "records_flipped": upd_rep["records_flipped"],
            "buckets_total": upd_rep["buckets_total"],
            "buckets_reused": upd_rep["buckets_reused"],
            "buckets_rebuilt": upd_rep["buckets_rebuilt"],
            "parity_mismatches": parity_mismatches,
        },
        "rare_bucket_knn5": {
            "n_queries": rq,
            "rare_bucket_records": rare_target,
            "avg_us": round(rare_knn5_avg_us, 3),
            "cliff_violations": rare_violations,
        },
        "box_uncertainty": box_results,
        "false_invariance_count": total_false_invariance,
        "news_fixture_update_check": news_check,
    }

    if args.json_out is not None:
        args.json_out.parent.mkdir(parents=True, exist_ok=True)
        args.json_out.write_text(json.dumps(out, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(out, indent=2))


if __name__ == "__main__":
    main()
