#!/usr/bin/env python3
"""Real-world non-synthetic benchmark: graphula-lookup vs. DuckDB, SQLite, and cKDTree.

Supports:
  --dataset covtype        UCI Forest Covertype (581,012 USFS observations, 3D exact integers:
                           Elevation, Slope, Horizontal_Distance_To_Fire_Points)
  --dataset breast-cancer  Bundled sklearn Wisconsin Diagnostic Breast Cancer (569 rows,
                           integer-scaled offline smoke mode)
"""

from __future__ import annotations

import argparse
import json
import sqlite3
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass
from fractions import Fraction
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional, Sequence, Tuple

import numpy as np
from scipy.spatial import cKDTree

try:
    import duckdb  # type: ignore
except ImportError:  # pragma: no cover
    duckdb = None

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "bindings" / "python"))
from graphula_lookup import NativeCond3DIndex, NativeRegimeIndex, discover_ffi_library  # noqa: E402

VERDICT_NAMES = ("low", "moderate", "elevated", "critical")
VERDICT_TO_ID = {name: i for i, name in enumerate(VERDICT_NAMES)}


@dataclass(frozen=True)
class DatasetBundle:
    name: str
    source_desc: str
    axis_names: Tuple[str, str, str]
    domain: Tuple[Tuple[int, int], Tuple[int, int], Tuple[int, int]]
    pts: np.ndarray  # shape (N, 3), dtype int64
    spec_v1: Dict[str, Any]
    spec_v2: Dict[str, Any]
    rules_2d_csv: str
    eps_2d: int
    box_half_3d: Tuple[int, int, int]
    eval_v1_np: Callable[[np.ndarray, np.ndarray, np.ndarray], np.ndarray]
    eval_v2_np: Callable[[np.ndarray, np.ndarray, np.ndarray], np.ndarray]
    sql_v1_expr: str
    sql_v2_expr: str


def _make_covtype_bundle(data_dir: Optional[str], max_records: Optional[int]) -> DatasetBundle:
    from sklearn.datasets import fetch_covtype

    if not data_dir:
        raise ValueError("--data-dir is required for --dataset covtype")
    ds = fetch_covtype(data_home=data_dir, download_if_missing=False)
    raw = ds.data
    if max_records is not None:
        raw = raw[:max_records]
    pts = np.ascontiguousarray(raw[:, [0, 2, 9]].astype(np.int64))
    assert np.all(pts == raw[:, [0, 2, 9]]), "covtype axes must be exact integers"

    axis_names = ("elevation", "slope", "fire_dist")
    domain = ((1850, 3900), (0, 70), (0, 7200))

    spec_v1 = {
        "schema": "graphula-lookup.cond3d/v1",
        "graph_id": "covtype-3d-fire-v1",
        "output": "verdict",
        "axis_x": {"name": "elevation", "min": "1850", "max": "3900"},
        "axis_y": {"name": "slope", "min": "0", "max": "70"},
        "axis_z": {"name": "fire_dist", "min": "0", "max": "7200"},
        "default": "low",
        "rules": [
            {"id": "crit_alpine", "verdict": "critical", "when": "elevation >= 3400"},
            {"id": "crit_fire_prox", "verdict": "critical", "when": "fire_dist <= 400"},
            {"id": "crit_coupled", "verdict": "critical", "when": "4*elevation + 60*slope - fire_dist >= 13200"},
            {"id": "elev_coupled", "verdict": "elevated", "when": "2*elevation + 40*slope - fire_dist >= 5400"},
            {"id": "mod_terrain", "verdict": "moderate", "when": "elevation + 25*slope >= 3200"},
        ],
    }
    spec_v2 = {
        "schema": "graphula-lookup.cond3d/v1",
        "graph_id": "covtype-3d-fire-v2",
        "output": "verdict",
        "axis_x": {"name": "elevation", "min": "1850", "max": "3900"},
        "axis_y": {"name": "slope", "min": "0", "max": "70"},
        "axis_z": {"name": "fire_dist", "min": "0", "max": "7200"},
        "default": "low",
        "rules": [
            {"id": "crit_alpine", "verdict": "critical", "when": "elevation >= 3320"},
            {"id": "crit_fire_prox", "verdict": "critical", "when": "fire_dist <= 550"},
            {"id": "crit_coupled", "verdict": "critical", "when": "4*elevation + 60*slope - fire_dist >= 12700"},
            {"id": "elev_coupled", "verdict": "elevated", "when": "2*elevation + 40*slope - fire_dist >= 5000"},
            {"id": "mod_terrain", "verdict": "moderate", "when": "elevation + 25*slope >= 3120"},
        ],
    }

    def eval_np(x: np.ndarray, y: np.ndarray, z: np.ndarray, t_e: int, t_f: int, t_c3: int, t_c2: int, t_m: int) -> np.ndarray:
        out = np.zeros(len(x), dtype=np.int64)
        out[x + 25 * y >= t_m] = VERDICT_TO_ID["moderate"]
        out[2 * x + 40 * y - z >= t_c2] = VERDICT_TO_ID["elevated"]
        crit = (x >= t_e) | (z <= t_f) | (4 * x + 60 * y - z >= t_c3)
        out[crit] = VERDICT_TO_ID["critical"]
        return out

    def sql_case(t_e: int, t_f: int, t_c3: int, t_c2: int, t_m: int) -> str:
        return (
            f"(CASE WHEN x >= {t_e} OR z <= {t_f} OR (4*x + 60*y - z) >= {t_c3} THEN 3 "
            f"WHEN (2*x + 40*y - z) >= {t_c2} THEN 2 "
            f"WHEN (x + 25*y) >= {t_m} THEN 1 ELSE 0 END)"
        )

    rules_2d = "\n".join(
        [
            "# graph_id=covtype-2d-terrain-v1",
            "# axis_x=elevation:1850..3900",
            "# axis_y=slope:0..70",
            "# default=low",
            "rule_id,verdict,expr",
            "r1,critical,elevation >= 3400",
            "r2,elevated,elevation + 25*slope >= 3350",
            "r3,moderate,elevation + 20*slope >= 3100",
            "",
        ]
    )

    return DatasetBundle(
        name="covtype",
        source_desc="UCI Forest Covertype (USFS, clean-room public)",
        axis_names=axis_names,
        domain=domain,
        pts=pts,
        spec_v1=spec_v1,
        spec_v2=spec_v2,
        rules_2d_csv=rules_2d,
        eps_2d=12,
        box_half_3d=(250, 20, 800),
        eval_v1_np=lambda x, y, z: eval_np(x, y, z, 3400, 400, 13200, 5400, 3200),
        eval_v2_np=lambda x, y, z: eval_np(x, y, z, 3320, 550, 12700, 5000, 3120),
        sql_v1_expr=sql_case(3400, 400, 13200, 5400, 3200),
        sql_v2_expr=sql_case(3320, 550, 12700, 5000, 3120),
    )


