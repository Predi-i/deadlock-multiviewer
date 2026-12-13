import itertools
import unittest

import numpy as np
from dlns_plan import (
    FUTURE,
    GAP,
    HOLD,
    LAST,
    REACTION,
    WINDOW,
    ceiling,
    choose,
    count,
    delayed,
    oracle,
    replace_mask,
    schedule,
    score_shots,
    sustained,
)


class Planning(unittest.TestCase):
    def test_partial_window_selects_correct_camera_and_time(self):
        score = np.zeros((80, 12))
        active = np.ones_like(score, bool)
        obj = np.zeros((80, 12, 4), bool)
        times = np.arange(12)[None, :]
        pair = np.zeros((1, 12, 12), bool)
        pair[0, :4, 9] = True
        pair[0, 4:8, 1] = True
        weight = np.array([9.0])
        values = score_shots(
            score, obj, active, replace_mask(active), times, pair, weight
        )
        self.assertEqual(values[0, 0].argmax(), 1)
        self.assertLess(values[0, 0, 9], 0)
        self.assertGreater(values[0, 0, 1], 0)
        self.assertLess(values[1, 0, 1], 0)

    def test_ceiling_matches_exhaustive_with_budgets(self):
        gains = np.array([2, 4, 0, 2, 3, 1, 1, 5, 0, 0, 3])
        for gap in (1, 3, 5):
            best = [0] * 5
            for k in range(1, len(best)):
                scores = [
                    sum(gains[list(ix)])
                    for ix in itertools.combinations(range(len(gains)), k)
                    if all(b - a >= gap for a, b in itertools.pairwise(ix))
                ]
                best[k] = max([best[k - 1], *scores])
            self.assertEqual(ceiling(gains, 4, gap), best)

    def test_one_event_cannot_be_changed_by_two_offers(self):
        self.assertGreaterEqual(GAP, HOLD + WINDOW - 1)
        self.assertLess(LAST, 2 * GAP)
        self.assertLessEqual(LAST + REACTION + HOLD + WINDOW + 4, FUTURE)

    def test_action_now_must_have_own_value(self):
        x = np.zeros(80)
        x[35] = 10
        self.assertFalse(schedule(x)[0])
        x[0] = 4
        x[10] = 6
        self.assertTrue(schedule(x)[0])
        self.assertFalse(schedule(x, 10)[0])
        x[35] = 1
        self.assertFalse(schedule(x)[0])

    def test_unknown_does_not_count_or_trigger(self):
        path = np.full(40, -1)
        times = np.arange(12)[None, :]
        pair = np.ones((1, 12, 12), bool)
        self.assertEqual(count(times, pair, path)[0], 0)
        self.assertFalse(sustained(times, pair, path)[0])
        mask = replace_mask(np.ones((40, 12), bool))
        _, offers = choose(np.ones((*mask.shape[:2], 12)), path, mask, LAST)
        self.assertFalse(offers)

    def test_oracle_matches_replayed_candidates(self):
        rng = np.random.default_rng(411)
        path = rng.integers(0, 12, 64)
        times = np.array([np.arange(t, t + 12) for t in (3, 7, 25, 48)])
        pair = rng.random((4, 12, 12)) < 0.32
        known = np.array([True, True, False, True])
        active = rng.random((len(path), 12)) > 0.05

        def total(lane):
            return int(((count(times, pair, lane) >= 4) & known).sum())

        bound = oracle(times, pair, path, active, replace_mask(active), known)
        for t, gain in enumerate(bound):
            possible = [
                total(delayed(path, [(t, k)], active, REACTION)) - total(path)
                for k in range(12)
                if active[t, k] and path[t] != k
            ]
            self.assertEqual(gain, max(0, *possible))

    def test_sustained_requires_same_late_slot(self):
        times = np.arange(12)[None, :]
        path = np.arange(12)
        pair = np.ones((1, 12, 12), bool)
        self.assertFalse(sustained(times, pair, path)[0])
        path[-4:] = 2
        self.assertTrue(sustained(times, pair, path)[0])

    def test_future_observer_choices_do_not_change_first_offer(self):
        path = np.zeros(100, int)
        mask = replace_mask(np.ones((100, 12), bool))
        value = np.zeros((*mask.shape[:2], 12))
        value[0, 0, 1] = 1
        value[30, 2, 3] = 5
        a = choose(value, path, mask, LAST)[1]
        path[1:] = 2
        b = choose(value, path, mask, LAST)[1]
        self.assertEqual(a[0], (0, 1))
        self.assertEqual(a[0], b[0])
