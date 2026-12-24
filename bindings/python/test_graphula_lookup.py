import os
import unittest
from decimal import Decimal
from pathlib import Path

from graphula_lookup import GraphulaLookupClient, NativeCond3DIndex, NativeRegimeIndex, discover_ffi_library

ROOT = Path(__file__).resolve().parents[2]
ATLAS = ROOT / "fixtures" / "tiered-slo-atlas2d.json"
RECORDS = ROOT / "fixtures" / "sample-records.jsonl"


class TestGraphulaLookupPython(unittest.TestCase):
    def setUp(self) -> None:
        self.client = GraphulaLookupClient(
            os.environ.get("GRAPHULA_LOOKUP_BIN")
            or str(ROOT / "target" / "release" / "graphula-lookup")
        )

    def test_locate_partial_cliff_band_and_counterfactual(self) -> None:
        loc = self.client.locate(ATLAS, "10", "10", records=RECORDS, k=5)
        self.assertEqual(loc["status"], "determined")
        self.assertEqual(loc["verdict"], "healthy")
        self.assertEqual(loc["cliff_violations"], 0)

        part = self.client.partial(ATLAS, "y", "80", records=RECORDS)
        self.assertEqual(part["status"], "determined")
        self.assertTrue(part["early_exit"])
        self.assertEqual(part["verdict"], "shed")

        cb = self.client.cliff_band(ATLAS, RECORDS, "5", limit=10)
        self.assertGreater(cb["total_hits"], 0)

        cf = self.client.counterfactual(ATLAS, "5", "5", "shed", records=RECORDS, k=3)
        self.assertEqual(cf["status"], "determined")
        self.assertTrue(cf["certified_target_regime"])

        st = self.client.stats(ATLAS, records=RECORDS)
        self.assertEqual(st["kind"], "stats")
        self.assertEqual(st["n_regimes"], 6)
        self.assertGreater(st["in_domain_records"], 0)

    def test_persistent_session_and_error_recovery(self) -> None:
        with self.client.open_session(ATLAS, records=RECORDS) as sess:
            loc = sess.locate("95", "10", k=3)
            self.assertEqual(loc["verdict"], "shed")
            part = sess.partial("y", "80")
            self.assertTrue(part["early_exit"])
            cb = sess.cliff_band("5", limit=10)
            self.assertGreater(cb["total_hits"], 0)
            cf = sess.counterfactual("5", "5", "shed", k=3)
            self.assertTrue(cf["certified_target_regime"])
            st = sess.stats()
            self.assertEqual(st["n_regimes"], 6)

            with self.assertRaises(RuntimeError):
                sess.locate("10", "10", k=-1)
            # Worker remains alive after structured error response
            ok_loc = sess.locate("10", "10", k=3)
            self.assertEqual(ok_loc["verdict"], "healthy")

            bl = sess.batch_locate(
                [{"x": "10", "y": "10"}, {"x": "95", "y": "10", "k": 1}, {"x": "150", "y": "50"}],
                default_k=3,
            )
            self.assertEqual(bl["kind"], "batch_locate")
            self.assertEqual(bl["count"], 3)
            self.assertEqual(bl["results"][0]["verdict"], "healthy")
            self.assertEqual(bl["results"][1]["verdict"], "shed")
            self.assertEqual(bl["results"][2]["status"], "outsideScope")

            bp = sess.batch_partial([("y", "80"), ("x", "50")])
            self.assertEqual(bp["count"], 2)
            self.assertTrue(bp["results"][0]["early_exit"])
            self.assertFalse(bp["results"][1]["early_exit"])

            with self.assertRaises(TypeError):
                sess.batch_locate([{"x": 12.5, "y": "10"}])

            with self.assertRaises(RuntimeError):
                sess.reload(atlas=ROOT / "fixtures" / "missing-atlas.json", records=None)
            self.assertEqual(sess.stats()["n_regimes"], 6)

            rel = sess.reload(atlas=ROOT / "fixtures" / "oblique-risk-atlas2d.json", records=None)
            self.assertEqual(rel["status"], "ok")
            self.assertEqual(rel["stats"]["n_regimes"], 3)
            self.assertEqual(rel["stats"]["n_records"], 0)

    def test_raw_float_rejected_fail_closed(self) -> None:
        with self.assertRaises(TypeError):
            self.client.locate(ATLAS, 12.5, "10")
        with self.assertRaises(ValueError):
            self.client.locate(ATLAS, Decimal("NaN"), "10")
        with self.assertRaises(ValueError):
            self.client.locate(ATLAS, Decimal("Infinity"), "10")

    def test_native_ctypes_ffi_parity_and_raw_batch(self) -> None:
        discover_ffi_library()
        with NativeRegimeIndex.from_files(ATLAS, RECORDS) as native:
            loc_cli = self.client.locate(ATLAS, "10", "10", records=RECORDS, k=5)
            loc_ffi = native.locate("10", "10", k=5)
            self.assertEqual(loc_ffi, loc_cli)

            part_cli = self.client.partial(ATLAS, "y", "80", records=RECORDS)
            part_ffi = native.partial("y", "80")
            self.assertEqual(part_ffi, part_cli)

            cb_cli = self.client.cliff_band(ATLAS, RECORDS, "5", limit=10)
            cb_ffi = native.cliff_band("5", limit=10)
            self.assertEqual(cb_ffi, cb_cli)

            cf_cli = self.client.counterfactual(ATLAS, "5", "5", "shed", records=RECORDS, k=3)
            cf_ffi = native.counterfactual("5", "5", "shed", k=3)
            self.assertEqual(cf_ffi, cf_cli)

            st_cli = self.client.stats(ATLAS, records=RECORDS)
            st_ffi = native.stats()
            self.assertEqual(st_ffi, st_cli)

            mb_cli = self.client.mine_boundary(ATLAS, RECORDS, eps="5", limit=5, k=2)
            mb_ffi = native.mine_boundary("5", limit=5, k=2)
            self.assertEqual(mb_ffi, mb_cli)
            self.assertGreater(mb_ffi["mined_count"], 0)
            self.assertEqual(mb_ffi["certified_count"], mb_ffi["mined_count"])

            self.assertEqual(native.locate_regime_rat(52, 1, 174, 7), 3)
            self.assertIsNone(native.locate_regime_rat(150, 1, 10, 1))
            rid, nbrs = native.locate_knn_raw_rat(10, 1, 10, 1, k=3)
            self.assertEqual(rid, 0)
            self.assertGreaterEqual(len(nbrs), 1)

            rids, cnts, bnbrs = native.batch_locate_knn_raw_rat(
                [10, 95, 150], [1, 1, 1], [10, 10, 50], [1, 1, 1], k=2
            )
            self.assertEqual(list(rids), [0, 5, -1])
            self.assertGreaterEqual(cnts[0], 1)
            self.assertEqual(cnts[2], 0)
            self.assertGreaterEqual(bnbrs[0].dist_sq, 0.0)

            with self.assertRaises(TypeError):
                native.locate(12.5, "10")
            with self.assertRaises(RuntimeError):
                native.locate_regime_rat(10, 0, 10, 1)

            class Bad2DArray:
                ndim = 2
                dtype = "int64"
                flags = {"C_CONTIGUOUS": True}
                ctypes = object()

            with self.assertRaises(ValueError):
                native.batch_locate_knn_raw_rat(Bad2DArray(), [1], [10], [1], k=1)

        with NativeRegimeIndex.from_rational_arrays(
            ATLAS.read_bytes(), [10, 95], [1, 1], [10, 10], [1, 1]
        ) as arr_idx:
            self.assertEqual(arr_idx.stats()["in_domain_records"], 2)
            self.assertEqual(arr_idx.locate_regime_rat(95, 1, 10, 1), 5)

        with self.assertRaises(RuntimeError):
            NativeRegimeIndex.from_rational_arrays(
                ATLAS.read_bytes(), [10], [0], [10], [1]
            )

    def test_m2_diff_multi_and_raw_float_fail_closed(self) -> None:
        v2 = ROOT / "fixtures" / "tiered-slo-v2-atlas2d.json"
        diff = self.client.diff_atlas(ATLAS, v2, RECORDS, eps="5", limit=10)
        self.assertEqual(diff["kind"], "diff_atlas")
        self.assertGreater(diff["flipped_count"], 0)

        manifest = ROOT / "fixtures" / "multi-4d-fleet.json"
        multi_recs = ROOT / "fixtures" / "multi-4d-records.jsonl"
        ml = self.client.multi_locate(
            manifest,
            axes={
                "load_pct": "11",
                "error_rate_bps": "11",
                "queue_depth": "11",
                "retry_rate_bps": "11",
            },
            circumstances={"service_tier": "standard"},
            records=multi_recs,
            k=3,
        )
        self.assertEqual(ml["status"], "determined")
        self.assertEqual(ml["verdict"], "healthy")
        self.assertEqual(ml["cliff_violations"], 0)

        mp = self.client.multi_partial(
            manifest,
            axes={"error_rate_bps": "80"},
            circumstances={"service_tier": "standard"},
        )
        self.assertEqual(mp["status"], "determined")
        self.assertTrue(mp["early_exit"])
        self.assertEqual(mp["verdict"], "shed")

        with self.assertRaises(TypeError):
            self.client.multi_partial(manifest, axes={"error_rate_bps": 80.5})

    def test_m3_rules_and_cond3d(self) -> None:
        rules_csv = ROOT / "fixtures" / "tiered-slo-rules.csv"
        compiled = self.client.compile_rules(rules_csv)
        self.assertEqual(compiled["graph_id"], "tiered-slo-csv-v1")
        self.assertEqual(len(compiled["adjacencies"]), 6)

        spec3d = ROOT / "fixtures" / "fleet-3d-policy.json"
        recs3d = ROOT / "fixtures" / "fleet-3d-records.jsonl"

        sl = self.client.cond3d_slice(spec3d, "z", "50")
        self.assertEqual(sl["kind"], "cond3d_slice")
        self.assertGreaterEqual(len(sl["critical_z"]), 3)

        loc = self.client.cond3d_locate(spec3d, "20", "20", "10", records=recs3d, k=3)
        self.assertEqual(loc["status"], "inDomain")
        self.assertEqual(loc["verdict"], "healthy")
        self.assertEqual(loc["cliff_violations"], 0)
        self.assertEqual(len(loc["neighbors"]), 3)

        part_z = self.client.cond3d_partial(spec3d, z="90")
        self.assertEqual(part_z["status"], "determined")
        self.assertTrue(part_z["early_exit"])
        self.assertEqual(part_z["verdict"], "shed")

        part_xy = self.client.cond3d_partial(spec3d, x="10", y="10")
        self.assertEqual(part_xy["status"], "unresolved")
        self.assertEqual(len(part_xy["intervals_1d"]), 2)
        self.assertEqual(part_xy["intervals_1d"][0]["verdict"], "healthy")

        ffi_atlas = NativeRegimeIndex.compile_rules_bytes(rules_csv.read_bytes())
        self.assertEqual(ffi_atlas["graph_id"], "tiered-slo-csv-v1")
        ffi_part = NativeRegimeIndex.cond3d_partial_bytes(spec3d.read_bytes(), z="90")
        self.assertEqual(ffi_part["verdict"], "shed")
        self.assertTrue(ffi_part["early_exit"])

        with self.assertRaises(TypeError):
            self.client.cond3d_partial(spec3d, z=90.5)

    def test_m4_cond3d_native_diff_and_counterfactual(self) -> None:
        v1 = ROOT / "fixtures" / "fleet-3d-policy.json"
        v2 = ROOT / "fixtures" / "fleet-3d-v2-policy.json"
        recs = ROOT / "fixtures" / "fleet-3d-records.jsonl"

        diff = self.client.cond3d_diff(v1, v2, recs, eps="5", limit=20)
        self.assertEqual(diff["kind"], "cond3d_diff")
        self.assertEqual(diff["flipped_count"], 5)
        self.assertGreaterEqual(len(diff["slab_flips"]), 1)

        cf = self.client.cond3d_counterfactual(v1, "20", "20", "10", "shed", records=recs, k=3)
        self.assertEqual(cf["kind"], "cond3d_counterfactual")
        self.assertTrue(cf["certified_target_regime"])
        self.assertIsNotNone(cf["l2_dist"])
        self.assertEqual(len(cf["target_point"]), 3)

        bench = self.client.cond3d_bench(v1, n_records=2000, n_queries=100)
        self.assertEqual(bench["kind"], "cond3d_bench")
        self.assertEqual(bench["cliff_violations"], 0)

        ffi_diff = NativeCond3DIndex.cond3d_diff_bytes(
            v1.read_bytes(), v2.read_bytes(), recs.read_bytes(), eps="5", limit=20
        )
        self.assertEqual(ffi_diff["flipped_count"], 5)

        ffi_cf = NativeCond3DIndex.cond3d_counterfactual_bytes(
            v1.read_bytes(), "20", "20", "10", "shed", records_bytes=recs.read_bytes(), k=3
        )
        self.assertTrue(ffi_cf["certified_target_regime"])

        with NativeCond3DIndex.from_rational_arrays(
            v1.read_bytes(),
            [10, 20, 60, 70],
            [1, 1, 1, 1],
            [10, 20, 40, 50],
            [1, 1, 1, 1],
            [10, 10, 50, 90],
            [1, 1, 1, 1],
        ) as idx3:
            verdict_buf, cnt_buf, nbr_buf = idx3.batch_locate_knn_raw_rat(
                [15, 70], [1, 1], [15, 50], [1, 1], [10, 90], [1, 1], k=2
            )
            self.assertEqual(list(cnt_buf), [2, 1])
            self.assertEqual(int(nbr_buf[0].rec_idx), 0)
            self.assertGreaterEqual(int(verdict_buf[0]), 0)
            self.assertNotEqual(int(verdict_buf[0]), int(verdict_buf[1]))
            with self.assertRaises(OverflowError):
                idx3.batch_locate_knn_raw_rat([2**63], [1], [1], [1], [1], [1], k=1)

        from fractions import Fraction as _Frac
        import json as _json
        rec_rows = [_json.loads(line) for line in recs.read_text(encoding="utf-8").splitlines() if line.strip()]
        fx = [_Frac(str(r.get("error_rate", r.get("x")))) for r in rec_rows]
        fy = [_Frac(str(r.get("latency", r.get("y")))) for r in rec_rows]
        fz = [_Frac(str(r.get("queue_depth", r.get("z")))) for r in rec_rows]
        arr_diff = NativeCond3DIndex.cond3d_diff_rational_arrays(
            v1.read_bytes(),
            v2.read_bytes(),
            [f.numerator for f in fx],
            [f.denominator for f in fx],
            [f.numerator for f in fy],
            [f.denominator for f in fy],
            [f.numerator for f in fz],
            [f.denominator for f in fz],
            eps="5",
            limit=20,
        )
        self.assertEqual(arr_diff["flipped_count"], ffi_diff["flipped_count"])
        self.assertEqual(arr_diff["transition_matrix"], ffi_diff["transition_matrix"])
        self.assertEqual(arr_diff["slab_flips"], ffi_diff["slab_flips"])
        with self.assertRaises(RuntimeError):
            NativeCond3DIndex.cond3d_diff_rational_arrays(
                v1.read_bytes(), v2.read_bytes(), [1], [0], [1], [1], [1], [1], eps="5", limit=5
            )
        with self.assertRaises(OverflowError):
            NativeCond3DIndex.cond3d_diff_rational_arrays(
                v1.read_bytes(), v2.read_bytes(), [2**63], [1], [1], [1], [1], [1], eps="5", limit=5
            )

    def test_m7_box_queries_and_live_policy_updates(self) -> None:
        fixtures = ROOT / "fixtures"
        a1 = fixtures / "tiered-slo-atlas2d.json"
        a2 = fixtures / "tiered-slo-v2-atlas2d.json"
        r2 = fixtures / "sample-records.jsonl"
        s1 = fixtures / "fleet-3d-policy.json"
        s2 = fixtures / "fleet-3d-v2-policy.json"
        r3 = fixtures / "fleet-3d-records.jsonl"

        b2 = self.client.box_query(a1, 5, 15, 5, 15)
        self.assertTrue(b2["invariant"])
        self.assertFalse(b2["escalate"])
        self.assertEqual(b2["verdict"], "healthy")

        b3 = self.client.cond3d_box(s1, 80, 90, 10, 20, 10, 20)
        self.assertFalse(b3["invariant"])
        self.assertTrue(b3["escalate"])

        with self.client.open_session(a1, records=r2) as sess:
            sb = sess.box_query(85, 95, 5, 15)
            self.assertFalse(sb["invariant"])
            up2 = sess.update_atlas(a2)
            self.assertEqual(up2["kind"], "policy_update")
            self.assertEqual(up2["new_graph_id"], "tiered-slo-policy-v2")

        with NativeRegimeIndex.from_files(a1, r2) as nidx2:
            self.assertTrue(nidx2.box_query(5, 15, 5, 15)["invariant"])
            with self.assertRaises(RuntimeError):
                nidx2.update_atlas(b"{bad")
            up2_n = nidx2.update_atlas(a2.read_bytes())
            self.assertEqual(up2_n["kind"], "policy_update")
            self.assertEqual(nidx2.stats()["graph_id"], "tiered-slo-policy-v2")

        from fractions import Fraction as _Frac
        import json as _json
        rec_rows = [_json.loads(line) for line in r3.read_text(encoding="utf-8").splitlines() if line.strip()]
        fx = [_Frac(str(r.get("error_rate", r.get("x")))) for r in rec_rows]
        fy = [_Frac(str(r.get("latency", r.get("y")))) for r in rec_rows]
        fz = [_Frac(str(r.get("queue_depth", r.get("z")))) for r in rec_rows]
        with NativeCond3DIndex.from_rational_arrays(
            s1.read_bytes(),
            [f.numerator for f in fx],
            [f.denominator for f in fx],
            [f.numerator for f in fy],
            [f.denominator for f in fy],
            [f.numerator for f in fz],
            [f.denominator for f in fz],
        ) as nidx3:
            self.assertTrue(nidx3.box_query(10, 20, 10, 20, 5, 15)["invariant"])
            with self.assertRaises(RuntimeError):
                nidx3.update_spec(b"{}")
            up3_n = nidx3.update_spec(s2.read_bytes())
            self.assertEqual(up3_n["kind"], "cond3d_policy_update")
            self.assertEqual(up3_n["records_flipped"], 5)

    def test_m8_batch_eval_and_2d_named_axes(self) -> None:
        fixtures = ROOT / "fixtures"
        a1 = fixtures / "tiered-slo-atlas2d.json"
        a2 = fixtures / "tiered-slo-v2-atlas2d.json"
        s1 = fixtures / "fleet-3d-policy.json"
        s2 = fixtures / "fleet-3d-v2-policy.json"

        rows2 = (
            b'{"id":"r1","params":{"load_pct":"10","error_rate_bps":"10"}}\n'
            b'{"id":"r2","params":{"load_pct":null,"error_rate_bps":"80"}}\n'
            b'{"id":"r3","params":{"load_pct":"90","error_rate_bps":"10"},"uncertainty":{"load_pct":"5","error_rate_bps":"5"}}\n'
        )
        rep2 = self.client.batch_eval_2d(a1, rows2)
        self.assertEqual(rep2["kind"], "batch_eval")
        self.assertEqual(rep2["early_exit_count"], 1)
        cmp2 = self.client.batch_eval_2d(a1, rows2, compare=a2, drifted_only=True)
        self.assertEqual(cmp2["kind"], "batch_eval_compare")

        nrep2 = NativeRegimeIndex.batch_eval_2d(a1.read_bytes(), rows2)
        self.assertEqual(nrep2["determined_count"], rep2["determined_count"])
        with self.assertRaises(RuntimeError):
            NativeRegimeIndex.batch_eval_2d(a1.read_bytes(), b'{"id":"bad","params":{"load_pct":1.2}}\n')

        rows3 = (
            b'{"id":"q1","params":{"error_rate":null,"latency":null,"queue_depth":"90"}}\n'
            b'{"id":"q2","params":{"error_rate":"20","latency":"20","queue_depth":"10"},"uncertainty":{"error_rate":"5","latency":"5","queue_depth":"5"}}\n'
        )
        rep3 = self.client.batch_eval_3d(s1, rows3)
        self.assertEqual(rep3["determined_count"], 2)
        ncmp3 = NativeCond3DIndex.batch_eval_3d(s1.read_bytes(), rows3, compare_spec_bytes=s2.read_bytes())
        self.assertEqual(ncmp3["kind"], "batch_eval_compare")

    def test_m10_convex_calibrate_tiers_and_extract(self) -> None:
        fixtures = ROOT / "fixtures"
        ob = fixtures / "oblique-risk-atlas2d.json"
        n1 = fixtures / "news-triage-3d-v1.json"
        tiers = fixtures / "news-triage-3d-tiers.json"
        schema = fixtures / "news-triage-extract-schema.json"

        hull = '[["40","15"],["44","19"],["20","41"],["16","37"]]'
        cq = self.client.convex_query(ob, hull)
        self.assertTrue(cq["invariant"])
        self.assertEqual(cq["verdict"], "clear")
        with self.assertRaises(RuntimeError):
            self.client.convex_query(ob, '[["0","0"],["10","0"],["5","3"],["10","10"],["0","10"]]')

        pairs = "\n".join(
            f'{{"id":"c{i}","actual":{{"signal_a":"{((i % 12) - 6) * 2}","signal_b":"{-((i % 12) - 6) * 2 + ((i % 3) - 1)}"}},"predicted":{{"signal_a":"0","signal_b":"0"}}}}'
            for i in range(24)
        ).encode("utf-8")
        cal = self.client.calibrate_2d("signal_a", "signal_b", pairs, alpha="0.10", shape="hull")
        self.assertEqual(cal["shape"], "hull")
        self.assertGreaterEqual(cal["empirical_cal_coverage"], 0.85)
        cal_rat = self.client.calibrate_2d("signal_a", "signal_b", pairs, alpha="1/10", shape="hull")
        self.assertEqual(cal_rat, cal)

        trows = b'{"id":"t1","tiers":{"source_trust":"untrusted","velocity":null,"age_hours":null}}\n'
        te = self.client.tier_eval_3d(n1, tiers, trows)
        self.assertEqual(te["coarse_early_exit_count"], 1)

        ex = self.client.extract_facets(schema, "trust: 15 pts, velocity: n/a, age: 4h\n", doc_id="b1", spec=n1)
        self.assertEqual(ex["extracted_count"], 2)
        self.assertEqual(ex["eval"]["early_exit_count"], 1)

        ex_pt = self.client.extract_facets(schema, "trust: 86 pts, velocity: 74 %, age: 5 hours\n", doc_id="b2", spec=n1)
        ev = ex_pt["eval"]
        self.assertEqual(ev["determined_count"], 1)
        self.assertEqual(ev["escalated_count"], 0)
        it = ev["items"][0]
        self.assertEqual(it["mode"], "point")
        self.assertEqual(it["status"], "determined")
        self.assertEqual(it["verdict"], "auto_publish")
        self.assertTrue(it["invariant"])
        self.assertFalse(it["escalate"])


if __name__ == "__main__":
    unittest.main()
