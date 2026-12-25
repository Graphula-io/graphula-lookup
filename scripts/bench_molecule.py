#!/usr/bin/env python3
"""Reproducible benchmark for `graphula-lookup molecule-eval` (`graphula-lookup.molecule/v1`).

Measures (median over `--reps`, default 3):
  1. Warm O(1) `pure_tile_kv` (`--tile-width 10`) vs. O(K) LRU scan across cache capacities
     K = 16, 64, 256, 512 on BOTH:
       - `round_robin` (`idx % K`, worst-case scan order)
       - `zipf` (skewed realistic locality, `s = 1.15`, MRU-friendly)
     reporting both end-to-end wall time and snapshot-load-subtracted steady-state throughput.
  2. Streaming 100,000 x 50D clustered workload (`--stats-only` and `--jsonl` redirected to
     `DEVNULL` to avoid Python pipe overhead) with peak RSS of `graphula-lookup` via
     `/usr/bin/time`.
  3. Bounded LRU eviction stress (`300` active clusters with `--capacity 256`, Zipf `s = 1.15`).
  4. Honest contrast against uniformly random 10D noise spanning disjoint orthants.
"""

from __future__ import annotations

import argparse
import bisect
import json
import os
from pathlib import Path
import platform
import random
import re
import shutil
import statistics
import subprocess
import tempfile
import time
from typing import Any, Dict, List, Optional, Tuple

ROOT = Path(__file__).resolve().parents[1]


def _find_graphula_bin(explicit: Optional[str]) -> Path:
    if explicit:
        return Path(explicit)
    env_bin = os.environ.get("GRAPHULA_BIN")
    if env_bin:
        return Path(env_bin)
    sibling = ROOT.parent / "graphula" / "target" / "release" / "graphula"
    if sibling.is_file():
        return sibling
    which = shutil.which("graphula")
    if which:
        return Path(which)
    raise SystemExit(
        "missing graphula binary; pass --graphula-bin or set GRAPHULA_BIN"
    )


