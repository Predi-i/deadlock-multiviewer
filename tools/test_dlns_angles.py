import unittest

import numpy as np
from dlns_compare import contest, pressure, same_triggers, supplement
from dlns_geometry import line, make_scene, visible


class CameraTest(unittest.TestCase):
    def test_wall_only_before_target(self):
        scene = make_scene(np.array([[[1, -2, -2], [1, 2, -2], [1, 0, 2]]]))
        self.assertEqual(
            line(scene, np.zeros((2, 3)), np.array([[0.5, 0, 0], [2, 0, 0]])).tolist(),
            [True, False],
        )

    def test_partial_cover(self):
        rays = np.array([[31, 31.5, 32, 90, 90], [31, 32, 32, 90, 90], [1, 1, 1, 1, 1]])
        self.assertEqual(
            visible(rays, np.array([25, 25, 26])).tolist(), [True, False, False]
        )

    def test_pressure_edges_and_reversed_roles(self):
        hits = np.array([[32, 0, 1, 40, 100]])
        damage = pressure(hits, np.array([0, 1, 64, 65]), 32)
        self.assertEqual(damage[:, 0, 1].tolist(), [0, 40, 40, 0])
        view = np.zeros_like(damage, bool)
        view[:, 2, :2] = True
        data = np.ones((4, 12, 10)) * 100

        def score(d):
            return contest(view, np.ones((4, 12), bool), d, data)[0]

        np.testing.assert_equal(score(damage), score(damage.transpose(0, 2, 1)))
        self.assertEqual(np.count_nonzero(score(damage)), 2)

    def test_protect_object_and_red_cues(self):
        path = np.zeros(40, int)
        obj = np.ones((40, 12, 4), bool)
        score = np.zeros((40, 12))
        score[:, 2] = 1
        alive = np.ones_like(score, bool)
        signals = [(0, 10, 14, 1)]
        out, _ = same_triggers(score, alive, path, obj, signals)
        np.testing.assert_equal(out, path)
        old = path.copy()
        old[14:30] = 1
        out, _ = supplement(score, alive, path, ~obj, old, signals, 4)
        np.testing.assert_equal(out[14:30], old[14:30])
