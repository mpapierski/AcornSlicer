# /// script
# requires-python = ">=3.10"
# dependencies = ["shapely>=2.1,<3"]
# ///
"""Listing-level mutation checks for check-x1c-retractions.py."""
from pathlib import Path
import runpy
import unittest


verify = runpy.run_path(str(Path(__file__).with_name("check-x1c-retractions.py")))["verify"]


def plan():
    return {
        "deposition": {"segments": 2},
        "retractions": 0,
        "settings": dict(retract_when_changing_layer=True, reduce_infill_retraction=True,
                         sparse_percent=15, skin_mm_s=200),
        "retraction_checks": dict(minimum_um=1000, distance_um=800, speed_mm_s=30,
                                  line_width_um=420, hop_areas_um={}, skipped=[], eligible=0,
                                  wall_proximity_um=450, hop_strategy="Auto", hop_um=400,
                                  above_um=0, below_um=249000, wipe_um=2000, before_percent=0,
                                  lifts=[], internal_um={}, origin_um=[0, 0],
                                  top_passes=[[0, 2]], top_links=[1]),
    }


HEADER = """G90
M83
G1 X0 Y0 Z0.2
; CHANGE_LAYER
; FEATURE: Top surface
; LINE_WIDTH: 0.42
G1 X1.6 Y0 Z0.2 E0.05 F12000
"""
END = "; FEATURE: Custom\n"
DIRECT = "G1 X1.6 Y1.26 Z0.2 F15000"
SECOND = "G1 X0.8 Y1.26 Z0.2 E0.025 F11800"
LISTING = HEADER + DIRECT + "\n" + SECOND + "\n" + END


class TopLinks(unittest.TestCase):
    def test_limit_and_first_layer_override(self):
        result = verify(LISTING, plan())
        self.assertEqual((result["top_links"], result["skipped"], result["pairs"]), (1, 0, 0))
        verify(LISTING.replace("F15000", "E0 F15000"), plan())
        with self.assertRaises(ValueError):
            verify(LISTING.replace("Y1.26", "Y1.261"), plan())
        with self.assertRaises(ValueError):
            verify(LISTING.replace("F15000", "F30001"), plan())

    def test_report_and_membership(self):
        for change in (dict(top_links=[]), dict(top_links=[1, 1]), dict(top_links=[True]),
                       dict(top_links=[2]), dict(top_passes=[[0, 1], [1, 2]]),
                       dict(eligible=1, skipped=[[1, 1, [[1600, 0], [1600, 1260]]]]),
                       dict(lifts=[[1, "Slope", 0]])):
            with self.subTest(change=change), self.assertRaises(ValueError):
                p = plan()
                p["retraction_checks"].update(change)
                verify(LISTING, p)
        p = plan()
        p["retraction_checks"]["top_links"] = []
        with self.assertRaisesRegex(ValueError, "Wrong top link"):
            verify(LISTING.replace("Y1.26", "Y0.377"), p)

    def test_malformed_listing(self):
        for link in ("G1 X1.6 Y0.63 Z0.2 F12000\n" + DIRECT,
                     "G1 X1.6 Y0 Z0.4 F1200\n" + DIRECT,
                     "G1 E-0.8 F1800\n" + DIRECT + "\nG1 E0.8 F1800",
                     DIRECT + " E-0.2", DIRECT + " E0.2",
                     DIRECT + "\n; LINE_WIDTH: 0.43", DIRECT + "\n; FEATURE: Gap infill",
                     DIRECT + "\n; CHANGE_LAYER", ""):
            with self.subTest(link=link), self.assertRaises(ValueError):
                verify(LISTING.replace(DIRECT, link), plan())

    def test_legacy(self):
        p = plan()
        del p["retraction_checks"]["top_links"]
        del p["settings"]["skin_mm_s"]
        self.assertNotIn("top_links", verify(LISTING.replace("Y1.26", "Y0.377"), p))
        with self.assertRaises(ValueError):
            verify(LISTING, p)

    def test_nonfirst_layer_speed(self):
        p = plan()
        p["deposition"]["segments"] = 3
        p["retractions"] = 1
        p["retraction_checks"].update(top_passes=[[1, 3]], top_links=[2])
        listing = HEADER + """; CHANGE_LAYER
G1 E-0.8 F1800
G1 X1.6 Y0 Z0.4 F1200
G1 E0.8 F1800
G1 X0 Y0 Z0.4 E0.05 F11700
G1 X0 Y1.26 Z0.4 F12000
G1 X1.6 Y1.26 Z0.4 E0.05 F11600
""" + END
        verify(listing, p)
        verify(listing.replace("Y1.26 Z0.4 F12000", "Y1.26 Z0.4 F9900"), p)
        with self.assertRaisesRegex(ValueError, "exceeds skin speed"):
            verify(listing.replace("Y1.26 Z0.4 F12000", "Y1.26 Z0.4 F12001"), p)

    def test_only_covered_links_support_wiping(self):
        p = plan()
        p["deposition"]["segments"] = 3
        p["retractions"] = 1
        p["retraction_checks"]["lifts"] = [[2, "Direct", 2]]
        listing = LISTING.removesuffix(END).replace("Y1.26", "Y0.377") + """; CHANGE_LAYER
G1 X1.6 Y0.377 Z0.2 E-0.304 F3000
G1 X1.6 Y0 Z0.2 E-0.143 F3000
G1 E-0.353 F1800
G1 X1.6 Y0 Z0.4 F1200
G1 E0.8 F1800
G1 X2 Y0 Z0.4 E0.01 F12000
""" + END
        self.assertEqual(verify(listing, p)["linked_wipes"], 1)
        uncovered = listing.replace("Y0.377", "Y0.6").replace("0.143", "0.228").replace("0.353", "0.268")
        with self.assertRaisesRegex(ValueError, "Truncated wipe"):
            verify(uncovered, p)


if __name__ == "__main__":
    unittest.main()
