#!/usr/bin/env python3
"""Reproducible benchmark for `graphula-lookup molecule-eval` (`graphula-lookup.molecule/v1`).

Measures:
  1. Warm O(1) `pure_tile_kv` (`--tile-width 10`) vs. legacy O(K) LRU scan across cache
     capacities K = 16, 64, 256, 512 (proving flat throughput independent of K).
  2. Streaming 100,000 x 50D clustered workload (`--stats-only` and `--jsonl`) with peak
     RSS measurement via `/usr/bin/time`.
  3. Honest contrast against uniformly random 10D noise spanning disjoint orthants.
"""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import platform
import random
import re
import shutil
import subprocess
import sys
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

    # Balanced binary summation tree to keep expression depth O(log D).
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


def _run_timed(
    cmd: List[str],
    discard_stdout_lines: bool = False,
) -> Tuple[float, Optional[float], str]:
    """Run command, returning (wall_s, max_rss_mb, last_stdout_line)."""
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
    if discard_stdout_lines:
        proc = subprocess.Popen(
            wrapped,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        last_line = ""
        assert proc.stdout is not None
        for line in proc.stdout:
            s = line.strip()
            if s:
                last_line = s
        stderr = proc.stderr.read() if proc.stderr is not None else ""
        rc = proc.wait()
        wall_s = time.perf_counter() - t0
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


def _bench_k_scaling(
    lookup_bin: Path,
    graphula_bin: Path,
    tmp: Path,
    dim: int,
    ks: List[int],
    n_queries: int,
    seed: int,
) -> List[Dict[str, Any]]:
    graph_path = tmp / f"orthant_{dim}d.json"
    graph_path.write_text(
        json.dumps(_build_orthant_graph(dim, f"bench-orthant-{dim}d")),
        encoding="utf-8",
    )
    axes_arg = ",".join(f"x{i}" for i in range(dim))
    rows: List[Dict[str, Any]] = []

    for k in ks:
        if k > (1 << dim):
            raise SystemExit(f"K={k} exceeds 2^{dim}={1 << dim} orthants")
        seed_path = tmp / f"seed_k{k}.jsonl"
        cache_path = tmp / f"cache_k{k}.json"
        queries_path = tmp / f"queries_k{k}.jsonl"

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

        rng = random.Random(seed + k)
        with queries_path.open("w", encoding="utf-8") as fh:
            for idx in range(n_queries):
                mask = idx % k
                fh.write(
                    json.dumps(
                        {"id": f"q-{idx}", "point": _orthant_point(mask, dim, rng)},
                        separators=(",", ":"),
                    )
                    + "\n"
                )

        # 1) Warm O(1) Pure Tile KV (`--tile-width 10`) — must incur 0 misses!
        kv_wall, kv_rss, kv_line = _run_timed(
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
                str(queries_path),
                "--capacity",
                str(k),
                "--tile-width",
                "10",
                "--cache-in",
                str(cache_path),
                "--graphula-bin",
                "nonexistent-must-not-spawn",
                "--stats-only",
            ]
        )
        kv_stats = json.loads(kv_line)["stats"]
        assert kv_stats["cache_misses"] == 0, kv_stats
        assert kv_stats["pure_tile_kv_hits"] == n_queries, kv_stats

        # 2) Legacy O(K) LRU scan (no `--tile-width`) — also 0 misses, full K scan!
        scan_wall, scan_rss, scan_line = _run_timed(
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
                str(queries_path),
                "--capacity",
                str(k),
                "--cache-in",
                str(cache_path),
                "--graphula-bin",
                "nonexistent-must-not-spawn",
                "--stats-only",
            ]
        )
        scan_stats = json.loads(scan_line)["stats"]
        assert scan_stats["cache_misses"] == 0, scan_stats

        kv_qps = n_queries / kv_wall
        scan_qps = n_queries / scan_wall
        rows.append(
            {
                "K": k,
                "dim": dim,
                "n_queries": n_queries,
                "kv_wall_ms": round(kv_wall * 1000.0, 2),
                "kv_qps": round(kv_qps, 1),
                "kv_us_per_q": round((kv_wall * 1e6) / n_queries, 3),
                "kv_rss_mb": round(kv_rss, 2) if kv_rss is not None else None,
                "kv_pure_hits": kv_stats["pure_tile_kv_hits"],
                "scan_wall_ms": round(scan_wall * 1000.0, 2),
                "scan_qps": round(scan_qps, 1),
                "scan_us_per_q": round((scan_wall * 1e6) / n_queries, 3),
                "scan_rss_mb": round(scan_rss, 2) if scan_rss is not None else None,
                "kv_speedup_vs_scan": round(kv_qps / scan_qps, 2),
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

    stats_wall, stats_rss, stats_line = _run_timed(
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
            str(stream_path),
            "--capacity",
            "256",
            "--tile-width",
            "10",
            "--graphula-bin",
            str(graphula_bin),
            "--stats-only",
        ]
    )
    stats_obj = json.loads(stats_line)["stats"]

    jsonl_wall, jsonl_rss, jsonl_line = _run_timed(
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
            str(stream_path),
            "--capacity",
            "256",
            "--tile-width",
            "10",
            "--graphula-bin",
            str(graphula_bin),
            "--jsonl",
        ],
        discard_stdout_lines=True,
    )
    jsonl_obj = json.loads(jsonl_line)["stats"]
    assert stats_obj["pure_tile_kv_hits"] == jsonl_obj["pure_tile_kv_hits"]
    assert stats_obj["cache_misses"] == jsonl_obj["cache_misses"]

    return {
        "dim": dim,
        "n_queries": n_queries,
        "n_clusters": n_clusters,
        "stats_only_wall_ms": round(stats_wall * 1000.0, 2),
        "stats_only_qps": round(n_queries / stats_wall, 1),
        "stats_only_rss_mb": round(stats_rss, 2) if stats_rss is not None else None,
        "jsonl_wall_ms": round(jsonl_wall * 1000.0, 2),
        "jsonl_qps": round(n_queries / jsonl_wall, 1),
        "jsonl_rss_mb": round(jsonl_rss, 2) if jsonl_rss is not None else None,
        "pure_tile_kv_hits": stats_obj["pure_tile_kv_hits"],
        "solid_core_hits": stats_obj["solid_core_hits"],
        "polytope_shell_hits": stats_obj["polytope_shell_hits"],
        "cache_misses": stats_obj["cache_misses"],
        "hit_rate": stats_obj["hit_rate"],
    }


