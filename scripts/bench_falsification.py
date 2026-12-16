#!/usr/bin/env python3
"""Honest falsification benchmark for graphula-lookup vs. sqlite3 and scipy.spatial.cKDTree.

Tests both `fixtures/oblique-risk-atlas2d.json` and `fixtures/tiered-slo-atlas2d.json` at
N=100,000 and N=1,000,000 synthetic records generated with the exact SplitMix64 (0x20261215)
stream used by `graphula-lookup bench`:
  1. Build & query latency (SQLite PK/verdict-box/cliff-band vs. cKDTree vs. graphula-lookup)
  2. Cliff-violation rate on k=5 nearest neighbors (uniform queries + near-cliff queries)
  3. Partial-query early-exit rate (% determined when one axis is missing) with brute-force checks.
"""

from __future__ import annotations

import argparse
import json
import sqlite3
import subprocess
import sys
import time
from fractions import Fraction
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple

import numpy as np
from scipy.spatial import cKDTree

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "bindings" / "python"))
from graphula_lookup import NativeRegimeIndex, discover_ffi_library  # noqa: E402


def splitmix64_coords(n_records: int, n_queries: int) -> Tuple[np.ndarray, np.ndarray, np.ndarray, np.ndarray]:
    """Generate bit-for-bit identical [0, 100]^2 coordinates to Rust `run_benchmark` SplitMix64."""
    total_pairs = n_records + n_queries
    n_u64 = total_pairs * 2
    idx = np.arange(1, n_u64 + 1, dtype=np.uint64)
    with np.errstate(over="ignore"):
        z = np.uint64(0x2026_1215) + idx * np.uint64(0x9E37_79B9_7F4A_7C15)
        z = (z ^ (z >> np.uint64(30))) * np.uint64(0xBF58_476D_1CE4_E5B9)
        z = (z ^ (z >> np.uint64(27))) * np.uint64(0x94D0_49BB_1331_11EB)
        z = z ^ (z >> np.uint64(31))
    milli = (z % np.uint64(100_001)).astype(np.int64).reshape(total_pairs, 2)
    pts_milli = np.ascontiguousarray(milli[:n_records])
    q_milli = np.ascontiguousarray(milli[n_records:])
    pts = np.ascontiguousarray(pts_milli.astype(np.float64) / 1000.0)
    qs = np.ascontiguousarray(q_milli.astype(np.float64) / 1000.0)
    return pts, qs, pts_milli, q_milli


def classify_oblique_np(x: np.ndarray, y: np.ndarray) -> np.ndarray:
    score = 14.0 + 0.45 * x + 0.40 * y
    out = np.zeros(x.shape[0], dtype=np.int64)
    out[score >= 44.0] = 1
    out[score >= 64.0] = 2
    return out


def classify_tiered_slo_np(x: np.ndarray, y: np.ndarray) -> np.ndarray:
    # 0=healthy, 1=throttle, 2=escalate, 3=shed
    stress = 3.0 * x + 7.0 * y
    out = np.zeros(x.shape[0], dtype=np.int64)
    out[stress >= 240.0] = 1
    out[stress >= 450.0] = 2
    out[(stress >= 660.0) | (x >= 90.0) | (y >= 75.0)] = 3
    return out


def load_active_cliff_segments(atlas_path: Path) -> List[Tuple[float, float, float, float]]:
    data = json.loads(atlas_path.read_text(encoding="utf-8"))
    verdicts = {}
    for r in data["regimes"]:
        aw = r["outputs"]["verdict"]["at_witness"]
        verdicts[r["index"]] = aw.get("sym", str(aw.get("value", "")))
    segs: List[Tuple[float, float, float, float]] = []
    for adj in data.get("adjacencies", []):
        if verdicts[adj["left_regime"]] == verdicts[adj["right_regime"]]:
            continue
        p0, p1 = adj["edge"][0], adj["edge"][1]
        segs.append(
            (
                float(Fraction(str(p0["x"]))),
                float(Fraction(str(p0["y"]))),
                float(Fraction(str(p1["x"]))),
                float(Fraction(str(p1["y"]))),
            )
        )
    return segs


