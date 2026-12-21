#!/usr/bin/env python3
"""M10 benchmark: CoCoNet-inspired calibrated 8-gon hull vs l_inf box on oblique cliffs,
plus coarse-to-fine tier evaluation and deterministic text facet extraction checks.
"""

from __future__ import annotations

import argparse
import ctypes
from fractions import Fraction
import json
import math
from pathlib import Path
import random
import subprocess
import sys
import time
from typing import Any, Dict, List, Tuple

ROOT = Path(__file__).resolve().parents[1]


def _eval_oblique_exact(x: Fraction, y: Fraction) -> str:
    # Cliff edges from fixtures/oblique-risk-atlas2d.json:
    # clear / review: (200/3, 0) -- (0, 75)  => 9x + 8y <= 600
    # review / alert: (100, 12.5) -- (200/9, 100) => 9x + 8y <= 1000
    if x < 0 or x > 100 or y < 0 or y > 100:
        return "outsideScope"
    val = 9 * x + 8 * y
    if val <= 600:
        return "clear"
    if val <= 1000:
        return "review"
    return "alert"


def _sample_correlated_residual(rng: random.Random, rho: float = -0.88) -> Tuple[Fraction, Fraction]:
    # Bivariate normal rotated along the oblique cliff tangent (8, -9) (which matches negative rho!).
    z1 = rng.gauss(0.0, 1.0)
    z2 = rng.gauss(0.0, 1.0)
    s1 = 10.0  # long axis along cliff tangent
    s2 = 2.0   # short axis perpendicular to cliff
    x = s1 * z1
    y = s1 * rho * z1 + s2 * math.sqrt(max(0.0, 1.0 - rho * rho)) * z2
    return (
        Fraction(int(round(x * 10)), 10),
        Fraction(int(round(y * 10)), 10),
    )


def _frac_str(f: Fraction) -> str:
    return str(f.numerator) if f.denominator == 1 else f"{f.numerator}/{f.denominator}"


def _point_in_convex_ccw(px: Fraction, py: Fraction, poly: List[Tuple[Fraction, Fraction]]) -> bool:
    n = len(poly)
    for i in range(n):
        x0, y0 = poly[i]
        x1, y1 = poly[(i + 1) % n]
        cross = (x1 - x0) * (py - y0) - (y1 - y0) * (px - x0)
        if cross < 0:
            return False
    return True


def _load_ffi_lib(root: Path) -> ctypes.CDLL:
    for cand in (
        root / "target" / "release" / "libgraphula_lookup_ffi.dylib",
        root / "target" / "release" / "libgraphula_lookup_ffi.so",
    ):
        if cand.is_file():
            lib = ctypes.CDLL(str(cand))
            lib.gl_index_new.argtypes = [ctypes.c_char_p, ctypes.c_size_t, ctypes.c_char_p, ctypes.c_size_t]
            lib.gl_index_new.restype = ctypes.c_void_p
            lib.gl_index_free.argtypes = [ctypes.c_void_p]
            lib.gl_index_convex_query_json.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_size_t]
            lib.gl_index_convex_query_json.restype = ctypes.c_void_p
            lib.gl_cstr_len.argtypes = [ctypes.c_void_p]
            lib.gl_cstr_len.restype = ctypes.c_size_t
            lib.gl_string_free.argtypes = [ctypes.c_void_p]
            return lib
    raise SystemExit("missing release FFI library libgraphula_lookup_ffi.{dylib,so}")


def _ffi_convex_query(lib: ctypes.CDLL, handle: int, poly: List[Tuple[Fraction, Fraction]]) -> Dict[str, Any]:
    payload = json.dumps([[_frac_str(x), _frac_str(y)] for x, y in poly], separators=(",", ":")).encode("utf-8")
    ptr = lib.gl_index_convex_query_json(handle, payload, len(payload))
    if not ptr:
        raise RuntimeError("gl_index_convex_query_json returned NULL")
    try:
        n = lib.gl_cstr_len(ptr)
        raw = ctypes.string_at(ptr, n).decode("utf-8")
        return json.loads(raw)
    finally:
        lib.gl_string_free(ptr)


