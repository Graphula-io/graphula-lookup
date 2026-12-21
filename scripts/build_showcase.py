#!/usr/bin/env python3
"""Builds the zero-backend interactive WASM showcase site and optional single-file HTML bundle."""

from __future__ import annotations

import argparse
import base64
import json
import shutil
from pathlib import Path
from typing import Any, Dict, List

ROOT = Path(__file__).resolve().parents[1]


def _covtype_default_specs_and_records(sample_path: Path | None) -> Dict[str, str]:
    v1_spec = {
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
    v2_spec = {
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

    if sample_path is not None:
        raw_lines = [line for line in sample_path.read_text(encoding="utf-8").splitlines() if line.strip()]
        records_jsonl = "\n".join(raw_lines[:400]) + "\n"
    else:
        rows: List[str] = []
        idx = 1
        for e in range(2050, 3850, 220):
            for s in range(4, 62, 11):
                for f in (250, 1200, 2200, 3800):
                    rows.append(
                        json.dumps(
                            {"id": f"terrain_{idx:03d}", "elevation": e, "slope": s, "fire_dist": f},
                            separators=(",", ":"),
                        )
                    )
                    idx += 1
        records_jsonl = "\n".join(rows) + "\n"

    return {
        "v1SpecStr": json.dumps(v1_spec, indent=2),
        "v2SpecStr": json.dumps(v2_spec, indent=2),
        "recordsJsonl": records_jsonl,
    }


def _llm_batch_preset() -> List[Dict[str, Any]]:
    return [
        {
            "id": "wire_01",
            "headline": "Grid operator publishes audited Q4 capacity filing",
            "params": {"source_trust": "88", "velocity": "72", "age_hours": "6"},
            "base_uncertainty": {"source_trust": "3", "velocity": "3", "age_hours": "1"},
        },
        {
            "id": "wire_02",
            "headline": "Port authority updates berth outage schedule notice",
            "params": {"source_trust": "82", "velocity": "64", "age_hours": "8"},
            "base_uncertainty": {"source_trust": "4", "velocity": "4", "age_hours": "1"},
        },
        {
            "id": "wire_03",
            "headline": "Regional transit bulletin notes signal delay spike",
            "params": {"source_trust": "62", "velocity": "58", "age_hours": "6"},
            "base_uncertainty": {"source_trust": "3", "velocity": "3", "age_hours": "1"},
        },
        {
            "id": "wire_04",
            "headline": "Anonymous rumor thread with unverified leak claim",
            "params": {"source_trust": "14", "velocity": None, "age_hours": None},
            "base_uncertainty": {"source_trust": "2", "velocity": "0", "age_hours": "0"},
        },
        {
            "id": "wire_05",
            "headline": "Archived municipal water report posted last week",
            "params": {"source_trust": "72", "velocity": None, "age_hours": "65"},
            "base_uncertainty": {"source_trust": "3", "velocity": "0", "age_hours": "2"},
        },
        {
            "id": "wire_06",
            "headline": "Wire snippet awaiting velocity telemetry readout",
            "params": {"source_trust": "60", "velocity": None, "age_hours": "12"},
            "base_uncertainty": {"source_trust": "2", "velocity": "0", "age_hours": "1"},
        },
        {
            "id": "wire_07",
            "headline": "Unattributed spam repost mimicking weather alert",
            "params": {"source_trust": "10", "velocity": "15", "age_hours": "24"},
            "base_uncertainty": {"source_trust": "2", "velocity": "3", "age_hours": "2"},
        },
        {
            "id": "wire_08",
            "headline": "Small blog alleges freight bridge inspection pause",
            "params": {"source_trust": "22", "velocity": "45", "age_hours": "10"},
            "base_uncertainty": {"source_trust": "4", "velocity": "3", "age_hours": "1"},
        },
        {
            "id": "wire_09",
            "headline": "Local desk tracks downtown fiber conduit repair",
            "params": {"source_trust": "50", "velocity": "68", "age_hours": "12"},
            "base_uncertainty": {"source_trust": "3", "velocity": "3", "age_hours": "1"},
        },
        {
            "id": "wire_10",
            "headline": "Two-day-old supply bulletin gaining late pickup",
            "params": {"source_trust": "76", "velocity": "55", "age_hours": "58"},
            "base_uncertainty": {"source_trust": "2", "velocity": "3", "age_hours": "3"},
        },
        {
            "id": "wire_11",
            "headline": "Low-signal press note summarizing routine merger",
            "params": {"source_trust": "45", "velocity": "10", "age_hours": "30"},
            "base_uncertainty": {"source_trust": "4", "velocity": "4", "age_hours": "2"},
        },
        {
            "id": "wire_12",
            "headline": "Emergency hydrology office issues levee status brief",
            "params": {"source_trust": "85", "velocity": "85", "age_hours": "4"},
            "base_uncertainty": {"source_trust": "3", "velocity": "3", "age_hours": "1"},
        },
        {
            "id": "wire_13",
            "headline": "Historical rail timetable correction catalog entry",
            "params": {"source_trust": "35", "velocity": "28", "age_hours": "68"},
            "base_uncertainty": {"source_trust": "3", "velocity": "3", "age_hours": "2"},
        },
        {
            "id": "wire_14",
            "headline": "Trade wire reports sudden chip fab maintenance",
            "params": {"source_trust": "64", "velocity": "48", "age_hours": "2"},
            "base_uncertainty": {"source_trust": "3", "velocity": "3", "age_hours": "1"},
        },
        {
            "id": "wire_15",
            "headline": "Mid-tier digest recaps regional airport gate shift",
            "params": {"source_trust": "40", "velocity": "30", "age_hours": "40"},
            "base_uncertainty": {"source_trust": "4", "velocity": "4", "age_hours": "2"},
        },
        {
            "id": "wire_16",
            "headline": "Malformed sensor packet with out-of-range trust",
            "params": {"source_trust": "110", "velocity": "50", "age_hours": "10"},
            "base_uncertainty": {"source_trust": "2", "velocity": "2", "age_hours": "1"},
        },
    ]


def _oblique_cal_pairs_jsonl() -> str:
    rows: List[str] = []
    for i in range(48):
        t = (i % 16) - 8
        n = (i % 5) - 2
        # Strongly anti-correlated along oblique risk cliff slope
        rx = t * 2
        ry = int(round(-t * 2.2)) + n
        rows.append(
            json.dumps(
                {
                    "id": f"cal_{i:02d}",
                    "actual": {"signal_a": str(rx), "signal_b": str(ry)},
                    "predicted": {"signal_a": "0", "signal_b": "0"},
                },
                separators=(",", ":"),
            )
        )
    return "\n".join(rows) + "\n"


def _extract_samples() -> Dict[str, str]:
    return {
        "clean": (
            "| source | trust | velocity | age |\n"
            "| --- | --- | --- | --- |\n"
            "| wire_a | 86 pts | 74 % | 5 hours |\n"
        ),
        "missing": (
            "Dispatch note:\n"
            "source_trust: 14 pts, velocity: n/a, age_hours: unknown\n"
        ),
        "conflict": (
            "Initial alert — trust: 58 +/- 2, velocity: 52..62, age: 4h\n"
            "Update: trust = 70\n"
        ),
    }


def build_presets(covtype_sample: Path | None) -> Dict[str, Any]:
    return {
        "news3d": {
            "v1SpecStr": (ROOT / "fixtures" / "news-triage-3d-v1.json").read_text(encoding="utf-8"),
            "v2SpecStr": (ROOT / "fixtures" / "news-triage-3d-v2.json").read_text(encoding="utf-8"),
            "recordsJsonl": (ROOT / "fixtures" / "news-triage-3d-records.jsonl").read_text(encoding="utf-8"),
        },
        "csv2d": {
            "rulesCsv": (ROOT / "fixtures" / "tiered-slo-rules.csv").read_text(encoding="utf-8"),
            "recordsJsonl": (ROOT / "fixtures" / "sample-records.jsonl").read_text(encoding="utf-8"),
        },
        "oblique2d": {
            "atlasJson": (ROOT / "fixtures" / "oblique-risk-atlas2d.json").read_text(encoding="utf-8"),
            "recordsJsonl": (
                '{"id":"ob_01","signal_a":"25","signal_b":"25"}\n'
                '{"id":"ob_02","signal_a":"40","signal_b":"20"}\n'
                '{"id":"ob_03","signal_a":"55","signal_b":"45"}\n'
                '{"id":"ob_04","signal_a":"75","signal_b":"60"}\n'
            ),
            "calPairsJsonl": _oblique_cal_pairs_jsonl(),
        },
        "covtype3d": _covtype_default_specs_and_records(covtype_sample),
        "llmBatch": _llm_batch_preset(),
        "newsTiersJson": (ROOT / "fixtures" / "news-triage-3d-tiers.json").read_text(encoding="utf-8"),
        "newsExtractSchemaJson": (ROOT / "fixtures" / "news-triage-extract-schema.json").read_text(encoding="utf-8"),
        "extractSamples": _extract_samples(),
    }


def _safe_json_for_html_script(payload: Dict[str, Any]) -> str:
    return json.dumps(payload, separators=(",", ":")).replace("</", "<\\/")


def validate_offline_html(html: str) -> None:
    stripped = html.replace("http://www.w3.org/2000/svg", "")
    if "http://" in stripped or "https://" in stripped:
        raise ValueError("unexpected external http/https reference in showcase HTML")


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument(
        "--wasm",
        default=str(ROOT / "target" / "wasm32-unknown-unknown" / "release" / "graphula_lookup_ffi.wasm"),
    )
    ap.add_argument("--out-dir", default=None, help="Output directory for multi-file static WASM showcase")
    ap.add_argument("--standalone", default=None, help="Output single-file offline HTML with inline WASM")
    ap.add_argument("--covtype-sample", default=None, help="Optional real covertype 3D JSONL for Mode 3")
    args = ap.parse_args()

    if not args.out_dir and not args.standalone:
        raise SystemExit("pass at least one of --out-dir or --standalone")

    wasm_path = Path(args.wasm)
    if not wasm_path.is_file():
        raise SystemExit(
            f"missing wasm binary {wasm_path}; run `cargo build --release --target wasm32-unknown-unknown -p graphula-lookup-ffi`"
        )

    cov_sample = Path(args.covtype_sample) if args.covtype_sample else None
    presets = build_presets(cov_sample)
    presets_json = _safe_json_for_html_script(presets)

    index_tpl = (ROOT / "showcase" / "index.html").read_text(encoding="utf-8")
    style_css = (ROOT / "showcase" / "style.css").read_text(encoding="utf-8")
    app_js = (ROOT / "showcase" / "app.js").read_text(encoding="utf-8")

    if args.out_dir:
        out_dir = Path(args.out_dir)
        out_dir.mkdir(parents=True, exist_ok=True)
        site_html = index_tpl.replace(
            '<script id="showcase-presets" type="application/json">{}</script>',
            f'<script id="showcase-presets" type="application/json">{presets_json}</script>',
        )
        validate_offline_html(site_html)
        (out_dir / "index.html").write_text(site_html, encoding="utf-8")
        (out_dir / "style.css").write_text(style_css, encoding="utf-8")
        (out_dir / "app.js").write_text(app_js, encoding="utf-8")
        shutil.copy2(wasm_path, out_dir / "graphula_lookup_ffi.wasm")

    if args.standalone:
        wasm_b64 = base64.b64encode(wasm_path.read_bytes()).decode("ascii")
        safe_app_js = app_js.replace("</", "<\\/")
        standalone_html = (
            index_tpl.replace(
                '<link rel="stylesheet" href="style.css" />',
                f"<style>\n{style_css}\n</style>",
            )
            .replace(
                '<script id="showcase-presets" type="application/json">{}</script>',
                f'<script id="showcase-presets" type="application/json">{presets_json}</script>\n'
                f'<script>window.__GRAPHULA_WASM_B64__ = "{wasm_b64}";</script>',
            )
            .replace(
                '<script src="app.js"></script>',
                f"<script>\n{safe_app_js}\n</script>",
            )
        )
        validate_offline_html(standalone_html)
        st_path = Path(args.standalone)
        st_path.parent.mkdir(parents=True, exist_ok=True)
        st_path.write_text(standalone_html, encoding="utf-8")

    print(
        json.dumps(
            {
                "kind": "showcase_build",
                "wasm_bytes": wasm_path.stat().st_size,
                "out_dir": args.out_dir,
                "standalone": args.standalone,
            }
        )
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
