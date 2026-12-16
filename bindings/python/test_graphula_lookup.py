import os
import unittest
from decimal import Decimal
from pathlib import Path

from graphula_lookup import GraphulaLookupClient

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

    def test_raw_float_rejected_fail_closed(self) -> None:
        with self.assertRaises(TypeError):
            self.client.locate(ATLAS, 12.5, "10")
        with self.assertRaises(ValueError):
            self.client.locate(ATLAS, Decimal("NaN"), "10")
        with self.assertRaises(ValueError):
            self.client.locate(ATLAS, Decimal("Infinity"), "10")


if __name__ == "__main__":
    unittest.main()