def _bench_uniform_noise(
    lookup_bin: Path,
    graphula_bin: Path,
    tmp: Path,
    dim: int,
    n_noise: int,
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

    wall, rss, line = _run_timed(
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
        ]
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
    ap.add_argument("--n-queries-k", type=int, default=20000)
    ap.add_argument("--dim-stream", type=int, default=50)
    ap.add_argument("--n-queries-stream", type=int, default=100000)
    ap.add_argument("--n-clusters", type=int, default=16)
    ap.add_argument("--n-noise", type=int, default=200)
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
            lookup_bin, graphula_bin, tmp, args.dim_k, ks, args.n_queries_k, args.seed
        )
        stream_res = _bench_streaming_50d(
            lookup_bin,
            graphula_bin,
            tmp,
            args.dim_stream,
            args.n_queries_stream,
            args.n_clusters,
            args.seed,
        )
        noise_res = _bench_uniform_noise(
            lookup_bin, graphula_bin, tmp, args.dim_k, args.n_noise, args.seed + 99
        )

    payload = {
        "schema": "graphula-lookup.molecule-bench/v1",
        "k_scaling": k_rows,
        "streaming_high_d": stream_res,
        "uniform_noise_contrast": noise_res,
    }

    if args.json:
        print(json.dumps(payload, indent=2))
        return 0

    print("### 1. Warm O(1) Pure Tile KV vs. O(K) LRU Scan (D={}D, N={:,} queries)".format(args.dim_k, args.n_queries_k))
    print("| Cache K | KV (`--tile-width 10`) q/s | KV us/q | KV RSS (MB) | Legacy Scan q/s | Scan us/q | KV Speedup |")
    print("|---:|---:|---:|---:|---:|---:|---:|")
    for r in k_rows:
        rss_s = f"{r['kv_rss_mb']:.2f}" if r["kv_rss_mb"] is not None else "n/a"
        print(
            f"| {r['K']} | {r['kv_qps']:,.1f} | {r['kv_us_per_q']:.3f} | {rss_s} | "
            f"{r['scan_qps']:,.1f} | {r['scan_us_per_q']:.3f} | {r['kv_speedup_vs_scan']:.2f}x |"
        )

    print()
    print(
        f"### 2. Streaming High-D Clustered Workload ({stream_res['n_queries']:,} x {stream_res['dim']}D, "
        f"{stream_res['n_clusters']} active regimes)"
    )
    print(
        f"- `--stats-only --tile-width 10`: {stream_res['stats_only_wall_ms']:.2f} ms "
        f"({stream_res['stats_only_qps']:,.1f} q/s), peak RSS = {stream_res['stats_only_rss_mb']} MB, "
        f"hits = {stream_res['pure_tile_kv_hits']:,} pure_tile_kv / {stream_res['cache_misses']} misses"
    )
    print(
        f"- `--jsonl --tile-width 10`:      {stream_res['jsonl_wall_ms']:.2f} ms "
        f"({stream_res['jsonl_qps']:,.1f} q/s), peak RSS = {stream_res['jsonl_rss_mb']} MB"
    )

    print()
    print(
        f"### 3. Honest Contrast: Uniform Random {noise_res['dim']}D Noise ({noise_res['n_queries']} queries across 2^{noise_res['dim']} orthants)"
    )
    print(
        f"- hits = {noise_res['total_hits']}, misses = {noise_res['cache_misses']} (hit_rate={noise_res['hit_rate']}), "
        f"wall = {noise_res['wall_ms']:.2f} ms ({noise_res['qps']:,.1f} q/s) — use `graphula batch --jsonl --jobs N` when queries lack regime locality."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
