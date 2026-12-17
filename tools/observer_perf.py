#!/usr/bin/env python3
"""Read one or more local viewer benchmark directories. No launches, writes or uploads."""

from __future__ import annotations

import argparse
import collections
import itertools
import json
import math
from pathlib import Path
import re
from typing import Iterable


def q(values: Iterable[float]) -> dict | None:
    data = sorted(values)
    n = len(data)
    if not n:
        return None
    if not all(math.isfinite(x) for x in data):
        raise ValueError("nonfinite metric")
    # Same index convention as diagnostics.rs. Never pool percentile summaries.
    return {
        "n": n,
        "min": round(data[0], 4),
        **{f"p{p}": round(data[n * p // 100], 4) for p in (50, 95, 99)},
        "max": round(data[-1], 4),
    }


def rows(path: Path) -> Iterable[dict]:
    if not path.exists():
        return
    with path.open(encoding="utf-8-sig") as file:
        for i, line in enumerate(file, 1):
            try:
                yield json.loads(line)
            except ValueError as exc:
                raise ValueError(f"{path.name}:{i} invalid NDJSON") from exc


def decisions(trace: Iterable[dict]) -> dict | None:
    # Looping at the end of a scene must not count the same offer or warm-up twice.
    starts = list(itertools.takewhile(lambda e: e["event"] != "rewind", trace))
    if not starts:
        return None
    open_event = next((e for e in starts if e["event"] == "open"), {})
    steps = [e for e in starts if e["event"] == "step"]
    planned = [e for e in steps if e.get("decision") is not None]
    ticks = [e["sample_tick"] for e in steps]
    clocks = [v for e in steps if (v := e.get("match_seconds")) is not None]
    frames = open_event.get("samples")
    unsampled = None
    unique = set(ticks)
    if frames is not None and "first_tick" in open_event:
        first = open_event["first_tick"]
        expected = range(first, first + 16 * frames, 16)
        unsampled = frames - sum(t in expected for t in unique)
    if ticks:
        # Count internal holes separately from unplayed tail on a short probe.
        first, last = min(ticks), max(ticks)
        observed = range(first, last + 1, 16)
        holes = len(observed) - sum(t in observed for t in unique)
    else:
        holes = None
    wall = [e.get("wall_seconds") for e in steps]
    return {
        "geometry_us": open_event.get("geometry_us"),
        "planned_samples": frames,
        "steps": len(steps),
        "decisions": len(planned),
        "unsampled_4hz_bins": unsampled,
        "internal_gaps_4hz": holes,
        # First step is latched during loading, before the held clock can advance.
        "first_step_gap_ms": (round(1000 * (wall[1] - wall[0]), 4)
                              if len(wall) > 1 and None not in wall[:2] else None),
        "subsequent_step_intervals_ms": q(
            1000 * (b - a) for a, b in zip(wall[1:], wall[2:]) if a is not None and b is not None
        ),
        "repeated_or_backwards_ticks": sum(b <= a for a, b in zip(ticks, ticks[1:])),
        "tick_bounds": [ticks[0], ticks[-1]] if ticks else None,
        "match_seconds": [clocks[0], clocks[-1]] if clocks else None,
        "actions": dict(collections.Counter(e["action"] for e in steps)),
        "holds": dict(collections.Counter(e["reason"] for e in starts if e["event"] == "hold")),
        "offers": [[e["sample_tick"], e["offer_slot"]] for e in steps if e["action"] == "offer"],
        "planner_us": q(e["planner_us"] for e in planned),
    }


# Keep in lockstep with native/src/perf/phase.rs; reject unknown row shapes.
PHASES = ("feed", "actors", "cameras", "animate", "objectives", "particles",
          "upload_lock", "prewarm", "update", "post_anim", "xform", "visibility",
          "late", "pace", "interval")


def profile(lines: Iterable[str]) -> dict:
    report = {"startup_cumulative_us": {}, "before_steady_us": {}, "cost_blocks": []}
    phases = {}
    runtime_hitches = []
    spikes = {False: [], True: []}
    for line in lines:
        if "[DM_" not in line:
            continue
        if m := re.search(r"\[DM_START\] (\w+) cumulative_us=(\d+)", line):
            report["startup_cumulative_us"][m[1]] = int(m[2])
        if m := re.search(r"\[DM_BEFORE_STEADY\] (\w+) total_us=(\d+)", line):
            report["before_steady_us"][m[1]] = int(m[2])
        if m := re.search(r"\[DM_PREP\] (.+)", line):
            fields = {k: int(v) for k, v in re.findall(r"(\w+)=(\d+)", m[1])}
            report.setdefault("prewarm_passes", []).append(fields)
        if m := re.search(r"\[DM_SPIKE\] frame=(\d+) steady=(true|false) us=(\[.*?\])", line):
            values = json.loads(m[3])
            if len(values) != len(PHASES):
                raise ValueError(f"unrecognized DM_SPIKE width: {len(values)}")
            spikes[m[2] == "true"].append({"frame": int(m[1]), **dict(zip(PHASES, values))})
        if m := re.search(r"\[DM_COST\] (\w+) (.+)", line):
            if m[1] in phases:
                report["cost_blocks"].append(phases)
                phases = {}
            phases[m[1]] = {k: int(v) for k, v in re.findall(r"(\w+)=(\d+)", m[2])}
        if m := re.search(r"\[DM_FRAME_GAP\] previous_ms=([\d.]+) display_tick=(\S+) index=(\d+)", line):
            runtime_hitches.append((float(m[1]), int(m[3]), m[2]))
        if m := re.search(r"\[DM_STEADY\] (.+)", line):
            report["frame_tail"] = {k: float(v) for k, v in re.findall(r"(\w+)=([\d.]+)", m[1])}
        if m := re.search(r"\[DM_RIG_COVERAGE\] alive=(\[.*?\]) sampled_joints=(\[.*?\])", line):
            report["alive_ticks"] = json.loads(m[1])
            report["joint_samples"] = json.loads(m[2])
    if phases:
        report["cost_blocks"].append(phases)
    for measuring, values in spikes.items():
        key = "measured" if measuring else "unmeasured"
        if values:
            report[f"{key}_spikes_us"] = sorted(values, key=lambda x: -x["interval"])[:8]
    if "frame_tail" in report or runtime_hitches:
        report["worst_gaps_ms_index_tick"] = sorted(runtime_hitches, reverse=True)[:8]
        if "frame_tail" in report and len(runtime_hitches) != report["frame_tail"]["gt33"]:
            report["gap_count_mismatch"] = True
    return report


def process_metrics(data: list[dict], bench: dict) -> dict | None:
    if not data:
        return None
    if any(b["elapsed"] <= a["elapsed"] for a, b in zip(data, data[1:])):
        raise ValueError("process samples must be chronological")
    result = {
        "samples": len(data),
        "process_peak_working_mib": max(r["peak_working_mib"] for r in data),
        "process_peak_commit_mib": max(r["peak_commit_mib"] for r in data),
    }
    # Absolute process time, not the app's first Time<Real> update. Suppress
    # startup/tail, require the normal 2.5 s benchmark gate, no cue-audit mode.
    ready = bench["startup"].get("gpuReadySeconds")
    if ready is None or not bench["fps"] or not bench["samples"]:
        return result
    begin = ready + 2.5
    end = begin + bench["samples"] / bench["fps"]
    window = [r for r in data if begin + 1 <= r["elapsed"] < end - 0.5]
    if len(window) < 3:
        return result
    result.update({
        "estimated_interior_elapsed": [window[0]["elapsed"], window[-1]["elapsed"]],
        "cpu_cores": q((b["cpu_secs"] - a["cpu_secs"]) / (b["elapsed"] - a["elapsed"])
                       for a, b in zip(window, window[1:])),
        **{key: q(row[key] for row in window if key in row)
           for key in ("working_mib", "private_mib", "gpu_busiest_engine_pct",
                       "gpu_dedicated_mib", "gpu_shared_mib", "handles", "encoder_private_mib")},
    })
    if all("encoder_cpu_secs" in row for row in window):
        result["encoder_cpu_cores"] = q(
            (b["encoder_cpu_secs"] - a["encoder_cpu_secs"]) / (b["elapsed"] - a["elapsed"])
            for a, b in zip(window, window[1:])
        )
    groups = len(window) // 4
    if groups >= 5:
        for field in ("working_mib", "private_mib", "handles"):
            first = q(r[field] for r in window[:groups])
            last = q(r[field] for r in window[-groups:])
            result[f"last_minus_first_quarter_{field}"] = round(last["p50"] - first["p50"], 3)
    return result


def summarize(path: Path) -> dict:
    bench = json.loads((path / "benchmark.json").read_text(encoding="utf-8-sig"))
    provenance = path / "run.json"
    ephemeral = json.loads(provenance.read_text(encoding="utf-8-sig")) if provenance.exists() else {}
    output = {
        "run": {k: ephemeral.get(k) for k in ("exe_hash", "span", "pov", "seconds", "profile", "code",
                                             "encoder", "encoder_frames", "encoder_observed_hz",
                                             "encoder_shutdown")},
        "benchmark": {k: bench.get(k) for k in (
            "passed", "view", "startup", "samples", "fps", "p50FrameMs", "p95FrameMs",
            "p99FrameMs", "players", "mapReady", "animatedRigs", "animatedPoseFrames",
            "previewHz", "firstTick", "latestTick", "selectedZiplineFrames",
        )},
        "decisions_first_cycle": decisions(rows(path / "steps.ndjson")),
        "process": process_metrics(list(rows(path / "samples.ndjson")), bench),
        "profile": None,
    }
    console = path / "console.log"
    if console.exists():
        with console.open(encoding="utf-8", errors="replace") as stream:
            output["profile"] = profile(stream)
    return output


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("folders", type=Path, nargs="+")
    args = ap.parse_args()
    print(json.dumps([summarize(path) for path in args.folders], indent=2, allow_nan=False))