def _run_cli_json(bin_path: Path, args: List[str], stdin_data: bytes) -> Dict[str, Any]:
    proc = subprocess.run(
        [str(bin_path), *args],
        input=stdin_data,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(proc.stderr.decode("utf-8", errors="replace").strip())
    return json.loads(proc.stdout.decode("utf-8"))


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", default=str(ROOT / "target" / "release" / "graphula-lookup"))
    ap.add_argument("--n-cal", type=int, default=200)
    ap.add_argument("--n-eval", type=int, default=500)
    ap.add_argument("--alpha", type=float, default=0.10)
    ap.add_argument("--seed", type=int, default=101)
    ap.add_argument("--json", action="store_true")
    args = ap.parse_args()

    bin_path = Path(args.bin)
    atlas_path = ROOT / "fixtures" / "oblique-risk-atlas2d.json"
    news_spec = ROOT / "fixtures" / "news-triage-3d-v1.json"
    tiers_path = ROOT / "fixtures" / "news-triage-3d-tiers.json"
    extract_schema = ROOT / "fixtures" / "news-triage-extract-schema.json"

    rng = random.Random(args.seed)
    cal_lines: List[str] = []
    for i in range(args.n_cal):
        rx, ry = _sample_correlated_residual(rng)
        cal_lines.append(
            json.dumps(
                {
                    "id": f"cal_{i:04d}",
                    "actual": {"signal_a": _frac_str(rx), "signal_b": _frac_str(ry)},
                    "predicted": {"signal_a": "0", "signal_b": "0"},
                },
                separators=(",", ":"),
            )
        )
    cal_bytes = ("\n".join(cal_lines) + "\n").encode("utf-8")

    cal_box = _run_cli_json(
        bin_path,
        ["calibrate", "--dim", "2", "--axis-x", "signal_a", "--axis-y", "signal_b", "--shape", "box", "--alpha", str(args.alpha), "--input", "-", "--json"],
        cal_bytes,
    )
    cal_hull = _run_cli_json(
        bin_path,
        ["calibrate", "--dim", "2", "--axis-x", "signal_a", "--axis-y", "signal_b", "--shape", "hull", "--alpha", str(args.alpha), "--input", "-", "--json"],
        cal_bytes,
    )

    box_tpl = [(Fraction(vx), Fraction(vy)) for vx, vy in cal_box["template_vertices"]]
    hull_tpl = [(Fraction(vx), Fraction(vy)) for vx, vy in cal_hull["template_vertices"]]

    lib = _load_ffi_lib(ROOT)
    atlas_bytes = atlas_path.read_bytes()
    handle = lib.gl_index_new(atlas_bytes, len(atlas_bytes), b"", 0)
    if not handle:
        raise RuntimeError("gl_index_new failed")

    box_skip = 0
    hull_skip = 0
    box_cov = 0
    hull_cov = 0
    box_false_inv = 0
    hull_false_inv = 0

    t0 = time.perf_counter()
    try:
        for _ in range(args.n_eval):
            hx = Fraction(rng.randint(15, 85), 1)
            hy = Fraction(rng.randint(15, 85), 1)
            rx, ry = _sample_correlated_residual(rng)
            tx = max(Fraction(0), min(Fraction(100), hx + rx))
            ty = max(Fraction(0), min(Fraction(100), hy + ry))
            true_v = _eval_oblique_exact(tx, ty)

            b_poly = [(hx + dx, hy + dy) for dx, dy in box_tpl]
            h_poly = [(hx + dx, hy + dy) for dx, dy in hull_tpl]
            in_b = _point_in_convex_ccw(tx, ty, b_poly)
            in_h = _point_in_convex_ccw(tx, ty, h_poly)
            if in_b:
                box_cov += 1
            if in_h:
                hull_cov += 1

            qb = _ffi_convex_query(lib, handle, b_poly)
            qh = _ffi_convex_query(lib, handle, h_poly)

            if not qb["escalate"]:
                box_skip += 1
                if in_b and qb["verdict"] != true_v:
                    box_false_inv += 1
            if not qh["escalate"]:
                hull_skip += 1
                if in_h and qh["verdict"] != true_v:
                    hull_false_inv += 1
    finally:
        lib.gl_index_free(handle)
    eval_ms = (time.perf_counter() - t0) * 1000.0

    # Tier-eval soundness & early-exit check
    tier_rows = (
        b'{"id":"t1","tiers":{"source_trust":"untrusted","velocity":null,"age_hours":null}}\n'
        b'{"id":"t2","tiers":{"source_trust":"authoritative","velocity":null,"age_hours":"stale"}}\n'
        b'{"id":"t3","tiers":{"source_trust":"standard","velocity":"steady","age_hours":"breaking"}}\n'
        b'{"id":"t4","tiers":{"source_trust":"authoritative","velocity":"viral","age_hours":"breaking"}}\n'
    )
    te = _run_cli_json(
        bin_path,
        ["tier-eval", "--spec", str(news_spec), "--tiers", str(tiers_path), "--input", "-", "--json"],
        tier_rows,
    )
    tier_early_exit_rate = te["coarse_early_exit_count"] / max(1, te["n_rows"])
    tier_false_certainty = 0
    for it in te["items"]:
        if it["id"] == "t1" and it["verdict"] != "suppress":
            tier_false_certainty += 1
        if it["id"] == "t2" and it["verdict"] != "archive_only":
            tier_false_certainty += 1
        if it["id"] == "t4" and it["verdict"] != "auto_publish":
            tier_false_certainty += 1

    # Deterministic text extractor provenance & conflict-interval check
    doc = "Initial dispatch — trust: 58 +/- 2, velocity: 52..62, age: 4h\nUpdate: trust = 70\n"
    ex = _run_cli_json(
        bin_path,
        ["extract", "--schema", str(extract_schema), "--input", "-", "--id", "bench_doc", "--spec", str(news_spec), "--json"],
        doc.encode("utf-8"),
    )
    doc_bytes = doc.encode("utf-8")
    quote_verified = all(
        doc_bytes[sp["byte_start"] : sp["byte_end"]].decode("utf-8") == sp["quote"]
        for sp in ex["provenance"]
    )

    area_ratio = cal_hull["template_area"] / max(1e-9, cal_box["template_area"])
    report = {
        "schema": "graphula-lookup.m10-bench/v1",
        "n_cal": args.n_cal,
        "n_eval": args.n_eval,
        "alpha": args.alpha,
        "box_area": round(cal_box["template_area"], 3),
        "hull_area": round(cal_hull["template_area"], 3),
        "hull_area_ratio": round(area_ratio, 4),
        "box_empirical_coverage": round(box_cov / args.n_eval, 4),
        "hull_empirical_coverage": round(hull_cov / args.n_eval, 4),
        "box_skip_rate": round(box_skip / args.n_eval, 4),
        "hull_skip_rate": round(hull_skip / args.n_eval, 4),
        "box_false_invariance": box_false_inv,
        "hull_false_invariance": hull_false_inv,
        "eval_ms": round(eval_ms, 2),
        "tier_early_exit_rate": round(tier_early_exit_rate, 4),
        "tier_false_certainty": tier_false_certainty,
        "extract_quote_verified": quote_verified,
        "extract_conflict_count": len(ex["conflicts"]),
    }

    if args.json:
        print(json.dumps(report, indent=2))
    else:
        print(f"=== M10 Benchmark (Oblique Correlated Residuals, n_cal={args.n_cal}, n_eval={args.n_eval}) ===")
        print(
            f"Box  (l_inf): area={report['box_area']:.2f}  cov={report['box_empirical_coverage']*100:.2f}%  "
            f"skip={report['box_skip_rate']*100:.2f}%  false_inv={report['box_false_invariance']}"
        )
        print(
            f"Hull (8-gon): area={report['hull_area']:.2f}  cov={report['hull_empirical_coverage']*100:.2f}%  "
            f"skip={report['hull_skip_rate']*100:.2f}%  false_inv={report['hull_false_invariance']}"
        )
        print(
            f"Area ratio: {report['hull_area_ratio']:.3f}x | Eval time: {report['eval_ms']:.2f} ms | "
            f"Tier early-exit: {report['tier_early_exit_rate']*100:.1f}% | "
            f"Extract verified: {report['extract_quote_verified']}"
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
