import unittest

import numpy as np
import pandas as pd
from dlns_rank import (
    DELAY,
    FEATURES,
    HOLD,
    REST,
    WAIT,
    block,
    candidates,
    equal_budget,
    features,
    pressure_cases,
    recommend,
    run_length,
)


class Ranking(unittest.TestCase):
    def test_seed_and_input_order(self):
        weights = candidates(9)
        self.assertEqual(len(np.unique(weights, axis=0)), 512)
        np.testing.assert_array_equal(weights, candidates(9))
        self.assertEqual(weights.shape[1], len(FEATURES) + 4)

    def test_no_resurrected_credit(self):
        live = np.array([[1, 1], [0, 1], [1, 1], [1, 0]], bool)
        np.testing.assert_array_equal(
            run_length(live), [[1, 3], [0, 2], [2, 1], [1, 0]]
        )
        np.testing.assert_array_equal(
            block(live, np.array([0, 2]), np.array([[1, 3], [4, 2]])), [[1, 3], [2, 0]]
        )

    def test_wait_uses_current_slot_not_future_recording(self):
        rating = np.zeros((100, 12))
        rating[1, 1] = 5
        rating[10, 2] = 6
        rating[10, 3] = 4
        ok = np.ones_like(rating, bool)
        path = np.zeros(100, int)
        cost = np.ones(100)
        self.assertEqual(recommend(rating, ok, path, cost), [(10, 2)])
        path[2:] = 2
        self.assertEqual(recommend(rating, ok, path, cost), [])
        path[1] = -1
        rating[1, 1] = 20
        self.assertEqual(recommend(rating, ok, path, cost), [])

    def test_horizon_and_lockout(self):
        # Survival looks four seconds past impact. Death is observed within
        # 14 bins of the first frame of the setup. Neither exceeds 20 seconds.
        self.assertLessEqual(WAIT + DELAY + HOLD + max(16, 14), 80)
        rating = np.zeros((110, 12))
        rating[[0, REST - 1, REST, 2 * REST], 1] = 5
        offers = recommend(
            rating, np.ones_like(rating, bool), np.zeros(110, int), np.ones(110)
        )
        self.assertEqual(offers, [(0, 1), (REST, 1), (2 * REST, 1)])

    def test_pressure_case_uses_message_maximum(self):
        tick = 1 + 16 * np.arange(160)
        active = np.ones((160, 12), bool)
        data = np.ones((160, 12, 10))
        data[:, :, 6] = 150
        hits = np.array([[960, 0, 6, 170, 1000], [990, 0, 6, 170, 1000]])
        cases = pressure_cases(hits, tick, active, data)
        self.assertEqual(len(cases), 1)
        self.assertTrue(cases[0][3])
        hits[:, 4] = 2000
        self.assertEqual(pressure_cases(hits, tick, active, data), [])
        hits[:, 4] = 1000
        active[62, 6] = False
        self.assertEqual(pressure_cases(hits, tick, active, data), [])

    def test_no_opportunity_behind_cover(self):
        n = 100
        tick = np.arange(n) * 16 + 1
        active = np.ones((n, 12), bool)
        data = np.ones((n, 12, 10))
        data[:, :, 6] = 1000
        hits = np.array([[650, 0, 7, 500, 1000]])
        framed = np.broadcast_to(np.eye(12, dtype=bool), (n, 12, 12)).copy()
        framed[38:50, 2, [0, 7]] = True
        d = pd.DataFrame({"killer": [1], "victim": [8]})
        args = [
            tick,
            data,
            hits,
            active,
            framed,
            np.zeros((n, 12, 3)),
            ~active,
            d,
            np.ones(1, bool),
            np.arange(36, 48)[None, :],
            None,
            np.arange(46, 50)[None, :],
            None,
        ]
        shared = framed[:, :, 0] & framed[:, :, 7]
        args[10] = shared[args[9]]
        args[12] = shared[args[11]]
        f, _, _ = features(*args)
        self.assertGreater(f[24, 2, FEATURES.index("finish")], 0)
        self.assertEqual(f[24, 0, FEATURES.index("finish")], 0)
        self.assertGreater(f[24, 2, FEATURES.index("witness")], 0)
        self.assertLessEqual(f[24, 1].max(), 0)
        args[8] = np.zeros(1, bool)
        self.assertEqual(features(*args)[0][:, :, 0].max(), 0)

    def test_budget_thinning(self):
        data = {"plan": [(0, 1), (8, 3)], "ranked": [(0, 1), (9, 2), (18, 3)]}

        def measure(offers):
            return {"qty": len(offers)}

        rows = equal_budget(data, measure, 42, 4)
        self.assertEqual(len(rows), 8)
        self.assertEqual({r["qty"] for r in rows}, {2})
