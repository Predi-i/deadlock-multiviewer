#!/usr/bin/env python3
"""Read the first pass of the 144508467 local Scenes cue regression. Never launches the viewer."""

from __future__ import annotations

import argparse
from collections import Counter
import itertools
import json
import math
from pathlib import Path

from observer_perf import rows


FIRST, LAST = 19873, 23073
PREP, ISSUE, STRIDE = 20001, 20385, 16
OPEN = {"match_id": 144508467, "confirmed_slot": 4, "mode": "Scenes",
        "first_tick": FIRST, "last_tick": LAST, "review_only": False}


def audit(trace):
    # A later loop is not a second chance to pass startup.
    events = list(itertools.takewhile(lambda e: e.get("event") != "rewind", trace))
    opens = [i for i, e in enumerate(events) if e.get("event") == "open"]
    if opens != [0]:
        raise ValueError("expected exactly one initial open")
    if any(events[0].get(k) != v for k, v in OPEN.items()):
        raise ValueError("wrong match, POV, source, mode or window")
    issues, hold_rows, first_step = [], [], None
    observed, steps = [], {}
    clocks = []
    active = False
    for e in events[1:]:
        kind = e.get("event")
        if kind == "step":
            tick = e.get("sample_tick")
            if type(tick) is not int:
                raise ValueError("step missing integer sample_tick")
            if first_step is None:
                first_step = tick
            if tick >= PREP:
                active = True
            if tick > ISSUE:
                break
        if not active:
            continue
        if any(e.get(k) != v for k, v in OPEN.items() if k in ("match_id", "confirmed_slot", "mode")):
            issues.append("source_mode_or_pov_changed")
        if kind == "hold":
            hold_rows.append({"display_tick": e.get("display_tick"), "reason": e.get("reason")})
            continue
        if kind != "step":
            issues.append("unexpected_event")
            continue
        observed.append(tick)
        steps[tick] = e
        wall = e.get("wall_seconds")
        if isinstance(wall, (int, float)) and math.isfinite(wall):
            clocks.append(wall)
        else:
            issues.append("missing_wall_clock")
        shown, cut, ingress = e.get("display_tick"), e.get("planner_cutoff"), e.get("ingress_tick")
        if type(shown) is not int or not (tick <= shown < tick + STRIDE):
            issues.append("display_not_current")
        if type(cut) is not int or type(ingress) is not int or cut > ingress:
            issues.append("unverified_or_future_cutoff")
        if tick == ISSUE:
            break

    if first_step != FIRST:
        issues.append("trace_does_not_begin_at_window_start")
    expected = list(range(PREP, ISSUE + 1, STRIDE))
    if observed != expected:
        issues.append("missing_duplicate_or_unordered_samples")
    if any(b <= a for a, b in zip(clocks, clocks[1:])):
        issues.append("wall_clock_not_increasing")
    if hold_rows:
        issues.append("hold_during_preparation")
    preparation = [steps[t] for t in expected[:-1] if t in steps]
    if any(e.get("action") != "preparing" or e.get("offer_slot") is not None for e in preparation):
        issues.append("preparation_interrupted")
    # recommended_slot is the *current* raw planner suggestion, NOT the reserved
    # angle. While preparing it can become None. At delivery it can be #3 even
    # though the operator is correctly offered the reserved #2.
    if steps.get(PREP, {}).get("recommended_slot") != 2:
        issues.append("wrong_initial_suggestion")
    delivered = steps.get(ISSUE, {})
    if delivered.get("action") != "offer" or delivered.get("offer_slot") != 2:
        issues.append("wrong_or_missing_delivery")
    return {"passed": not issues, "issues": sorted(set(issues)),
            "fixture": OPEN, "range": [PREP, ISSUE], "expected_preparation_samples": len(expected)-1,
            "preparation_actions": dict(Counter(e.get("action", "missing") for e in preparation)),
            "missing_ticks": sorted(set(expected)-set(observed)), "holds": hold_rows,
            "delivery_slot": delivered.get("offer_slot"),
            "planner_slot_at_delivery": delivered.get("recommended_slot"),
            "max_step_wall_gap_ms": round(max((b-a for a,b in zip(clocks, clocks[1:])), default=0)*1000, 3) if len(clocks)>1 else None}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace", type=Path, nargs="+")
    args = parser.parse_args()
    reports = []
    for path in args.trace:
        try:
            result = audit(rows(path))
        except (ValueError, KeyError, TypeError, OSError) as exc:
            result = {"passed": False, "error": str(exc)}
        reports.append({"path": str(path), **result})
    print(json.dumps(reports, indent=2))
    return int(any(not row["passed"] for row in reports))


if __name__ == "__main__":
    raise SystemExit(main())
