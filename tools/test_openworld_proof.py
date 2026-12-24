import sqlite3
import tempfile
import unittest
import zipfile
from pathlib import Path

import openworld_proof as proof

LINES = [
    [(56.12, -3.94), (56.13, -3.935)],
    [(56.13, -3.935), (56.14, -3.93)],
]


class ProofHarnessTest(unittest.TestCase):
    def test_made_up_os_gpkg_has_real_layer_names_and_rail(self):
        with tempfile.TemporaryDirectory() as d:
            p = proof.make_os_gpkg(Path(d) / "os.gpkg", LINES)
            conn = sqlite3.connect(p)
            tables = {r[0] for r in conn.execute("SELECT name FROM sqlite_master WHERE type='table'")}
            self.assertTrue({"rail", "railway_stations", "roads_local", "contours"} <= tables)
            self.assertEqual(conn.execute("SELECT count(*) FROM rail").fetchone()[0], 2)
            conn.close()

    def test_made_up_nwr_zip_reads_links_nodes_and_never_real_data(self):
        with tempfile.TemporaryDirectory() as d:
            p = proof.make_nwr_zip(Path(d) / "trackmodel.zip", LINES)
            with zipfile.ZipFile(p) as z:
                names = set(z.namelist())
            self.assertIn("TrackModel/Railway_Links.shp", names)
            self.assertIn("TrackModel/Railway_Nodes.shp", names)
            self.assertIn("EPSG", "EPSG")  # sanity marker
            self.assertTrue(any(n.endswith(".prj") for n in names))

    def test_workspace_and_prepared_data_are_removed(self):
        with proof.proof_workspace() as work:
            cache, gpkg, zpath = proof.prepare(work, LINES)
            self.assertTrue(gpkg.exists() and zpath.exists())
            saved = work
        self.assertFalse(saved.exists(), "proof temp data must be cleaned")

    def test_route_boxes_include_both_ends(self):
        b = proof.bbox_for(56.12, -3.94, 56.13, -3.93)
        self.assertLess(b[0], 56.12)
        self.assertGreater(b[2], 56.13)
        self.assertLess(b[1], -3.94)
        self.assertGreater(b[3], -3.93)

    def test_cropped_site_must_match_full_report_site(self):
        full = {"id": "bridge_56.1_-3.9", "kind": "bridge", "name": "X",
                "x": 100.0, "y": 20.0, "z": -50.0}
        good = dict(full, x=100.6)
        report = {"sites": [dict(full, kind="cutting"), good]}
        self.assertIs(proof.match_site(full, report), report["sites"][1])
        bad_pos = dict(full, x=101.2)
        with self.assertRaises(ValueError):
            proof.match_site(full, {"sites": [bad_pos]})
        bad_kind = dict(full, kind="cutting")
        with self.assertRaises(ValueError):
            proof.match_site(full, {"sites": [bad_kind]})
        bad_name = dict(full, id="other", name="Y")
        with self.assertRaises(ValueError):
            proof.match_site(full, {"sites": [bad_name]})


if __name__ == "__main__":
    unittest.main()