def _make_breast_cancer_bundle(max_records: Optional[int]) -> DatasetBundle:
    from sklearn.datasets import load_breast_cancer

    bc = load_breast_cancer()
    raw = bc.data
    if max_records is not None:
        raw = raw[:max_records]
    pts = np.column_stack(
        [
            np.round(raw[:, 0] * 100.0),
            np.round(raw[:, 1] * 100.0),
            np.round(raw[:, 2] * 10.0),
        ]
    ).astype(np.int64)
    pts = np.ascontiguousarray(pts)

    axis_names = ("radius_x100", "texture_x100", "perim_x10")
    domain = ((600, 3000), (900, 4100), (400, 2000))

    spec_v1 = {
        "schema": "graphula-lookup.cond3d/v1",
        "graph_id": "bc-3d-v1",
        "output": "verdict",
        "axis_x": {"name": "radius_x100", "min": "600", "max": "3000"},
        "axis_y": {"name": "texture_x100", "min": "900", "max": "4100"},
        "axis_z": {"name": "perim_x10", "min": "400", "max": "2000"},
        "default": "low",
        "rules": [
            {"id": "crit_rad", "verdict": "critical", "when": "radius_x100 >= 1950"},
            {"id": "crit_perim", "verdict": "critical", "when": "perim_x10 >= 1300"},
            {"id": "crit_mix", "verdict": "critical", "when": "2*radius_x100 + texture_x100 + perim_x10 >= 6200"},
            {"id": "elev_mix", "verdict": "elevated", "when": "radius_x100 + texture_x100 + perim_x10 >= 4100"},
            {"id": "mod_tx", "verdict": "moderate", "when": "radius_x100 + texture_x100 >= 3100"},
        ],
    }
    spec_v2 = {
        "schema": "graphula-lookup.cond3d/v1",
        "graph_id": "bc-3d-v2",
        "output": "verdict",
        "axis_x": {"name": "radius_x100", "min": "600", "max": "3000"},
        "axis_y": {"name": "texture_x100", "min": "900", "max": "4100"},
        "axis_z": {"name": "perim_x10", "min": "400", "max": "2000"},
        "default": "low",
        "rules": [
            {"id": "crit_rad", "verdict": "critical", "when": "radius_x100 >= 1820"},
            {"id": "crit_perim", "verdict": "critical", "when": "perim_x10 >= 1200"},
            {"id": "crit_mix", "verdict": "critical", "when": "2*radius_x100 + texture_x100 + perim_x10 >= 5800"},
            {"id": "elev_mix", "verdict": "elevated", "when": "radius_x100 + texture_x100 + perim_x10 >= 3900"},
            {"id": "mod_tx", "verdict": "moderate", "when": "radius_x100 + texture_x100 >= 2950"},
        ],
    }

    def eval_np(x: np.ndarray, y: np.ndarray, z: np.ndarray, t_r: int, t_p: int, t_c3: int, t_e: int, t_m: int) -> np.ndarray:
        out = np.zeros(len(x), dtype=np.int64)
        out[x + y >= t_m] = VERDICT_TO_ID["moderate"]
        out[x + y + z >= t_e] = VERDICT_TO_ID["elevated"]
        crit = (x >= t_r) | (z >= t_p) | (2 * x + y + z >= t_c3)
        out[crit] = VERDICT_TO_ID["critical"]
        return out

    def sql_case(t_r: int, t_p: int, t_c3: int, t_e: int, t_m: int) -> str:
        return (
            f"(CASE WHEN x >= {t_r} OR z >= {t_p} OR (2*x + y + z) >= {t_c3} THEN 3 "
            f"WHEN (x + y + z) >= {t_e} THEN 2 "
            f"WHEN (x + y) >= {t_m} THEN 1 ELSE 0 END)"
        )

    rules_2d = "\n".join(
        [
            "# graph_id=bc-2d-v1",
            "# axis_x=radius_x100:600..3000",
            "# axis_y=texture_x100:900..4100",
            "# default=low",
            "rule_id,verdict,expr",
            "r1,critical,radius_x100 >= 1950",
            "r2,elevated,radius_x100 + texture_x100 >= 3400",
            "r3,moderate,radius_x100 + texture_x100 >= 3000",
            "",
        ]
    )

    return DatasetBundle(
        name="breast-cancer",
        source_desc="sklearn Wisconsin Breast Cancer (bundled offline smoke dataset)",
        axis_names=axis_names,
        domain=domain,
        pts=pts,
        spec_v1=spec_v1,
        spec_v2=spec_v2,
        rules_2d_csv=rules_2d,
        eps_2d=50,
        box_half_3d=(400, 600, 400),
        eval_v1_np=lambda x, y, z: eval_np(x, y, z, 1950, 1300, 6200, 4100, 3100),
        eval_v2_np=lambda x, y, z: eval_np(x, y, z, 1820, 1200, 5800, 3900, 2950),
        sql_v1_expr=sql_case(1950, 1300, 6200, 4100, 3100),
        sql_v2_expr=sql_case(1820, 1200, 5800, 3900, 2950),
    )


