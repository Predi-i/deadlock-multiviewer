"""Regression controls for check-hero-lod.py. No game files."""
import runpy
import unittest
from pathlib import Path

compare = runpy.run_path(str(Path(__file__).with_name("check-hero-lod.py")))["compare"]
import numpy as np


def pair(count=16, pose="bind", crossed=False, collapse=False):
    groups, rows = {}, []
    for side, sign in [("l", -1), ("r", 1)]:
        path = ("root_motion", "pelvis")
        for i, limb in enumerate(["leg_upper", "leg_lower", "ankle"]):
            path += (f"{limb}_{side}",)
            groups[path] = list(range(len(rows), len(rows) + count))
            for f in np.linspace(0, 1, count):
                x = sign * (.2 if not crossed else .2 - .2*(i+f))
                y = i+f if pose != "crouch" else f * .2 + (i % 2)*.3
                rows.append([x, y, f*.02])
    points = np.array(rows)
    return ({pose: points * (0 if collapse else 1)}, groups,
            {k: np.eye(4) for k in groups}, [len(rows)//3])


class LOD(unittest.TestCase):
    def test_simpler_crossed_and_crouched_poses(self):
        for pose in ["bind", "crouch"]:
            summary = compare(pair(pose=pose, crossed=True), pair(4, pose, crossed=True))
            self.assertFalse(summary["collapsed"])
            self.assertIsNotNone(summary["poses"][pose]["legs_L_R_distance"])

    def test_points_collapse_even_with_the_original_palette(self):
        summary = compare(pair(), pair(4, collapse=True), selected=["ankle_l"])
        self.assertIn(["bind", "paired legs"], summary["collapsed"])
        region, = summary["measured"].values()
        self.assertEqual(region["rows"], [16, 4])
        self.assertEqual(region["diameter"]["bind"][1], 0)

    def test_wrong_bind_is_not_an_anatomical_match(self):
        lod = pair()
        next(iter(lod[2].values()))[0, 3] = 1
        with self.assertRaisesRegex(ValueError, "unpaired binds"):
            compare(pair(), lod)

    def test_unknown_lineage_does_not_pass_for_legs(self):
        lod = pair()
        del lod[1][next(k for k in lod[1] if k[-1] == "ankle_r")]
        summary = compare(pair(), lod, selected=["ankle_r"])
        self.assertIsNone(summary["poses"]["bind"]["legs_L_R_distance"])
        self.assertIn(("ankle_r", 16), summary["full_only"])
        region, = summary["measured"].values()
        self.assertEqual(region["rows"], [16, 0])
        self.assertIsNone(region["diameter"]["bind"][1])


if __name__ == "__main__":
    unittest.main()