def cliff_dist_segments_np(
    x: np.ndarray, y: np.ndarray, segments: List[Tuple[float, float, float, float]]
) -> np.ndarray:
    best_sq = np.full(x.shape[0], np.inf, dtype=np.float64)
    for x0, y0, x1, y1 in segments:
        dx = x1 - x0
        dy = y1 - y0
        len_sq = dx * dx + dy * dy
        if len_sq <= 0.0:
            dsq = (x - x0) ** 2 + (y - y0) ** 2
        else:
            t = np.clip(((x - x0) * dx + (y - y0) * dy) / len_sq, 0.0, 1.0)
            px = x0 + t * dx
            py = y0 + t * dy
            dsq = (x - px) ** 2 + (y - py) ** 2
        best_sq = np.minimum(best_sq, dsq)
    return np.sqrt(best_sq)


def bench_ckdtree(
    pts: np.ndarray,
    labels: np.ndarray,
    q_uni: np.ndarray,
    q_near5: np.ndarray,
    q_near05: np.ndarray,
    cls_fn,
) -> Dict[str, Any]:
    t0 = time.perf_counter()
    tree = cKDTree(pts)
    build_ms = (time.perf_counter() - t0) * 1000.0

    def query_slice(qs: np.ndarray) -> Tuple[float, float, float]:
        t1 = time.perf_counter()
        _, idx = tree.query(qs, k=5)
        avg_us = ((time.perf_counter() - t1) * 1_000_000.0) / len(qs)
        ql = cls_fn(qs[:, 0], qs[:, 1])
        nl = labels[idx]
        any_v = float((nl != ql[:, None]).any(axis=1).mean())
        edge_v = float((nl != ql[:, None]).mean())
        return round(avg_us, 2), round(any_v, 4), round(edge_v, 4)

    uni_us, uni_any, uni_edge = query_slice(q_uni)
    n5_us, n5_any, n5_edge = query_slice(q_near5)
    n05_us, n05_any, n05_edge = query_slice(q_near05)

    return {
        "build_ms": round(build_ms, 2),
        "knn5_uni_avg_us": uni_us,
        "knn5_near5_avg_us": n5_us,
        "knn5_near05_avg_us": n05_us,
        "uni_query_violation_rate": uni_any,
        "uni_neighbor_violation_rate": uni_edge,
        "near5_query_violation_rate": n5_any,
        "near5_neighbor_violation_rate": n5_edge,
        "near05_query_violation_rate": n05_any,
        "near05_neighbor_violation_rate": n05_edge,
    }


def _sql_seg_dist_sq(x0: float, y0: float, x1: float, y1: float) -> str:
    dx = x1 - x0
    dy = y1 - y0
    wx = f"(x - {x0!r})"
    wy = f"(y - {y0!r})"
    ex = f"(x - {x1!r})"
    ey = f"(y - {y1!r})"
    if dx == 0.0:
        ylo, yhi = min(y0, y1), max(y0, y1)
        return (
            f"(CASE WHEN y < {ylo!r} THEN {wx}*{wx} + (y - {ylo!r})*(y - {ylo!r}) "
            f"WHEN y > {yhi!r} THEN {wx}*{wx} + (y - {yhi!r})*(y - {yhi!r}) "
            f"ELSE {wx}*{wx} END)"
        )
    if dy == 0.0:
        xlo, xhi = min(x0, x1), max(x0, x1)
        return (
            f"(CASE WHEN x < {xlo!r} THEN (x - {xlo!r})*(x - {xlo!r}) + {wy}*{wy} "
            f"WHEN x > {xhi!r} THEN (x - {xhi!r})*(x - {xhi!r}) + {wy}*{wy} "
            f"ELSE {wy}*{wy} END)"
        )
    len_sq = dx * dx + dy * dy
    dot = f"({wx}*{dx!r} + {wy}*{dy!r})"
    cross = f"({wx}*{dy!r} - {wy}*{dx!r})"
    return (
        f"(CASE WHEN {dot} <= 0.0 THEN {wx}*{wx} + {wy}*{wy} "
        f"WHEN {dot} >= {len_sq!r} THEN {ex}*{ex} + {ey}*{ey} "
        f"ELSE ({cross}*{cross}) / {len_sq!r} END)"
    )


