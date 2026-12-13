"""Run with python -B tools/test_dlns.py."""

import unittest

import numpy as np
from dlns_check import classify
from dlns_join import align, at, fuse, spans
from dlns_watch import detect


class ObserverTests(unittest.TestCase):
    def test_badges_without_game_hud_and_tied_highlights_abstain(self):
        roi = np.zeros((3, 12, 4))
        roi[:, 2, 0] = 0.95
        roi[1:, :, 1] = 0.9
        roi[1, 8, 0] = 0.85
        self.assertEqual(detect(roi)[0].tolist(), [0, 0, 3])

    def test_conflict_flash_and_missing_frames(self):
        colors = np.array([2, 2, 2, 0, 6, 0, 5, 0])
        names = np.array([2, 2, 4, 0, 6, 0, 0, 5])
        p, mode = fuse(colors, names)
        self.assertEqual(spans(p), [(0, 2, 2), (2, 6, 0), (6, 8, 5)])
        self.assertEqual(mode[2], "conflict")
        self.assertEqual(mode[4], "spike")
        self.assertEqual(at(p, 0.5), 2)
        self.assertEqual(at(p, 1), 0)
        self.assertEqual(at(p, 1.99), 0)
        self.assertEqual(at(p, 2), 5)

    def test_slot_permutation_and_absent_timer(self):
        roi = np.zeros((240, 12, 4))
        for t, slot, hud in [(2, 1, 6), (9, 2, 1), (14, 7, 10)]:
            roi[35 + t * 4 : 35 + (t + 4) * 4, hud - 1, 2] = 0.9
        deaths = [(2, 1, 7, 4, 1, 2), (9, 2, 7, 4, 2, 9), (14, 7, 2, 4, 2, 14)]
        off, order, _, rho = align(roi, deaths, 25)
        self.assertEqual(off, 35)
        self.assertAlmostEqual(rho, 1)
        self.assertEqual(order[[5, 0, 9, 2]].tolist(), [1, 2, 7, 0])

    def test_filtered_events(self):
        row = {
            "pov": "4",
            "held_s": "2",
            "min_pair_2s": "3001",
            "enemies_max_2s": "0",
            "cam_recent_dmg": "-0.0",
            "nearby_deaths": "0",
        }
        self.assertEqual(classify(row, 4, 1), "review")
        self.assertEqual(classify(row, 4, 0), "unresolved")
        self.assertEqual(classify(row, 5, 1), "unresolved")
        self.assertEqual(classify(dict(row, min_pair_2s="3000"), 4, 1), "short_or_near")
        for field in ("enemies_max_2s", "cam_recent_dmg", "nearby_deaths"):
            self.assertEqual(
                classify(dict(row, **{field: "1"}), 4, 1), "competing_context"
            )


if __name__ == "__main__":
    unittest.main()