def _build_orthant_graph(dim: int, graph_id: str) -> Dict[str, Any]:
    """Build a valid `graphula/v1` D-dimensional orthant policy with 2^D exact polytope cells."""
    params = [
        {"name": f"x{i}", "unit": "score", "min": "0", "max": "100", "default": "25"}
        for i in range(dim)
    ]
    nodes: List[Dict[str, Any]] = []
    for i in range(dim):
        nodes.append(
            {
                "id": f"b{i}",
                "description": f"Axis x{i} threshold indicator",
                "citations": [f"{graph_id}#b{i}"],
                "expr": {
                    "op": "when",
                    "label": f"gate_x{i}",
                    "cond": {
                        "op": "cmp",
                        "cmp": ">=",
                        "lhs": {"op": "param", "name": f"x{i}"},
                        "rhs": {"op": "const", "value": "50"},
                    },
                    "then": {"op": "const", "value": "1"},
                    "else": {"op": "const", "value": "0"},
                },
            }
        )

    refs: List[Dict[str, Any]] = [{"op": "ref", "node": f"b{i}"} for i in range(dim)]
    while len(refs) > 1:
        nxt: List[Dict[str, Any]] = []
        for i in range(0, len(refs), 2):
            if i + 1 < len(refs):
                nxt.append({"op": "add", "lhs": refs[i], "rhs": refs[i + 1]})
            else:
                nxt.append(refs[i])
        refs = nxt

    nodes.append(
        {
            "id": "score",
            "description": "Count of active threshold crossings",
            "citations": [f"{graph_id}#score"],
            "expr": refs[0],
        }
    )
    high_cut = max(1, (dim * 7) // 10)
    mid_cut = max(1, (dim * 4) // 10)
    nodes.append(
        {
            "id": "verdict",
            "description": "Tiered decision over active axis count",
            "citations": [f"{graph_id}#verdict"],
            "expr": {
                "op": "first_match",
                "label": "verdict",
                "cases": [
                    {
                        "name": "high_cut",
                        "cond": {
                            "op": "cmp",
                            "cmp": ">=",
                            "lhs": {"op": "ref", "node": "score"},
                            "rhs": {"op": "const", "value": str(high_cut)},
                        },
                        "then": {"op": "sym", "value": "high"},
                    },
                    {
                        "name": "mid_cut",
                        "cond": {
                            "op": "cmp",
                            "cmp": ">=",
                            "lhs": {"op": "ref", "node": "score"},
                            "rhs": {"op": "const", "value": str(mid_cut)},
                        },
                        "then": {"op": "sym", "value": "mid"},
                    },
                ],
                "default": {"op": "sym", "value": "low"},
            },
        }
    )

    return {
        "schema": "graphula/v1",
        "id": graph_id,
        "title": f"Synthetic {dim}D Orthant Policy Benchmark",
        "description": f"Clean-room synthetic {dim}D threshold policy for molecule-eval benchmarking.",
        "domain": "molecule-bench-synthetic",
        "params": params,
        "circumstances": [],
        "nodes": nodes,
    }


def _orthant_point(mask: int, dim: int, rng: Optional[random.Random] = None) -> Dict[str, str]:
    pt: Dict[str, str] = {}
    for i in range(dim):
        hi = bool((mask >> i) & 1)
        if rng is None:
            val = 75 if hi else 25
        else:
            # Stay strictly inside [70, 80) or [20, 30) so tile_width=10 stays 100% pure.
            val = rng.randint(71, 79) if hi else rng.randint(21, 29)
        pt[f"x{i}"] = str(val)
    return pt


def _build_zipf_cdf(k: int, s: float = 1.15) -> List[float]:
    weights = [1.0 / ((i + 1) ** s) for i in range(k)]
    total = sum(weights)
    cdf: List[float] = []
    acc = 0.0
    for w in weights:
        acc += w / total
        cdf.append(acc)
    cdf[-1] = 1.0
    return cdf


def _sample_zipf(cdf: List[float], rng: random.Random) -> int:
    return bisect.bisect_left(cdf, rng.random())


def _run_timed(
    cmd: List[str],
    devnull_stdout: bool = False,
) -> Tuple[float, Optional[float], str]:
    """Run command, returning (wall_s, max_rss_mb, last_stdout_line).

    Note: `/usr/bin/time` measures `graphula-lookup`'s own process RSS (excluding any
    short-lived child `graphula local-cell` subprocesses spawned on cache misses).
    """
    sys_name = platform.system()
    time_bin = Path("/usr/bin/time")
    wrapped = cmd
    mode = "none"
    if time_bin.is_file():
        if sys_name == "Darwin":
            wrapped = [str(time_bin), "-l", *cmd]
            mode = "darwin"
        elif sys_name == "Linux":
            wrapped = [str(time_bin), "-v", *cmd]
            mode = "linux"

    t0 = time.perf_counter()
    if devnull_stdout:
        res = subprocess.run(
            wrapped,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
            text=True,
            check=False,
        )
        wall_s = time.perf_counter() - t0
        rc = res.returncode
        stderr = res.stderr
        last_line = ""
    else:
        res = subprocess.run(wrapped, capture_output=True, text=True, check=False)
        wall_s = time.perf_counter() - t0
        rc = res.returncode
        stderr = res.stderr
        lines = [ln.strip() for ln in res.stdout.splitlines() if ln.strip()]
        last_line = lines[-1] if lines else ""

    if rc != 0:
        raise RuntimeError(f"command failed (exit {rc}): {' '.join(cmd)}\n{stderr.strip()}")

    rss_mb: Optional[float] = None
    if mode == "darwin":
        m = re.search(r"(\d+)\s+maximum resident set size", stderr)
        if m:
            rss_mb = int(m.group(1)) / (1024.0 * 1024.0)
    elif mode == "linux":
        m = re.search(r"Maximum resident set size \(kbytes\):\s*(\d+)", stderr)
        if m:
            rss_mb = int(m.group(1)) / 1024.0
    return wall_s, rss_mb, last_line


def _run_median(
    cmd: List[str],
    reps: int,
    devnull_stdout: bool = False,
) -> Tuple[float, Optional[float], str]:
    walls: List[float] = []
    rss_vals: List[float] = []
    last_line = ""
    for _ in range(reps):
        w, r, line = _run_timed(cmd, devnull_stdout=devnull_stdout)
        walls.append(w)
        if r is not None:
            rss_vals.append(r)
        if line:
            last_line = line
    med_wall = statistics.median(walls)
    med_rss = statistics.median(rss_vals) if rss_vals else None
    return med_wall, med_rss, last_line


def _bench_k_scaling(
    lookup_bin: Path,
    graphula_bin: Path,
    tmp: Path,
    dim: int,
    ks: List[int],
    n_queries: int,
    reps: int,
    seed: int,
) -> List[Dict[str, Any]]:
    graph_path = tmp / f"orthant_{dim}d.json"
    graph_path.write_text(
        json.dumps(_build_orthant_graph(dim, f"bench-orthant-{dim}d")),
        encoding="utf-8",
    )
    empty_path = tmp / "empty.jsonl"
    empty_path.write_text("", encoding="utf-8")
    axes_arg = ",".join(f"x{i}" for i in range(dim))
    rows: List[Dict[str, Any]] = []

    for k in ks:
        if k > (1 << dim):
            raise SystemExit(f"K={k} exceeds 2^{dim}={1 << dim} orthants")
        seed_path = tmp / f"seed_k{k}.jsonl"
        cache_path = tmp / f"cache_k{k}.json"
        rr_path = tmp / f"queries_rr_k{k}.jsonl"
        zipf_path = tmp / f"queries_zipf_k{k}.jsonl"

        with seed_path.open("w", encoding="utf-8") as fh:
            for m in range(k):
                fh.write(
                    json.dumps(
                        {"id": f"seed-{m}", "point": _orthant_point(m, dim)},
                        separators=(",", ":"),
                    )
                    + "\n"
                )

        # Warm the cache snapshot once with all K distinct cells.
        _run_timed(
            [
                str(lookup_bin),
                "molecule-eval",
                "--graph",
                str(graph_path),
                "--axes",
                axes_arg,
                "--output",
                "verdict",
                "--input",
                str(seed_path),
                "--capacity",
                str(k),
                "--graphula-bin",
                str(graphula_bin),
                "--cache-out",
                str(cache_path),
                "--stats-only",
            ]
        )

        # Measure 0-query snapshot load + prewarm overhead separately for KV and scan.
        kv_startup, _, _ = _run_median(
            [
                str(lookup_bin),
                "molecule-eval",
                "--graph",
                str(graph_path),
                "--axes",
                axes_arg,
                "--output",
                "verdict",
                "--input",
                str(empty_path),
                "--capacity",
                str(k),
                "--tile-width",
                "10",
                "--cache-in",
                str(cache_path),
                "--graphula-bin",
                "nonexistent-must-not-spawn",
                "--stats-only",
            ],
            reps,
        )
        scan_startup, _, _ = _run_median(
            [
                str(lookup_bin),
                "molecule-eval",
                "--graph",
                str(graph_path),
                "--axes",
                axes_arg,
                "--output",
                "verdict",
                "--input",
                str(empty_path),
                "--capacity",
                str(k),
                "--cache-in",
                str(cache_path),
                "--graphula-bin",
                "nonexistent-must-not-spawn",
                "--stats-only",
            ],
            reps,
        )

        rng_rr = random.Random(seed + k)
        with rr_path.open("w", encoding="utf-8") as fh:
            for idx in range(n_queries):
                mask = idx % k
                fh.write(
                    json.dumps(
                        {"id": f"rr-{idx}", "point": _orthant_point(mask, dim, rng_rr)},
                        separators=(",", ":"),
                    )
                    + "\n"
                )

        rng_zipf = random.Random(seed + 1000 + k)
        cdf = _build_zipf_cdf(k, s=1.15)
        with zipf_path.open("w", encoding="utf-8") as fh:
            for idx in range(n_queries):
                mask = _sample_zipf(cdf, rng_zipf)
                fh.write(
                    json.dumps(
                        {"id": f"z-{idx}", "point": _orthant_point(mask, dim, rng_zipf)},
                        separators=(",", ":"),
                    )
                    + "\n"
                )

        for pattern, qpath in (("round_robin", rr_path), ("zipf_1.15", zipf_path)):
            kv_wall, kv_rss, kv_line = _run_median(
                [
                    str(lookup_bin),
                    "molecule-eval",
                    "--graph",
                    str(graph_path),
                    "--axes",
                    axes_arg,
                    "--output",
                    "verdict",
                    "--input",
                    str(qpath),
                    "--capacity",
                    str(k),
                    "--tile-width",
                    "10",
                    "--cache-in",
                    str(cache_path),
                    "--graphula-bin",
                    "nonexistent-must-not-spawn",
                    "--stats-only",
                ],
                reps,
            )
            kv_stats = json.loads(kv_line)["stats"]
            assert kv_stats["cache_misses"] == 0, kv_stats
            assert kv_stats["pure_tile_kv_hits"] == n_queries, kv_stats

            scan_wall, scan_rss, scan_line = _run_median(
                [
                    str(lookup_bin),
                    "molecule-eval",
                    "--graph",
                    str(graph_path),
                    "--axes",
                    axes_arg,
                    "--output",
                    "verdict",
                    "--input",
                    str(qpath),
                    "--capacity",
                    str(k),
                    "--cache-in",
                    str(cache_path),
                    "--graphula-bin",
                    "nonexistent-must-not-spawn",
                    "--stats-only",
                ],
                reps,
            )
            scan_stats = json.loads(scan_line)["stats"]
            assert scan_stats["cache_misses"] == 0, scan_stats

            kv_steady = max(1e-6, kv_wall - kv_startup)
            scan_steady = max(1e-6, scan_wall - scan_startup)
            kv_qps_e2e = n_queries / kv_wall
            scan_qps_e2e = n_queries / scan_wall
            kv_qps_steady = n_queries / kv_steady
            scan_qps_steady = n_queries / scan_steady
            rows.append(
                {
                    "pattern": pattern,
                    "K": k,
                    "dim": dim,
                    "n_queries": n_queries,
                    "kv_startup_ms": round(kv_startup * 1000.0, 2),
                    "kv_wall_ms": round(kv_wall * 1000.0, 2),
                    "kv_steady_ms": round(kv_steady * 1000.0, 2),
                    "kv_qps_e2e": round(kv_qps_e2e, 1),
                    "kv_qps_steady": round(kv_qps_steady, 1),
                    "kv_rss_mb": round(kv_rss, 2) if kv_rss is not None else None,
                    "scan_startup_ms": round(scan_startup * 1000.0, 2),
                    "scan_wall_ms": round(scan_wall * 1000.0, 2),
                    "scan_steady_ms": round(scan_steady * 1000.0, 2),
                    "scan_qps_e2e": round(scan_qps_e2e, 1),
                    "scan_qps_steady": round(scan_qps_steady, 1),
                    "scan_rss_mb": round(scan_rss, 2) if scan_rss is not None else None,
                    "kv_speedup_e2e": round(kv_qps_e2e / scan_qps_e2e, 2),
                    "kv_speedup_steady": round(kv_qps_steady / scan_qps_steady, 2),
                }
            )
    return rows


def _bench_streaming_50d(
    lookup_bin: Path,
    graphula_bin: Path,
    tmp: Path,
    dim: int,
    n_queries: int,
    n_clusters: int,
    reps: int,
    seed: int,
) -> Dict[str, Any]:
    graph_path = tmp / f"orthant_{dim}d.json"
    graph_path.write_text(
        json.dumps(_build_orthant_graph(dim, f"bench-stream-{dim}d")),
        encoding="utf-8",
    )
    axes_arg = ",".join(f"x{i}" for i in range(dim))
    stream_path = tmp / f"stream_{dim}d_{n_queries}.jsonl"

    rng = random.Random(seed)
    cluster_masks = [rng.getrandbits(dim) for _ in range(n_clusters)]
    with stream_path.open("w", encoding="utf-8") as fh:
        for idx in range(n_queries):
            mask = cluster_masks[idx % n_clusters]
            fh.write(
                json.dumps(
                    {"id": f"s-{idx}", "point": _orthant_point(mask, dim, rng)},
                    separators=(",", ":"),
                )
                + "\n"
            )

    stats_cmd = [
        str(lookup_bin),
        "molecule-eval",
        "--graph",
        str(graph_path),
        "--axes",
        axes_arg,
        "--output",
        "verdict",
        "--input",
        str(stream_path),
        "--capacity",
        "256",
        "--tile-width",
        "10",
        "--graphula-bin",
        str(graphula_bin),
        "--stats-only",
    ]
    stats_wall, stats_rss, stats_line = _run_median(stats_cmd, reps)
    stats_obj = json.loads(stats_line)["stats"]

    jsonl_cmd = [
        str(lookup_bin),
        "molecule-eval",
        "--graph",
        str(graph_path),
        "--axes",
        axes_arg,
        "--output",
        "verdict",
        "--input",
        str(stream_path),
        "--capacity",
        "256",
        "--tile-width",
        "10",
        "--graphula-bin",
        str(graphula_bin),
        "--jsonl",
    ]
    jsonl_wall, jsonl_rss, _ = _run_median(jsonl_cmd, reps, devnull_stdout=True)

    return {
        "dim": dim,
        "n_queries": n_queries,
        "n_clusters": n_clusters,
        "stats_only_wall_ms": round(stats_wall * 1000.0, 2),
        "stats_only_qps": round(n_queries / stats_wall, 1),
        "stats_only_rss_mb": round(stats_rss, 2) if stats_rss is not None else None,
        "jsonl_devnull_wall_ms": round(jsonl_wall * 1000.0, 2),
        "jsonl_devnull_qps": round(n_queries / jsonl_wall, 1),
        "jsonl_devnull_rss_mb": round(jsonl_rss, 2) if jsonl_rss is not None else None,
        "rss_scope": "graphula-lookup process only (excludes spawned graphula local-cell subprocesses)",
        "pure_tile_kv_hits": stats_obj["pure_tile_kv_hits"],
        "solid_core_hits": stats_obj["solid_core_hits"],
        "polytope_shell_hits": stats_obj["polytope_shell_hits"],
        "cache_misses": stats_obj["cache_misses"],
        "evictions": stats_obj["evictions"],
        "hit_rate": stats_obj["hit_rate"],
    }


def _bench_eviction_pressure(
    lookup_bin: Path,
    graphula_bin: Path,
    tmp: Path,
    dim: int,
    n_clusters: int,
    capacity: int,
    n_queries: int,
    reps: int,
    seed: int,
) -> Dict[str, Any]:
    """Benchmark >K active clusters under bounded LRU capacity (triggers real evictions)."""
    graph_path = tmp / f"orthant_{dim}d.json"
    if not graph_path.is_file():
        graph_path.write_text(
            json.dumps(_build_orthant_graph(dim, f"bench-orthant-{dim}d")),
            encoding="utf-8",
        )
    axes_arg = ",".join(f"x{i}" for i in range(dim))
    evict_path = tmp / f"evict_{dim}d_{n_clusters}_cap{capacity}.jsonl"
    rng = random.Random(seed)
    cdf = _build_zipf_cdf(n_clusters, s=1.15)
    with evict_path.open("w", encoding="utf-8") as fh:
        for idx in range(n_queries):
            mask = _sample_zipf(cdf, rng)
            fh.write(
                json.dumps(
                    {"id": f"e-{idx}", "point": _orthant_point(mask, dim, rng)},
                    separators=(",", ":"),
                )
                + "\n"
            )

    wall, rss, line = _run_median(
        [
            str(lookup_bin),
            "molecule-eval",
            "--graph",
            str(graph_path),
            "--axes",
            axes_arg,
            "--output",
            "verdict",
            "--input",
            str(evict_path),
            "--capacity",
            str(capacity),
            "--tile-width",
            "10",
            "--graphula-bin",
            str(graphula_bin),
            "--stats-only",
        ],
        reps,
    )
    st = json.loads(line)["stats"]
    return {
        "dim": dim,
        "n_clusters": n_clusters,
        "capacity": capacity,
        "n_queries": n_queries,
        "wall_ms": round(wall * 1000.0, 2),
        "qps": round(n_queries / wall, 1),
        "rss_mb": round(rss, 2) if rss is not None else None,
        "pure_tile_kv_hits": st["pure_tile_kv_hits"],
        "cache_misses": st["cache_misses"],
        "evictions": st["evictions"],
        "cached_atoms": st["cached_atoms"],
        "hit_rate": st["hit_rate"],
    }


def _bench_uniform_noise(
    lookup_bin: Path,
    graphula_bin: Path,
    tmp: Path,
    dim: int,
    n_noise: int,
    reps: int,
    seed: int,
) -> Dict[str, Any]:
    graph_path = tmp / f"orthant_{dim}d.json"
    if not graph_path.is_file():
        graph_path.write_text(
            json.dumps(_build_orthant_graph(dim, f"bench-orthant-{dim}d")),
            encoding="utf-8",
        )
    axes_arg = ",".join(f"x{i}" for i in range(dim))
    noise_path = tmp / f"noise_{dim}d_{n_noise}.jsonl"
    rng = random.Random(seed)
    with noise_path.open("w", encoding="utf-8") as fh:
        for idx in range(n_noise):
            pt = {f"x{i}": str(rng.randint(0, 100)) for i in range(dim)}
            fh.write(json.dumps({"id": f"n-{idx}", "point": pt}, separators=(",", ":")) + "\n")

    wall, rss, line = _run_median(
        [
            str(lookup_bin),
            "molecule-eval",
            "--graph",
            str(graph_path),
            "--axes",
            axes_arg,
            "--output",
            "verdict",
            "--input",
            str(noise_path),
            "--capacity",
            "256",
            "--tile-width",
            "10",
            "--graphula-bin",
            str(graphula_bin),
            "--stats-only",
        ],
        reps,
    )
    st = json.loads(line)["stats"]
    return {
        "dim": dim,
        "n_queries": n_noise,
        "wall_ms": round(wall * 1000.0, 2),
        "qps": round(n_noise / wall, 1),
        "rss_mb": round(rss, 2) if rss is not None else None,
        "total_hits": st["total_hits"],
        "cache_misses": st["cache_misses"],
        "hit_rate": st["hit_rate"],
    }


def main() -> int:
    ap = argparse.ArgumentParser(description="Reproducible molecule-eval throughput & RSS benchmark")
    ap.add_argument(
        "--lookup-bin",
        default=str(ROOT / "target" / "release" / "graphula-lookup"),
    )
    ap.add_argument("--graphula-bin", default=None)
    ap.add_argument("--ks", default="16,64,256,512")
    ap.add_argument("--dim-k", type=int, default=10)
    ap.add_argument("--n-queries-k", type=int, default=50000)
    ap.add_argument("--dim-stream", type=int, default=50)
    ap.add_argument("--n-queries-stream", type=int, default=100000)
    ap.add_argument("--n-clusters", type=int, default=16)
    ap.add_argument("--evict-clusters", type=int, default=300)
    ap.add_argument("--evict-capacity", type=int, default=256)
    ap.add_argument("--evict-queries", type=int, default=5000)
    ap.add_argument("--n-noise", type=int, default=200)
    ap.add_argument("--reps", type=int, default=3)
    ap.add_argument("--seed", type=int, default=2026)
    ap.add_argument("--json", action="store_true")
    args = ap.parse_args()

    lookup_bin = Path(args.lookup_bin)
    if not lookup_bin.is_file():
        raise SystemExit(f"missing release binary: {lookup_bin}")
    graphula_bin = _find_graphula_bin(args.graphula_bin)
    ks = [int(x.strip()) for x in args.ks.split(",") if x.strip()]

    with tempfile.TemporaryDirectory(prefix="glookup_mol_bench_") as td:
        tmp = Path(td)
        k_rows = _bench_k_scaling(
            lookup_bin,
            graphula_bin,
            tmp,
            args.dim_k,
            ks,
            args.n_queries_k,
            args.reps,
            args.seed,
        )
        stream_res = _bench_streaming_50d(
            lookup_bin,
            graphula_bin,
            tmp,
            args.dim_stream,
            args.n_queries_stream,
            args.n_clusters,
            args.reps,
            args.seed,
        )
        evict_res = _bench_eviction_pressure(
            lookup_bin,
            graphula_bin,
            tmp,
            args.dim_k,
            args.evict_clusters,
            args.evict_capacity,
            args.evict_queries,
            args.reps,
            args.seed + 50,
        )
        noise_res = _bench_uniform_noise(
            lookup_bin,
            graphula_bin,
            tmp,
            args.dim_k,
            args.n_noise,
            args.reps,
            args.seed + 99,
        )

    payload = {
        "schema": "graphula-lookup.molecule-bench/v1",
        "reps": args.reps,
        "rss_scope": "graphula-lookup process only (excludes spawned graphula local-cell subprocesses)",
        "k_scaling": k_rows,
        "streaming_high_d": stream_res,
        "eviction_pressure": evict_res,
        "uniform_noise_contrast": noise_res,
    }

    if args.json:
        print(json.dumps(payload, indent=2))
        return 0

    print(
        f"### 1. Warm O(1) Pure Tile KV vs. O(K) LRU Scan "
        f"(D={args.dim_k}D, N={args.n_queries_k:,} queries, median of {args.reps} runs)"
    )
    print(
        "| Pattern | Cache K | KV Load (ms) | KV E2E q/s | KV Steady q/s | "
        "Scan E2E q/s | Scan Steady q/s | Steady Speedup |"
    )
    print("|---|---:|---:|---:|---:|---:|---:|---:|")
    for r in k_rows:
        print(
            f"| {r['pattern']} | {r['K']} | {r['kv_startup_ms']:.2f} | "
            f"{r['kv_qps_e2e']:,.1f} | {r['kv_qps_steady']:,.1f} | "
            f"{r['scan_qps_e2e']:,.1f} | {r['scan_qps_steady']:,.1f} | "
            f"{r['kv_speedup_steady']:.2f}x |"
        )

    print()
    print(
        f"### 2. Streaming High-D Clustered Workload ({stream_res['n_queries']:,} x {stream_res['dim']}D, "
        f"{stream_res['n_clusters']} active regimes, median of {args.reps} runs)"
    )
    print(
        f"- `--stats-only --tile-width 10`: {stream_res['stats_only_wall_ms']:.2f} ms "
        f"({stream_res['stats_only_qps']:,.1f} q/s), peak `graphula-lookup` RSS = {stream_res['stats_only_rss_mb']} MB, "
        f"hits = {stream_res['pure_tile_kv_hits']:,} pure_tile_kv / {stream_res['cache_misses']} misses"
    )
    print(
        f"- `--jsonl --tile-width 10` (to DEVNULL): {stream_res['jsonl_devnull_wall_ms']:.2f} ms "
        f"({stream_res['jsonl_devnull_qps']:,.1f} q/s), peak `graphula-lookup` RSS = {stream_res['jsonl_devnull_rss_mb']} MB"
    )
    print(f"- RSS scope: {stream_res['rss_scope']}")

    print()
    print(
        f"### 3. Bounded LRU Eviction Stress ({evict_res['n_clusters']} Zipf clusters > capacity {evict_res['capacity']}, "
        f"D={evict_res['dim']}D, N={evict_res['n_queries']:,})"
    )
    print(
        f"- wall = {evict_res['wall_ms']:.2f} ms ({evict_res['qps']:,.1f} q/s), "
        f"peak RSS = {evict_res['rss_mb']} MB, hits = {evict_res['pure_tile_kv_hits']:,}, "
        f"misses = {evict_res['cache_misses']}, evictions = {evict_res['evictions']}, "
        f"cached_atoms = {evict_res['cached_atoms']}/{evict_res['capacity']} (hit_rate={evict_res['hit_rate']})"
    )

    print()
    print(
        f"### 4. Honest Contrast: Uniform Random {noise_res['dim']}D Noise "
        f"({noise_res['n_queries']} queries across 2^{noise_res['dim']} orthants)"
    )
    print(
        f"- hits = {noise_res['total_hits']}, misses = {noise_res['cache_misses']} (hit_rate={noise_res['hit_rate']}), "
        f"wall = {noise_res['wall_ms']:.2f} ms ({noise_res['qps']:,.1f} q/s) — "
        f"use `graphula batch --jsonl --jobs N` when queries lack regime locality."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