def bench_sqlite(
    pts: np.ndarray,
    labels: np.ndarray,
    q_uni: np.ndarray,
    q_labels: np.ndarray,
    segments: List[Tuple[float, float, float, float]],
    expected_cb_hits: int,
    eps: float = 5.0,
) -> Dict[str, Any]:
    # Prepare materialized Python tuples outside build_ms so table/index build time reflects SQLite itself.
    rows = [(i, float(pts[i, 0]), float(pts[i, 1]), int(labels[i])) for i in range(len(pts))]

    con = sqlite3.connect(":memory:")
    t0 = time.perf_counter()
    con.execute(
        "CREATE TABLE recs (id INTEGER PRIMARY KEY, x REAL NOT NULL, y REAL NOT NULL, verdict INTEGER NOT NULL)"
    )
    con.executemany("INSERT INTO recs(id, x, y, verdict) VALUES (?, ?, ?, ?)", rows)
    con.execute("CREATE INDEX idx_xy ON recs(x, y)")
    con.execute("CREATE INDEX idx_vx ON recs(verdict, x, y)")
    con.commit()
    build_ms = (time.perf_counter() - t0) * 1000.0

    # 1. Exact primary-key lookup (where SQLite excels)
    pk_n = 500
    t_pk = time.perf_counter()
    for i in range(pk_n):
        rid = (i * 197) % len(pts)
        _ = con.execute("SELECT id, x, y, verdict FROM recs WHERE id = ?", (rid,)).fetchone()
    pk_avg_us = ((time.perf_counter() - t_pk) * 1_000_000.0) / pk_n

    # 2. Same-regime spatial window k=5 query using query coordinate's own ground-truth verdict
    knn_n = 200
    t_knn = time.perf_counter()
    for i in range(knn_n):
        qx, qy = float(q_uni[i, 0]), float(q_uni[i, 1])
        ql = int(q_labels[i])
        _ = con.execute(
            "SELECT id, x, y, ((x-?)*(x-?) + (y-?)*(y-?)) AS d2 "
            "FROM recs WHERE verdict = ? AND x BETWEEN ? AND ? AND y BETWEEN ? AND ? "
            "ORDER BY d2 LIMIT 5",
            (qx, qx, qy, qy, ql, qx - 10.0, qx + 10.0, qy - 10.0, qy + 10.0),
        ).fetchall()
    sqlite_knn_us = ((time.perf_counter() - t_knn) * 1_000_000.0) / knn_n

    # 3. Apples-to-apples closest-50 exact segment cliff-band query in SQL (full table scan + sort)
    cb_iters = 5
    eps_sq = eps * eps
    seg_exprs = [_sql_seg_dist_sq(x0, y0, x1, y1) for (x0, y0, x1, y1) in segments]
    min_d2 = f"MIN({', '.join(seg_exprs)})" if len(seg_exprs) > 1 else seg_exprs[0]
    where_terms = " OR ".join(f"({expr}) <= {eps_sq!r}" for expr in seg_exprs)
    sql_cb = f"SELECT id, {min_d2} AS d2 FROM recs WHERE {where_terms} ORDER BY d2 LIMIT 50"

    sqlite_cb_total = int(con.execute(f"SELECT COUNT(*) FROM recs WHERE {where_terms}").fetchone()[0])
    assert sqlite_cb_total == expected_cb_hits, (
        f"SQLite vs graphula-lookup cliff-band hit mismatch: {sqlite_cb_total} vs {expected_cb_hits}"
    )

    t_cb = time.perf_counter()
    for _ in range(cb_iters):
        _ = con.execute(sql_cb).fetchall()
    sqlite_cb_us = ((time.perf_counter() - t_cb) * 1_000_000.0) / cb_iters
    con.close()

    return {
        "build_ms": round(build_ms, 2),
        "pk_lookup_avg_us": round(pk_avg_us, 2),
        "verdict_box_knn5_avg_us": round(sqlite_knn_us, 2),
        "cliff_band_sorted50_avg_us": round(sqlite_cb_us, 2),
        "cliff_band_total_hits": sqlite_cb_total,
        "sample_counts": {"pk_n": pk_n, "knn_n": knn_n, "cb_iters": cb_iters},
    }


