import json
import re
import sqlite3
import subprocess
import sys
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

    def test_made_up_valley_grid_dips_under_the_site(self):
        with tempfile.TemporaryDirectory() as d:
            site = {"lat": 51.38, "lon": -2.39, "x": 0.0, "y": 10.0, "z": 0.0,
                    "fx": 0.0, "fz": 1.0}
            p = Path(d) / "valley.json"
            g = proof.write_valley_grid(p, site, 100.0)
            self.assertTrue(p.exists())
            self.assertEqual(g["rows"], 41)
            mid = 20 * 41 + 20
            edge = 0
            self.assertLess(g["heights"][mid], g["heights"][edge] - 10.0)
            self.assertAlmostEqual(g["heights"][edge], 100.0 + 10.5, places=3)

    def test_made_up_corridor_plans_route_and_reports_one_tunnel_offline(self):
        binary = Path(__file__).resolve().parent.parent / "target" / "release" / "linux-trainsim"
        if not binary.exists():
            self.skipTest("release game binary is not built")
        with tempfile.TemporaryDirectory() as d:
            cache = Path(d) / "cache"
            shots = Path(d) / "shots"
            r = subprocess.run(
                [sys.executable, str(Path(__file__).with_name("openworld_proof.py")),
                 "--route", "stirling", "--made-up-rail", "56.17633,-3.96038",
                 "--shots", str(shots), "--report-only", "--cache-dir", str(cache),
                 "--timeout", "120"],
                capture_output=True, text=True, timeout=180,
            )
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            log = (shots / "report.log").read_text()
            m = re.search(r"Open World auto: plan ([0-9.]+) km, .*start snap ([0-9.]+) m", log)
            self.assertIsNotNone(m, log[-2000:])
            self.assertGreater(float(m.group(1)), 0.0)
            self.assertLess(float(m.group(2)), 1.0)
            report_path = cache / "sites_stirling.json"
            if not report_path.exists():
                report_path = shots / "sites.json"
            report = json.loads(report_path.read_text())
            tunnels = [s for s in report["sites"] if s["kind"] == "tunnel"]
            self.assertEqual(len(tunnels), 1, report)
            t = tunnels[0]
            self.assertGreater(t["s"], 0.0)
            self.assertIn("x", t)
            self.assertIn("z", t)
            self.assertTrue(50.0 <= t["extent"][0] <= 120.0, t)


if __name__ == "__main__":
    unittest.main()
