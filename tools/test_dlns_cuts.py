import unittest

import numpy as np
from dlns_cuts import chains, insert, play, split_possible
from dlns_plan import delayed
from dlns_trial import project


def scene():
    p = np.zeros((1, 12, 12), bool)
    p[0, :6, 1] = True
    f = np.zeros((1, 4, 12), bool)
    f[0, :, 2] = True
    return {
        "path": np.zeros(96, int),
        "active": np.ones((96, 12), bool),
        "obj": np.zeros((96, 12), bool),
        "contact": np.zeros((96, 12), bool),
        "times": np.arange(8, 20)[None],
        "last": np.arange(18, 22)[None],
        "pair": p,
        "final": f,
    }


class CutTests(unittest.TestCase):
    def test_ceiling(self):
        c = scene()

        def possible():
            return split_possible(c["times"], c["pair"], c["last"], c["final"])[0]

        self.assertTrue(possible())
        c["pair"][0, 3:] = False
        self.assertFalse(possible())
        c["pair"][0, 4, 2] = True
        self.assertTrue(possible())
        c["final"][:] = False
        self.assertFalse(possible())

    def test_two_manual_inputs_with_shared_expiry(self):
        c = scene()
        a = insert(c, [(2, 3), (34, 5), (75, 6)])
        self.assertEqual(a, [(0, 1, False), (12, 2, True), (34, 5, False)])
        path, _ = play(c, a, 4, 24, 6)
        self.assertTrue((path[4:18] == 1).all())
        self.assertTrue((path[18:28] == 2).all())
        self.assertEqual(path[28], 0)
        path, _ = play(c, a, 2, 16, 8)
        self.assertFalse((path == 2).any())
        c["path"][10:] = 4
        path, _ = play(c, a, 4, 24, 4, manual=True)
        self.assertFalse((path == 2).any())
        self.assertEqual(path[10], 4)

    def test_first_camera_already_on_air(self):
        c = scene()
        c["path"][:] = 1
        seq = insert(c, [])
        self.assertEqual(seq, [(12, 2, True)])
        c["path"][7] = -1
        path, takes = play(c, seq, 4, 24, 4)
        self.assertEqual(takes, [])
        np.testing.assert_array_equal(path, c["path"])

    def test_first_camera_blocked_and_single_sufficient(self):
        c = scene()
        c["contact"][0, 0] = True
        self.assertFalse(chains(c))
        c["contact"][:] = False
        c["pair"][0, :5, 2] = True
        self.assertFalse(chains(c))

    def test_baseline_equivalence(self):
        c = scene()
        c["active"][11, 1] = False
        path, _ = play(c, [(0, 1, False), (32, 2, False)], 4, 24, 8)
        np.testing.assert_array_equal(
            path, delayed(c["path"], [(0, 1), (32, 2)], c["active"], 4, 24)
        )

    def test_projection_center_hidden_and_behind(self):
        z = {k: np.zeros((1, 12, 3)) for k in ["look", "cam", "pos"]}
        z["look"][:, :, 2] = -1
        z["cam"][:, :, 1] = 0.55
        z["pos"][0, 1:4, 2] = [-10, 1, -10]
        c = {"path": [0], "framed": np.zeros((1, 12, 12), bool)}
        c["framed"][0, 0, 0:3] = True
        self.assertEqual(project(z, c)[0][0], [[1, 500, 500, 10]])