def run_rust_bench(binary: str, atlas_path: Path, n_records: int, n_queries: int, eps: str) -> Dict[str, Any]:
    proc = subprocess.run(
        [
            binary,
            "bench",
            "--atlas",
            str(atlas_path),
            "--n-records",
            str(n_records),
            "--n-queries",
            str(n_queries),
            "--eps",
            eps,
            "--json",
        ],
        capture_output=True,
        text=True,
        check=True,
    )
    return json.loads(proc.stdout)


def bench_python_native_ffi(
    lib_path: Path,
    atlas_path: Path,
    pts_milli: np.ndarray,
    q_uni_milli: np.ndarray,
    q_near5_milli: np.ndarray,
    q_near05_milli: np.ndarray,
) -> Dict[str, Any]:
    atlas_bytes = atlas_path.read_bytes()
    atlas_obj = json.loads(atlas_bytes.decode("utf-8"))
    verdict_by_regime: Dict[int, str] = {}
    for r in atlas_obj["regimes"]:
        aw = r["outputs"]["verdict"]["at_witness"]
        verdict_by_regime[int(r["index"])] = str(aw.get("sym", aw.get("value", "")))

    px_n = np.ascontiguousarray(pts_milli[:, 0], dtype=np.int64)
    py_n = np.ascontiguousarray(pts_milli[:, 1], dtype=np.int64)
    den_pts = np.full(len(pts_milli), 1000, dtype=np.int64)

    t0 = time.perf_counter()
    native = NativeRegimeIndex.from_rational_arrays(
        atlas_bytes, px_n, den_pts, py_n, den_pts, lib_path=lib_path
    )
    build_ms = (time.perf_counter() - t0) * 1000.0

    # Ground-truth exact atlas regime for every indexed record (outside timing loop)
    pt_reg_ids, _, _ = native.batch_locate_knn_raw_rat(px_n, den_pts, py_n, den_pts, k=0)
    pt_regs_np = np.ctypeslib.as_array(pt_reg_ids, shape=(len(pts_milli),)).copy()

    def query_slice(qm: np.ndarray) -> Tuple[float, int]:
        nq = len(qm)
        qx_n = np.ascontiguousarray(qm[:, 0], dtype=np.int64)
        qy_n = np.ascontiguousarray(qm[:, 1], dtype=np.int64)
        den_q = np.full(nq, 1000, dtype=np.int64)
        t1 = time.perf_counter()
        reg_ids, counts, nbrs = native.batch_locate_knn_raw_rat(
            qx_n, den_q, qy_n, den_q, k=5
        )
        avg_us = ((time.perf_counter() - t1) * 1_000_000.0) / max(1, nq)

        violations = 0
        for i in range(nq):
            q_reg = int(reg_ids[i])
            if q_reg < 0:
                continue
            qv = verdict_by_regime[q_reg]
            c = int(counts[i])
            base = i * 5
            for j in range(c):
                n_reg = int(pt_regs_np[int(nbrs[base + j].rec_idx)])
                if verdict_by_regime.get(n_reg) != qv:
                    violations += 1
        return round(avg_us, 3), violations

    try:
        uni_us, v_uni = query_slice(q_uni_milli)
        n5_us, v_n5 = query_slice(q_near5_milli)
        n05_us, v_n05 = query_slice(q_near05_milli)
    finally:
        native.close()

    total_v = v_uni + v_n5 + v_n05
    assert total_v == 0, f"unexpected native FFI cliff violations: {total_v}"
    return {
        "build_ms": round(build_ms, 2),
        "knn5_uni_avg_us": uni_us,
        "knn5_near5_avg_us": n5_us,
        "knn5_near05_avg_us": n05_us,
        "cliff_violations": total_v,
    }


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument(
        "--binary",
        default=str(ROOT / "target" / "release" / "graphula-lookup"),
        help="Path to compiled graphula-lookup release binary",
    )
    ap.add_argument(
        "--ffi-lib",
        default=None,
        help="Optional path to compiled libgraphula_lookup_ffi shared library",
    )
    ap.add_argument("--sizes", default="100000,1000000")
    ap.add_argument("--queries", type=int, default=5000)
    args = ap.parse_args()

    ffi_lib: Optional[Path] = None
    try:
        ffi_lib = discover_ffi_library(args.ffi_lib)
    except FileNotFoundError:
        ffi_lib = None

    sizes = [int(s.strip()) for s in args.sizes.split(",") if s.strip()]
    suites = [
        ("oblique_risk", ROOT / "fixtures" / "oblique-risk-atlas2d.json", classify_oblique_np),
        ("tiered_slo", ROOT / "fixtures" / "tiered-slo-atlas2d.json", classify_tiered_slo_np),
    ]

    report: Dict[str, Any] = {"suites": []}
    for n_rec in sizes:
        pts, q_uni, pts_milli, q_uni_milli = splitmix64_coords(n_rec, args.queries)
        for s_name, atlas_path, cls_fn in suites:
            segments = load_active_cliff_segments(atlas_path)
            labels = cls_fn(pts[:, 0], pts[:, 1])
            q_labels = cls_fn(q_uni[:, 0], q_uni[:, 1])
            q_cdist = cliff_dist_segments_np(q_uni[:, 0], q_uni[:, 1], segments)
            near5_mask = q_cdist <= 5.0
            near05_mask = q_cdist <= 0.5
            q_near5 = q_uni[near5_mask][: min(2000, int(near5_mask.sum()))]
            q_near05 = q_uni[near05_mask][: min(2000, int(near05_mask.sum()))]
            q_near5_milli = q_uni_milli[near5_mask][: min(2000, int(near5_mask.sum()))]
            q_near05_milli = q_uni_milli[near05_mask][: min(2000, int(near05_mask.sum()))]
            if len(q_near5) == 0:
                q_near5 = q_uni[:500]
                q_near5_milli = q_uni_milli[:500]
            if len(q_near05) == 0:
                q_near05 = q_near5
                q_near05_milli = q_near5_milli

            gl = run_rust_bench(args.binary, atlas_path, n_rec, args.queries, "5")
            assert gl["cliff_violations"] == 0, gl
            assert gl["partial_false_certainty"] == 0, gl

            kd = bench_ckdtree(pts, labels, q_uni, q_near5, q_near05, cls_fn)
            ffi_rep = (
                bench_python_native_ffi(
                    ffi_lib,
                    atlas_path,
                    pts_milli,
                    q_uni_milli,
                    q_near5_milli,
                    q_near05_milli,
                )
                if ffi_lib is not None
                else None
            )
            sq = bench_sqlite(
                pts,
                labels,
                q_uni,
                q_labels,
                segments,
                expected_cb_hits=int(gl["cliff_band_hits"]),
                eps=5.0,
            )

            entry: Dict[str, Any] = {
                "suite": s_name,
                "n_records": n_rec,
                "n_queries": args.queries,
                "sample_counts": {
                    "n_uni": len(q_uni),
                    "n_near5": len(q_near5),
                    "n_near05": len(q_near05),
                    "rust_cb_iters": 50,
                    "rust_cf_n": min(args.queries, 500),
                    "sqlite_pk_n": sq["sample_counts"]["pk_n"],
                    "sqlite_knn_n": sq["sample_counts"]["knn_n"],
                    "sqlite_cb_iters": sq["sample_counts"]["cb_iters"],
                },
                "graphula_lookup": gl,
                "scipy_ckdtree": kd,
                "sqlite3_indexed": sq,
            }
            if ffi_rep is not None:
                entry["python_ctypes_ffi"] = ffi_rep
            report["suites"].append(entry)

    print(json.dumps(report, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
