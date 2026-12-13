import unittest

import numpy as np
import pandas as pd
from dlns_operator import close_view, cuts_outcomes, finish, role_of_shot, until_input


class OperatorAudit(unittest.TestCase):
    def setUp(self):
        self.path = np.zeros(60, int)
        self.active = np.ones((60, 12), bool)
        self.deaths = pd.DataFrame(
            {"tick": [401], "direct": [True], "killer": [2], "victim": [3]}
        )
        self.ticks = np.arange(60) * 16 + 1
        self.times = np.arange(11, 23)[None, :]
        self.last = np.arange(21, 25)[None, :]
        self.pair = np.ones((1, 12, 12), bool)
        self.final = np.ones((1, 4, 12), bool)

    def test_manual_cancellation_and_no_snapback(self):
        self.path[25:] = 3
        lane, n = until_input(self.path, [(0, 1)], self.active)
        self.assertEqual(n, 1)
        self.assertTrue((lane[4:25] == 1).all())
        self.assertEqual(lane[25], 3)
        for override in [-1, 2]:
            self.path[2] = override
            lane, n = until_input(self.path, [(0, 1)], self.active)
            self.assertEqual(n, 0)
            np.testing.assert_equal(lane, self.path)

    def test_ending_requires_same_visible_pov(self):
        self.path[21] = 1
        last, held = close_view(self.final, self.path, self.last)
        self.assertTrue(last[0])
        self.assertFalse(held[0])
        self.path[24] = -1
        self.assertFalse(close_view(self.final, self.path, self.last)[0][0])

    def test_first_pair_and_substitution(self):
        d = self.deaths
        self.assertEqual(
            role_of_shot(0, 1, self.active, self.times, self.pair, d), ("killer", 401)
        )
        args = (
            self.path,
            [(0, 1)],
            self.active,
            self.ticks,
            self.times,
            self.pair,
            d,
            self.last,
            self.final,
        )
        lane, choices = finish(*args, True)
        self.assertEqual(choices, [(0, 3)])
        self.assertEqual(lane[26], 3)
        self.assertEqual(lane[27], 0)
        self.final[:, -1, 3:] = False
        self.assertEqual(finish(*args, True)[1], [(0, 1)])
        self.active[7, 1] = False
        self.assertEqual(
            role_of_shot(0, 1, self.active, self.times, self.pair, d), ("none", 0)
        )

    def test_six_seconds_right_closed(self):
        self.path[1:] = 1
        row = cuts_outcomes(self.path, self.ticks, self.deaths, ~self.active)
        self.assertEqual(row["quiet_kill6"], 1)
        self.deaths.tick += 1
        self.assertEqual(
            cuts_outcomes(self.path, self.ticks, self.deaths, ~self.active)["kill6"], 0
        )
