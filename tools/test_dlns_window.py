import unittest

import numpy as np
from dlns_window import exchanges, grade, matched, select


def case(death=24, n=400):
    return {
        "path": np.zeros(n, int),
        "active": np.ones((n, 12), bool),
        "contact": np.zeros((n, 12), bool),
        "obj": np.zeros((n, 12), bool),
        "last": np.arange(death - 4, death)[None],
        "times": np.arange(death - 14, death - 2)[None],
        "pair": np.ones((1, 12, 12), bool),
        "final": np.ones((1, 4, 12), bool),
        "killer": [1],
        "victim": [7],
        "tick": 1 + 16 * np.arange(n),
        "hits": np.array([[161, 1, 7, 500, 1000]]),
        "framed": np.ones((n, 12, 12), bool),
    }


class Window(unittest.TestCase):
    def test_staff_delay_and_broken_hold(self):
        c = case()
        score, ok = grade(c, neutral=4)
        self.assertTrue(ok[6, 1])
        self.assertEqual(score[6, 1], score[6, 7])
        self.assertEqual(score[6, 2] - score[6, 1], 4)
        # Earliest response exits one sample too soon.
        self.assertLess(score[5, 2], score[6, 2])
        c["active"][18, 2] = False
        score, _ = grade(c)
        self.assertLess(score[6, 2], score[6, 3])
        # 8, 8, 6 and 4 intro bins, no credit after the first inactive bin.
        self.assertEqual(score[6, 2], (8 + 8 + 6 + 4) / 4 / 8 * 2)

    def test_two_shots_and_quota(self):
        c = case()
        v = np.zeros_like(c["active"], float)
        v[[0, 15, 32, 64, 96, 240], 1] = [10, 12, 10, 10, 10, 10]
        self.assertEqual(
            select(c, v, c["active"], 6), [(0, 1), (32, 1), (64, 1), (240, 1)]
        )
        c["path"][1:] = 1
        self.assertEqual(select(c, v, c["active"], 6), [(0, 1)])
        c["path"][0] = -1
        self.assertEqual(select(c, v, c["active"], 6), [])

    def test_deadline_and_no_future_recorded_input(self):
        a, b = case(81), case(150)
        for c in (a, b):
            c["pair"][:, :, 0] = False
            c["final"][:, :, 0] = False
        b["active"][80:] = False
        b["contact"][80:] = True
        b["framed"][80:] = False
        b["path"][1:] = 10
        b["hits"] = np.vstack((b["hits"], [1281, 2, 6, 800, 900]))

        def front(c):
            v, ok = grade(c)
            alt = v + 6 * exchanges(c)
            return (
                v[:41],
                alt[:41],
                ok[:41],
                [x for x in select(c, v, ok, 6, extra=alt) if x[0] == 0],
            )

        for x, y in zip(front(a), front(b), strict=True):
            np.testing.assert_array_equal(x, y)

    def test_confrontation_needs_survival_and_both_in_view(self):
        c = case()
        self.assertEqual(exchanges(c)[0, 2], 1)
        c["framed"][:, 2, 7] = False
        self.assertEqual(exchanges(c)[0, 2], 0)
        c["active"][16, 1] = False
        self.assertFalse(exchanges(c).any())

    def test_lull_suppression(self):
        c = case()
        v = np.zeros_like(c["active"], float)
        a = v.copy()
        a[[0, 50, 150], 2] = 10
        self.assertEqual(select(c, v, c["active"], 6, extra=a), [(50, 2)])
        c["obj"][50, 0] = True
        self.assertEqual(select(c, v, c["active"], 6, extra=a), [(150, 2)])

    def test_budget(self):
        m = {"plan": [(1, 1), (40, 2)], "window": [(2, 1)]}
        a = list(matched(m, 33, "window"))
        self.assertEqual(a, list(matched(m, 33, "window")))
        self.assertTrue(all(len(x) == 1 for _, _, x in a))