def build_near_cliff_queries(pts_src: np.ndarray, bundle: DatasetBundle, n_near: int) -> Tuple[np.ndarray, np.ndarray]:
    """Perturb real records around policy boundary thresholds or cross-verdict pairs."""
    (xlo, xhi), (ylo, yhi), (zlo, zhi) = bundle.domain
    rng = np.random.default_rng(20261217)
    idx = np.linspace(0, len(pts_src) - 1, num=min(len(pts_src), n_near * 4), dtype=np.int64)
    cand = pts_src[idx].copy()
    # Select points closest to the middle elevation/fire bands or jitter along axes
    jit = rng.integers(-60, 61, size=(len(cand), 3), dtype=np.int64)
    # Emphasize small slope & z nudges near boundaries
    cand[:, 0] = np.clip(cand[:, 0] + jit[:, 0], xlo, xhi)
    cand[:, 1] = np.clip(cand[:, 1] + (jit[:, 1] // 6), ylo, yhi)
    cand[:, 2] = np.clip(cand[:, 2] + jit[:, 2] * 3, zlo, zhi)
    # Include deterministic near-cliff slices across real elevations/slopes if covtype
    if bundle.name == "covtype":
        m = min(len(cand), n_near)
        for i in range(0, m, 3):
            cand[i, 0] = 3398 + (i % 5)
        for i in range(1, m, 3):
            cand[i, 2] = 398 + (i % 5)
    qs = np.ascontiguousarray(cand[:n_near])
    q_labels = bundle.eval_v1_np(qs[:, 0], qs[:, 1], qs[:, 2])
    return qs, q_labels


def load_active_cliff_segments(atlas_obj: Dict[str, Any]) -> List[Tuple[float, float, float, float]]:
    verdicts = {}
    for r in atlas_obj["regimes"]:
        aw = r["outputs"]["verdict"]["at_witness"]
        verdicts[r["index"]] = aw.get("sym", str(aw.get("value", "")))
    segs: List[Tuple[float, float, float, float]] = []
    for adj in atlas_obj.get("adjacencies", []):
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


def _sql_seg_dist_sq(x0: float, y0: float, x1: float, y1: float) -> str:
    dx = x1 - x0
    dy = y1 - y0
    wx = f"(CAST(x AS DOUBLE) - {x0!r})"
    wy = f"(CAST(y AS DOUBLE) - {y0!r})"
    ex = f"(CAST(x AS DOUBLE) - {x1!r})"
    ey = f"(CAST(y AS DOUBLE) - {y1!r})"
    if dx == 0.0:
        ylo, yhi = min(y0, y1), max(y0, y1)
        return (
            f"(CASE WHEN y < {ylo!r} THEN {wx}*{wx} + (CAST(y AS DOUBLE) - {ylo!r})*(CAST(y AS DOUBLE) - {ylo!r}) "
            f"WHEN y > {yhi!r} THEN {wx}*{wx} + (CAST(y AS DOUBLE) - {yhi!r})*(CAST(y AS DOUBLE) - {yhi!r}) "
            f"ELSE {wx}*{wx} END)"
        )
    if dy == 0.0:
        xlo, xhi = min(x0, x1), max(x0, x1)
        return (
            f"(CASE WHEN x < {xlo!r} THEN (CAST(x AS DOUBLE) - {xlo!r})*(CAST(x AS DOUBLE) - {xlo!r}) + {wy}*{wy} "
            f"WHEN x > {xhi!r} THEN (CAST(x AS DOUBLE) - {xhi!r})*(CAST(x AS DOUBLE) - {xhi!r}) + {wy}*{wy} "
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


def bench_graphula_3d(
    lib_path: Path,
    binary: str,
    spec_v1_bytes: bytes,
    spec_v2_bytes: bytes,
    spec_v1_path: Path,
    spec_v2_path: Path,
    recs_jsonl_path: Path,
    recs_jsonl_bytes: bytes,
    pts: np.ndarray,
    labels_v1: np.ndarray,
    q_uni: np.ndarray,
    q_uni_lbl: np.ndarray,
    q_near: np.ndarray,
    q_near_lbl: np.ndarray,
) -> Dict[str, Any]:
    n = len(pts)
    den = np.ones(n, dtype=np.int64)
    px = np.ascontiguousarray(pts[:, 0], dtype=np.int64)
    py = np.ascontiguousarray(pts[:, 1], dtype=np.int64)
    pz = np.ascontiguousarray(pts[:, 2], dtype=np.int64)

    t0 = time.perf_counter()
    native = NativeCond3DIndex.from_rational_arrays(spec_v1_bytes, px, den, py, den, pz, den, lib_path=lib_path)
    build_ms = (time.perf_counter() - t0) * 1000.0

    # Verify exact 1-to-1 parity between Rust FastSpec3D verdict IDs and NumPy ground truth across all N rows.
    pt_vids_c, _, _ = native.batch_locate_knn_raw_rat(px, den, py, den, pz, den, k=0)
    pt_vids_np = np.ctypeslib.as_array(pt_vids_c, shape=(n,)).copy()
    rust_to_np: Dict[int, int] = {}
    for rv, nv in zip(pt_vids_np.tolist(), labels_v1.tolist()):
        prev = rust_to_np.get(rv)
        if prev is None:
            rust_to_np[rv] = nv
        else:
            assert prev == nv, f"Rust verdict ID {rv} mapped to both {prev} and {nv}"

    def query_slice(qs: np.ndarray, ql: np.ndarray) -> Tuple[float, int]:
        nq = len(qs)
        qx = np.ascontiguousarray(qs[:, 0], dtype=np.int64)
        qy = np.ascontiguousarray(qs[:, 1], dtype=np.int64)
        qz = np.ascontiguousarray(qs[:, 2], dtype=np.int64)
        qden = np.ones(nq, dtype=np.int64)
        t1 = time.perf_counter()
        vids, cnts, nbrs = native.batch_locate_knn_raw_rat(qx, qden, qy, qden, qz, qden, k=5)
        avg_us = ((time.perf_counter() - t1) * 1_000_000.0) / max(1, nq)

        violations = 0
        for i in range(nq):
            qv = int(vids[i])
            assert qv >= 0, f"real point unexpectedly outside domain: {qs[i].tolist()}"
            assert rust_to_np[qv] == int(ql[i]), (
                f"Rust vs NumPy query verdict mismatch at {qs[i].tolist()}: {rust_to_np[qv]} != {int(ql[i])}"
            )
            c = int(cnts[i])
            base = i * 5
            for j in range(c):
                nv = int(pt_vids_np[int(nbrs[base + j].rec_idx)])
                if nv != qv:
                    violations += 1
        return round(avg_us, 3), violations

    try:
        uni_us, v_uni = query_slice(q_uni, q_uni_lbl)
        near_us, v_near = query_slice(q_near, q_near_lbl)
    finally:
        native.close()
    assert v_uni + v_near == 0, f"graphula-lookup 3D reported {v_uni + v_near} cliff violations"

    t_diff_arr = time.perf_counter()
    diff_arr = NativeCond3DIndex.cond3d_diff_rational_arrays(
        spec_v1_bytes, spec_v2_bytes, px, den, py, den, pz, den, eps="15", limit=10
    )
    diff_arr_ms = (time.perf_counter() - t_diff_arr) * 1000.0

    t_diff_ffi = time.perf_counter()
    diff_ffi = NativeCond3DIndex.cond3d_diff_bytes(
        spec_v1_bytes, spec_v2_bytes, recs_jsonl_bytes, eps="15", limit=10
    )
    diff_ffi_ms = (time.perf_counter() - t_diff_ffi) * 1000.0

    t_diff_cli = time.perf_counter()
    proc = subprocess.run(
        [
            binary,
            "cond3d-diff",
            "--old-spec",
            str(spec_v1_path),
            "--new-spec",
            str(spec_v2_path),
            "--records",
            str(recs_jsonl_path),
            "--eps",
            "15",
            "--limit",
            "10",
            "--json",
        ],
        capture_output=True,
        text=True,
        check=True,
    )
    diff_cli_ms = (time.perf_counter() - t_diff_cli) * 1000.0
    diff_cli = json.loads(proc.stdout)
    assert diff_ffi["flipped_count"] == diff_cli["flipped_count"]
    assert diff_arr["flipped_count"] == diff_cli["flipped_count"]

    return {
        "build_ms": round(build_ms, 2),
        "knn5_uni_avg_us": uni_us,
        "knn5_near_avg_us": near_us,
        "cliff_violations": v_uni + v_near,
        "diff_ffi_arrays_ms": round(diff_arr_ms, 2),
        "diff_ffi_jsonl_ms": round(diff_ffi_ms, 2),
        "diff_cli_jsonl_ms": round(diff_cli_ms, 2),
        "diff_flipped_count": int(diff_cli["flipped_count"]),
        "diff_flip_rate": float(diff_cli["flip_rate"]),
    }


def bench_partial_3d(
    binary: str,
    spec_v1_path: Path,
    bundle: DatasetBundle,
    q_uni: np.ndarray,
) -> Dict[str, Any]:
    sample = q_uni[: min(400, len(q_uni))]
    proc = subprocess.Popen(
        [binary, "serve", "--cond3d", str(spec_v1_path), "--jsonl"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    assert proc.stdin is not None and proc.stdout is not None
    (_, _), (_, _), (zlo, zhi) = bundle.domain
    z_grid = np.linspace(zlo, zhi, num=min(257, zhi - zlo + 1), dtype=np.int64)
    z_grid = np.unique(np.append(z_grid, [zlo, zhi]))

    early_xy = 0
    total_xy = len(sample)
    t0 = time.perf_counter()
    try:
        for pt in sample:
            req = json.dumps({"op": "cond3d_partial", "x": int(pt[0]), "y": int(pt[1])})
            proc.stdin.write(req + "\n")
            proc.stdin.flush()
            resp = json.loads(proc.stdout.readline())
            assert "error" not in resp, resp
            if resp["early_exit"]:
                early_xy += 1
                expected = VERDICT_TO_ID[resp["verdict"]]
                xs = np.full(len(z_grid), int(pt[0]), dtype=np.int64)
                ys = np.full(len(z_grid), int(pt[1]), dtype=np.int64)
                got = bundle.eval_v1_np(xs, ys, z_grid)
                assert np.all(got == expected), f"false early-exit certainty at ({pt[0]}, {pt[1]})"
        elapsed_us = ((time.perf_counter() - t0) * 1_000_000.0) / max(1, total_xy)

        z_sample = sample[: min(100, len(sample))]
        early_z = 0
        for pt in z_sample:
            req = json.dumps({"op": "cond3d_partial", "z": int(pt[2])})
            proc.stdin.write(req + "\n")
            proc.stdin.flush()
            resp = json.loads(proc.stdout.readline())
            if resp["early_exit"]:
                early_z += 1
    finally:
        proc.stdin.close()
        proc.wait(timeout=10)

    return {
        "n_xy_queries": total_xy,
        "xy_partial_avg_us": round(elapsed_us, 2),
        "xy_early_exit_rate": round(early_xy / max(1, total_xy), 4),
        "z_only_early_exit_rate": round(early_z / max(1, len(z_sample)), 4),
        "false_certainty_count": 0,
    }


def bench_ckdtree(
    pts: np.ndarray,
    labels_v1: np.ndarray,
    q_uni: np.ndarray,
    q_uni_lbl: np.ndarray,
    q_near: np.ndarray,
    q_near_lbl: np.ndarray,
) -> Dict[str, Any]:
    pts_f = np.ascontiguousarray(pts, dtype=np.float64)
    q_uni_f = np.ascontiguousarray(q_uni, dtype=np.float64)
    q_near_f = np.ascontiguousarray(q_near, dtype=np.float64)

    t0 = time.perf_counter()
    tree = cKDTree(pts_f)
    build_ms = (time.perf_counter() - t0) * 1000.0

    def run_q(qf: np.ndarray, ql: np.ndarray) -> Tuple[float, float, float]:
        t1 = time.perf_counter()
        _, idx = tree.query(qf, k=5)
        avg_us = ((time.perf_counter() - t1) * 1_000_000.0) / max(1, len(qf))
        nl = labels_v1[idx]
        any_v = float((nl != ql[:, None]).any(axis=1).mean())
        edge_v = float((nl != ql[:, None]).mean())
        return round(avg_us, 2), round(any_v, 4), round(edge_v, 4)

    uni_us, uni_q_v, uni_e_v = run_q(q_uni_f, q_uni_lbl)
    near_us, near_q_v, near_e_v = run_q(q_near_f, q_near_lbl)
    return {
        "build_ms": round(build_ms, 2),
        "knn5_uni_avg_us": uni_us,
        "knn5_near_avg_us": near_us,
        "uni_query_violation_rate": uni_q_v,
        "uni_neighbor_violation_rate": uni_e_v,
        "near_query_violation_rate": near_q_v,
        "near_neighbor_violation_rate": near_e_v,
    }


def bench_ckdtree_per_verdict(
    bundle: DatasetBundle,
    pts: np.ndarray,
    labels_v1: np.ndarray,
    q_uni: np.ndarray,
    q_uni_lbl: np.ndarray,
    q_near: np.ndarray,
    q_near_lbl: np.ndarray,
) -> Dict[str, Any]:
    pts_f = np.ascontiguousarray(pts, dtype=np.float64)
    q_uni_f = np.ascontiguousarray(q_uni, dtype=np.float64)
    q_near_f = np.ascontiguousarray(q_near, dtype=np.float64)

    t0 = time.perf_counter()
    trees: Dict[int, Tuple[cKDTree, np.ndarray]] = {}
    for vid in range(len(VERDICT_NAMES)):
        mask = labels_v1 == vid
        if np.any(mask):
            g_idx = np.flatnonzero(mask)
            trees[vid] = (cKDTree(np.ascontiguousarray(pts_f[mask])), g_idx)
    build_ms = (time.perf_counter() - t0) * 1000.0

    def run_q(qi: np.ndarray, qf: np.ndarray, ql: np.ndarray) -> Tuple[float, int]:
        t1 = time.perf_counter()
        routed = bundle.eval_v1_np(qi[:, 0], qi[:, 1], qi[:, 2])
        violations = 0
        for vid, (tree, g_idx) in trees.items():
            mask = routed == vid
            if not np.any(mask):
                continue
            k_eff = min(5, len(g_idx))
            _, loc_idx = tree.query(qf[mask], k=k_eff)
            if k_eff == 1:
                loc_idx = loc_idx[:, None]
            orig = g_idx[loc_idx]
            nl = labels_v1[orig]
            violations += int(np.sum(nl != ql[mask, None]))
        avg_us = ((time.perf_counter() - t1) * 1_000_000.0) / max(1, len(qf))
        return round(avg_us, 2), violations

    uni_us, v_uni = run_q(q_uni, q_uni_f, q_uni_lbl)
    near_us, v_near = run_q(q_near, q_near_f, q_near_lbl)
    assert v_uni + v_near == 0, f"4x per-verdict cKDTree reported {v_uni + v_near} cliff violations"
    return {
        "build_ms": round(build_ms, 2),
        "knn5_uni_avg_us": uni_us,
        "knn5_near_avg_us": near_us,
        "cliff_violations": v_uni + v_near,
    }


def bench_ckdtree_standardized(
    pts: np.ndarray,
    labels_v1: np.ndarray,
    q_uni: np.ndarray,
    q_uni_lbl: np.ndarray,
    q_near: np.ndarray,
    q_near_lbl: np.ndarray,
) -> Dict[str, Any]:
    pts_f = np.ascontiguousarray(pts, dtype=np.float64)
    q_uni_f = np.ascontiguousarray(q_uni, dtype=np.float64)
    q_near_f = np.ascontiguousarray(q_near, dtype=np.float64)

    t0 = time.perf_counter()
    mean = pts_f.mean(axis=0)
    std = np.maximum(pts_f.std(axis=0), 1e-12)
    pts_z = (pts_f - mean) / std
    tree = cKDTree(pts_z)
    build_ms = (time.perf_counter() - t0) * 1000.0

    def run_q(qf: np.ndarray, ql: np.ndarray) -> Tuple[float, float, float]:
        t1 = time.perf_counter()
        qz = (qf - mean) / std
        _, idx = tree.query(qz, k=5)
        avg_us = ((time.perf_counter() - t1) * 1_000_000.0) / max(1, len(qf))
        nl = labels_v1[idx]
        any_v = float((nl != ql[:, None]).any(axis=1).mean())
        edge_v = float((nl != ql[:, None]).mean())
        return round(avg_us, 2), round(any_v, 4), round(edge_v, 4)

    uni_us, uni_q_v, uni_e_v = run_q(q_uni_f, q_uni_lbl)
    near_us, near_q_v, near_e_v = run_q(q_near_f, q_near_lbl)
    return {
        "build_ms": round(build_ms, 2),
        "knn5_uni_avg_us": uni_us,
        "knn5_near_avg_us": near_us,
        "uni_query_violation_rate": uni_q_v,
        "uni_neighbor_violation_rate": uni_e_v,
        "near_query_violation_rate": near_q_v,
        "near_neighbor_violation_rate": near_e_v,
    }


def bench_sqlite_3d_and_2d(
    bundle: DatasetBundle,
    pts: np.ndarray,
    labels_v1: np.ndarray,
    q_uni: np.ndarray,
    q_uni_lbl: np.ndarray,
    segments_2d: Sequence[Tuple[float, float, float, float]],
    expected_cb_hits: int,
    expected_flips: int,
) -> Dict[str, Any]:
    rows = [(i, int(pts[i, 0]), int(pts[i, 1]), int(pts[i, 2]), int(labels_v1[i])) for i in range(len(pts))]

    con = sqlite3.connect(":memory:")
    t0 = time.perf_counter()
    con.execute(
        "CREATE TABLE recs (id INTEGER PRIMARY KEY, x INTEGER NOT NULL, y INTEGER NOT NULL, z INTEGER NOT NULL, v1 INTEGER NOT NULL)"
    )
    con.executemany("INSERT INTO recs(id, x, y, z, v1) VALUES (?, ?, ?, ?, ?)", rows)
    con.execute("CREATE INDEX idx_xyz ON recs(x, y, z)")
    con.execute("CREATE INDEX idx_vxyz ON recs(v1, x, y, z)")
    con.commit()
    build_ms = (time.perf_counter() - t0) * 1000.0

    # Verdict-filtered k=5 exact ORDER BY d2 LIMIT 5 scan (small sample)
    exact_n = min(20, len(q_uni))
    t_ex = time.perf_counter()
    for i in range(exact_n):
        qx, qy, qz = int(q_uni[i, 0]), int(q_uni[i, 1]), int(q_uni[i, 2])
        qv = int(q_uni_lbl[i])
        _ = con.execute(
            "SELECT id, ((x-?)*(x-?) + (y-?)*(y-?) + (z-?)*(z-?)) AS d2 FROM recs WHERE v1 = ? ORDER BY d2 LIMIT 5",
            (qx, qx, qy, qy, qz, qz, qv),
        ).fetchall()
    exact_knn_us = ((time.perf_counter() - t_ex) * 1_000_000.0) / max(1, exact_n)

    # Verdict-filtered k=5 heuristic box+fallback query (sample)
    knn_n = min(100, len(q_uni))
    bx, by, bz = bundle.box_half_3d
    t_knn = time.perf_counter()
    for i in range(knn_n):
        qx, qy, qz = int(q_uni[i, 0]), int(q_uni[i, 1]), int(q_uni[i, 2])
        qv = int(q_uni_lbl[i])
        got = con.execute(
            "SELECT id, ((x-?)*(x-?) + (y-?)*(y-?) + (z-?)*(z-?)) AS d2 "
            "FROM recs WHERE v1 = ? AND x BETWEEN ? AND ? AND y BETWEEN ? AND ? AND z BETWEEN ? AND ? "
            "ORDER BY d2 LIMIT 5",
            (qx, qx, qy, qy, qz, qz, qv, qx - bx, qx + bx, qy - by, qy + by, qz - bz, qz + bz),
        ).fetchall()
        if len(got) < 5:
            _ = con.execute(
                "SELECT id, ((x-?)*(x-?) + (y-?)*(y-?) + (z-?)*(z-?)) AS d2 FROM recs WHERE v1 = ? ORDER BY d2 LIMIT 5",
                (qx, qx, qy, qy, qz, qz, qv),
            ).fetchall()
    knn_us = ((time.perf_counter() - t_knn) * 1_000_000.0) / max(1, knn_n)

    # Full N policy rollout diff v1 -> v2
    t_diff = time.perf_counter()
    flips = int(
        con.execute(
            f"SELECT COUNT(*) FROM recs WHERE ({bundle.sql_v1_expr}) != ({bundle.sql_v2_expr})"
        ).fetchone()[0]
    )
    diff_ms = (time.perf_counter() - t_diff) * 1000.0
    assert flips == expected_flips, f"SQLite diff mismatch: {flips} vs {expected_flips}"

    # 2D closest-50 oblique cliff band
    eps_sq = float(bundle.eps_2d * bundle.eps_2d)
    seg_exprs = [_sql_seg_dist_sq(x0, y0, x1, y1) for (x0, y0, x1, y1) in segments_2d]
    min_d2 = f"MIN({', '.join(seg_exprs)})" if len(seg_exprs) > 1 else seg_exprs[0]
    where_terms = " OR ".join(f"({e}) <= {eps_sq!r}" for e in seg_exprs)
    cb_total = int(con.execute(f"SELECT COUNT(*) FROM recs WHERE {where_terms}").fetchone()[0])
    assert cb_total == expected_cb_hits, f"SQLite 2D cliff_band mismatch: {cb_total} vs {expected_cb_hits}"

    cb_iters = 3
    t_cb = time.perf_counter()
    for _ in range(cb_iters):
        _ = con.execute(f"SELECT id, {min_d2} AS d2 FROM recs WHERE {where_terms} ORDER BY d2 LIMIT 50").fetchall()
    cb_us = ((time.perf_counter() - t_cb) * 1_000_000.0) / cb_iters
    con.close()

    return {
        "build_ms": round(build_ms, 2),
        "verdict_exact_knn5_avg_us": round(exact_knn_us, 2),
        "verdict_box_knn5_avg_us": round(knn_us, 2),
        "diff_sql_ms": round(diff_ms, 2),
        "diff_flipped_count": flips,
        "cliff_band_2d_sorted50_avg_us": round(cb_us, 2),
        "cliff_band_2d_total_hits": cb_total,
    }


def bench_duckdb_3d_and_2d(
    bundle: DatasetBundle,
    pts: np.ndarray,
    labels_v1: np.ndarray,
    q_uni: np.ndarray,
    q_uni_lbl: np.ndarray,
    segments_2d: Sequence[Tuple[float, float, float, float]],
    expected_cb_hits: int,
    expected_flips: int,
) -> Optional[Dict[str, Any]]:
    if duckdb is None:
        return None
    import pandas as pd

    df = pd.DataFrame(
        {
            "id": np.arange(len(pts), dtype=np.int64),
            "x": pts[:, 0],
            "y": pts[:, 1],
            "z": pts[:, 2],
            "v1": labels_v1,
        }
    )

    con = duckdb.connect(":memory:")
    default_threads = int(con.execute("SELECT current_setting('threads')").fetchone()[0])
    t0 = time.perf_counter()
    con.execute("CREATE TABLE recs AS SELECT id, x, y, z, v1 FROM df")
    build_ms = (time.perf_counter() - t0) * 1000.0

    eps_sq = float(bundle.eps_2d * bundle.eps_2d)
    seg_exprs = [_sql_seg_dist_sq(x0, y0, x1, y1) for (x0, y0, x1, y1) in segments_2d]
    min_d2 = f"LEAST({', '.join(seg_exprs)})" if len(seg_exprs) > 1 else seg_exprs[0]
    where_terms = " OR ".join(f"({e}) <= {eps_sq!r}" for e in seg_exprs)
    cb_total = int(con.execute(f"SELECT COUNT(*) FROM recs WHERE {where_terms}").fetchone()[0])
    assert cb_total == expected_cb_hits, f"DuckDB 2D cliff_band mismatch: {cb_total} vs {expected_cb_hits}"

    knn_n = min(100, len(q_uni))
    cb_iters = 5

    def measure_duckdb_ops() -> Tuple[float, float, float, int]:
        t_knn = time.perf_counter()
        for i in range(knn_n):
            qx, qy, qz = int(q_uni[i, 0]), int(q_uni[i, 1]), int(q_uni[i, 2])
            qv = int(q_uni_lbl[i])
            _ = con.execute(
                "SELECT id, ((x-?)*(x-?) + (y-?)*(y-?) + (z-?)*(z-?)) AS d2 "
                "FROM recs WHERE v1 = ? ORDER BY d2 LIMIT 5",
                [qx, qx, qy, qy, qz, qz, qv],
            ).fetchall()
        knn_us = ((time.perf_counter() - t_knn) * 1_000_000.0) / max(1, knn_n)

        t_diff = time.perf_counter()
        flips = int(
            con.execute(
                f"SELECT COUNT(*) FROM recs WHERE ({bundle.sql_v1_expr}) != ({bundle.sql_v2_expr})"
            ).fetchone()[0]
        )
        diff_ms = (time.perf_counter() - t_diff) * 1000.0
        assert flips == expected_flips, f"DuckDB diff mismatch: {flips} vs {expected_flips}"

        t_cb = time.perf_counter()
        for _ in range(cb_iters):
            _ = con.execute(
                f"SELECT id, {min_d2} AS d2 FROM recs WHERE {where_terms} ORDER BY d2 LIMIT 50"
            ).fetchall()
        cb_us = ((time.perf_counter() - t_cb) * 1_000_000.0) / cb_iters
        return round(knn_us, 2), round(diff_ms, 2), round(cb_us, 2), flips

    knn_us, diff_ms, cb_us, flips = measure_duckdb_ops()
    con.execute("SET threads TO 1")
    knn_1t_us, diff_1t_ms, cb_1t_us, _ = measure_duckdb_ops()
    con.close()

    return {
        "duckdb_version": duckdb.__version__,
        "default_threads": default_threads,
        "build_ms": round(build_ms, 2),
        "verdict_filtered_knn5_avg_us": knn_us,
        "knn5_1t_avg_us": knn_1t_us,
        "diff_sql_ms": diff_ms,
        "diff_sql_1t_ms": diff_1t_ms,
        "diff_flipped_count": flips,
        "cliff_band_2d_sorted50_avg_us": cb_us,
        "cliff_band_2d_sorted50_1t_avg_us": cb_1t_us,
        "cliff_band_2d_total_hits": cb_total,
    }


def bench_graphula_2d_cliff_band(
    lib_path: Path,
    atlas_2d_bytes: bytes,
    pts: np.ndarray,
    eps_2d: int,
) -> Dict[str, Any]:
    n = len(pts)
    den = np.ones(n, dtype=np.int64)
    px = np.ascontiguousarray(pts[:, 0], dtype=np.int64)
    py = np.ascontiguousarray(pts[:, 1], dtype=np.int64)
    t0 = time.perf_counter()
    native = NativeRegimeIndex.from_rational_arrays(atlas_2d_bytes, px, den, py, den, lib_path=lib_path)
    build_ms = (time.perf_counter() - t0) * 1000.0
    try:
        cb_iters = 5
        t1 = time.perf_counter()
        last = None
        for _ in range(cb_iters):
            last = native.cliff_band(str(eps_2d), limit=50)
        cb_us = ((time.perf_counter() - t1) * 1_000_000.0) / cb_iters
        assert last is not None
        return {
            "build_ms": round(build_ms, 2),
            "cliff_band_2d_sorted50_avg_us": round(cb_us, 2),
            "cliff_band_2d_total_hits": int(last["total_hits"]),
        }
    finally:
        native.close()


def _write_records_3d_jsonl(path: Path, axis_names: Tuple[str, str, str], pts: np.ndarray) -> bytes:
    x_name, y_name, z_name = axis_names
    lines = [
        f'{{"id":"r{i}","{x_name}":{int(pts[i, 0])},"{y_name}":{int(pts[i, 1])},"{z_name}":{int(pts[i, 2])}}}\n'
        for i in range(len(pts))
    ]
    raw = "".join(lines).encode("utf-8")
    path.write_bytes(raw)
    return raw


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--dataset", choices=("covtype", "breast-cancer"), required=True)
    ap.add_argument("--data-dir", default=None, help="Cache dir for clean-room sklearn fetch_covtype")
    ap.add_argument("--binary", default=str(ROOT / "target" / "release" / "graphula-lookup"))
    ap.add_argument("--max-records", type=int, default=None)
    ap.add_argument("--n-queries", type=int, default=2000)
    ap.add_argument("--json-out", default=None)
    ap.add_argument("--export-preview-dir", default=None)
    args = ap.parse_args()

    bundle = (
        _make_covtype_bundle(args.data_dir, args.max_records)
        if args.dataset == "covtype"
        else _make_breast_cancer_bundle(args.max_records)
    )
    lib_path = discover_ffi_library()
    pts_all = bundle.pts
    n_total = len(pts_all)
    labels_all_v1 = bundle.eval_v1_np(pts_all[:, 0], pts_all[:, 1], pts_all[:, 2])
    labels_all_v2 = bundle.eval_v2_np(pts_all[:, 0], pts_all[:, 1], pts_all[:, 2])

    q_count = min(args.n_queries, max(1, n_total // 5))
    q_idx = np.linspace(0, n_total - 1, num=q_count, dtype=np.int64)
    train_mask = np.ones(n_total, dtype=bool)
    train_mask[q_idx] = False
    pts_idx = np.ascontiguousarray(pts_all[train_mask])
    labels_v1 = labels_all_v1[train_mask]
    labels_v2 = labels_all_v2[train_mask]
    n_indexed = len(pts_idx)
    expected_flips = int(np.sum(labels_v1 != labels_v2))

    q_uni = np.ascontiguousarray(pts_all[q_idx])
    q_uni_lbl = labels_all_v1[q_idx]
    q_near, q_near_lbl = build_near_cliff_queries(pts_idx, bundle, min(500, n_indexed))

    with tempfile.TemporaryDirectory(prefix="glookup_rw_") as td_str:
        td = Path(td_str)
        v1_path = td / "spec_v1.json"
        v2_path = td / "spec_v2.json"
        recs_path = td / "records3d.jsonl"
        rules2d_path = td / "rules2d.csv"

        v1_bytes = json.dumps(bundle.spec_v1, indent=2).encode("utf-8")
        v2_bytes = json.dumps(bundle.spec_v2, indent=2).encode("utf-8")
        v1_path.write_bytes(v1_bytes)
        v2_path.write_bytes(v2_bytes)
        rules2d_path.write_text(bundle.rules_2d_csv, encoding="utf-8")
        recs_bytes = _write_records_3d_jsonl(recs_path, bundle.axis_names, pts_idx)

        atlas_2d_path = td / "atlas2d.json"
        subprocess.run(
            [args.binary, "compile-rules", "--rules", str(rules2d_path), "--out", str(atlas_2d_path), "--json"],
            capture_output=True,
            text=True,
            check=True,
        )
        atlas_2d_bytes = atlas_2d_path.read_bytes()
        segments_2d = load_active_cliff_segments(json.loads(atlas_2d_bytes.decode("utf-8")))

        if args.export_preview_dir:
            pdir = Path(args.export_preview_dir)
            pdir.mkdir(parents=True, exist_ok=True)
            (pdir / "covtype-3d-policy.json").write_bytes(v1_bytes)
            sample_idx = np.linspace(0, n_indexed - 1, num=min(1000, n_indexed), dtype=np.int64)
            x_n, y_n, z_n = bundle.axis_names
            sample_lines = [
                f'{{"id":"cov_{int(i)}","{x_n}":{int(pts_idx[i, 0])},"{y_n}":{int(pts_idx[i, 1])},"{z_n}":{int(pts_idx[i, 2])}}}\n'
                for i in sample_idx
            ]
            (pdir / "covtype-3d-sample.jsonl").write_text("".join(sample_lines), encoding="utf-8")

        gl_3d = bench_graphula_3d(
            lib_path,
            args.binary,
            v1_bytes,
            v2_bytes,
            v1_path,
            v2_path,
            recs_path,
            recs_bytes,
            pts_idx,
            labels_v1,
            q_uni,
            q_uni_lbl,
            q_near,
            q_near_lbl,
        )
        assert gl_3d["diff_flipped_count"] == expected_flips, (
            f"CLI/FFI flip count {gl_3d['diff_flipped_count']} != NumPy {expected_flips}"
        )
        gl_partial = bench_partial_3d(args.binary, v1_path, bundle, q_uni)
        gl_2d = bench_graphula_2d_cliff_band(lib_path, atlas_2d_bytes, pts_idx, bundle.eps_2d)
        ckd = bench_ckdtree(pts_idx, labels_v1, q_uni, q_uni_lbl, q_near, q_near_lbl)
        ckd_pv = bench_ckdtree_per_verdict(bundle, pts_idx, labels_v1, q_uni, q_uni_lbl, q_near, q_near_lbl)
        ckd_std = bench_ckdtree_standardized(pts_idx, labels_v1, q_uni, q_uni_lbl, q_near, q_near_lbl)
        sq = bench_sqlite_3d_and_2d(
            bundle,
            pts_idx,
            labels_v1,
            q_uni,
            q_uni_lbl,
            segments_2d,
            gl_2d["cliff_band_2d_total_hits"],
            expected_flips,
        )
        dk = bench_duckdb_3d_and_2d(
            bundle,
            pts_idx,
            labels_v1,
            q_uni,
            q_uni_lbl,
            segments_2d,
            gl_2d["cliff_band_2d_total_hits"],
            expected_flips,
        )

    verdict_dist = {VERDICT_NAMES[i]: int(np.sum(labels_v1 == i)) for i in range(len(VERDICT_NAMES))}
    report = {
        "dataset": bundle.name,
        "source": bundle.source_desc,
        "n_total_records": n_total,
        "n_indexed_records": n_indexed,
        "n_records": n_total,
        "n_uni_queries": len(q_uni),
        "n_near_queries": len(q_near),
        "held_out_disjoint": True,
        "axes": list(bundle.axis_names),
        "verdict_distribution_v1": verdict_dist,
        "expected_diff_flips": expected_flips,
        "graphula_lookup_3d": gl_3d,
        "graphula_lookup_3d_partial": gl_partial,
        "graphula_lookup_2d": gl_2d,
        "scipy_ckdtree": ckd,
        "scipy_ckdtree_per_verdict": ckd_pv,
        "scipy_ckdtree_standardized": ckd_std,
        "sqlite3": sq,
        "duckdb": dk,
    }
    encoded = json.dumps(report, indent=2)
    if args.json_out:
        Path(args.json_out).write_text(encoded + "\n", encoding="utf-8")
    print(encoded)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
