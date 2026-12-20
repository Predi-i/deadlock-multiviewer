import copy
import unittest

from observer_warmup import audit, OPEN, FIRST, PREP, ISSUE, STRIDE


def fixture():
    common = {k: OPEN[k] for k in ("match_id", "confirmed_slot", "mode")}
    def step(tick):
        issue = tick == ISSUE
        prepping = PREP <= tick < ISSUE
        return {**common, "event": "step", "sample_tick": tick,
                "display_tick": tick + 1, "wall_seconds": 10+(tick-FIRST)/64,
                "planner_cutoff": tick+1280, "ingress_tick": tick+1281,
                "action": "offer" if issue else "preparing" if prepping else "warming_up",
                "offer_slot": 2 if issue else None,
                "recommended_slot": 3 if issue else 2 if tick == PREP else None}
    return [{"event": "open", **OPEN}, *(step(t) for t in range(FIRST, ISSUE+1, STRIDE))]


class Warmup(unittest.TestCase):
    def test_delivery_is_not_the_raw_recommendation(self):
        r = audit(fixture())
        self.assertTrue(r["passed"])
        self.assertEqual((r["preparation_actions"], r["delivery_slot"], r["planner_slot_at_delivery"]),
                         ({"preparing": 24}, 2, 3))

    def test_hold_even_without_dropped_steps(self):
        rows = fixture()
        h = dict(rows[-3], event="hold", reason="playhead_jump")
        rows.insert(-2, h)
        r = audit(rows)
        self.assertFalse(r["passed"])
        self.assertEqual(r["missing_ticks"], [])
        self.assertIn("hold_during_preparation", r["issues"])

    def test_every_bin_and_only_once(self):
        for op in ("omit", "duplicate", "swap"):
            rows = fixture()
            if op == "omit":
                del rows[-5]
            elif op == "duplicate":
                rows.insert(-5, copy.copy(rows[-5]))
            else:
                rows[-5], rows[-4] = rows[-4], rows[-5]
            with self.subTest(op=op):
                self.assertIn("missing_duplicate_or_unordered_samples", audit(rows)["issues"])

    def test_cannot_repair_first_pass_by_looping(self):
        rows = fixture()
        self.assertFalse(audit(rows[:-1] + [{"event": "rewind"}] + rows)["passed"])

    def test_cannot_mix_slot_mode_match_or_window(self):
        for key, val in (("confirmed_slot", 7), ("match_id", 9), ("mode", "Mix"), ("first_tick", FIRST+1)):
            rows = fixture()
            rows[0][key] = val
            with self.subTest(key=key), self.assertRaises(ValueError):
                audit(rows)
        rows = fixture()
        rows[-5]["mode"] = "Live"
        self.assertIn("source_mode_or_pov_changed", audit(rows)["issues"])

    def test_wrong_delivery_or_stale_preparation(self):
        for idx, key, val, issue in ((-1, "offer_slot", 3, "wrong_or_missing_delivery"),
                                     (-2, "action", "preview", "preparation_interrupted"),
                                     (-3, "display_tick", FIRST, "display_not_current"),
                                     (-4, "ingress_tick", 0, "unverified_or_future_cutoff"),
                                     (-2, "wall_seconds", 0.1, "wall_clock_not_increasing")):
            rows = fixture()
            rows[idx][key] = val
            with self.subTest(key=key):
                self.assertIn(issue, audit(rows)["issues"])


if __name__ == "__main__":
    unittest.main()
