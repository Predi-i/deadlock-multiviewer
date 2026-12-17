from pathlib import Path
import tempfile
import unittest

from observer_perf import decisions, process_metrics, profile, q, rows


class Stats(unittest.TestCase):
    def test_tail_and_index_convention(self):
        self.assertIsNone(q([]))
        self.assertEqual(q([3])["p99"], 3)
        self.assertEqual(q([*range(99), 7000])["p99"], 7000)
        self.assertEqual(q([*range(999), 7000])["p99"], 990)
        self.assertEqual(q([*range(999), 7000])["max"], 7000)
        with self.assertRaises(ValueError):
            q([float("nan")])

    def test_actions_do_not_double_count_warmup_holds_or_loops(self):
        step = dict(event="step", action="warming_up", sample_tick=1, planner_us=9)
        offer = dict(step, sample_tick=17, action="offer", decision={}, offer_slot=4)
        shown = dict(step, sample_tick=33, action="keep_current", decision={}, offer_slot=4)
        result = decisions([
            dict(event="open", samples=4, first_tick=1),
            step, offer, shown,
            dict(event="hold", reason="stalled"),
            dict(event="rewind"), step, offer,
        ])
        self.assertEqual(result["steps"], 3)
        self.assertEqual(result["planner_us"]["n"], 2)
        self.assertEqual(result["offers"], [[17, 4]])
        self.assertEqual(result["holds"], {"stalled": 1})
        self.assertEqual(result["unsampled_4hz_bins"], 1)
        self.assertIsNone(decisions([]))
        self.assertEqual(result["internal_gaps_4hz"], 0)
        gap = decisions([dict(step, wall_seconds=0.1), dict(shown, wall_seconds=0.7)])
        self.assertEqual(gap["internal_gaps_4hz"], 1)
        self.assertEqual(gap["first_step_gap_ms"], 600)
        self.assertIsNone(gap["subsequent_step_intervals_ms"])
        trace = decisions([dict(step, wall_seconds=0.1), dict(offer, wall_seconds=9.4),
                           dict(shown, wall_seconds=9.65)])
        self.assertEqual(trace["first_step_gap_ms"], 9300)
        self.assertEqual(trace["subsequent_step_intervals_ms"]["max"], 250)

    def test_profile_splits_not_pooled(self):
        result = profile([
            "[DM_START] bvh cumulative_us=123",
            "[DM_BEFORE_STEADY] prewarm total_us=456",
            "[DM_COST] feed n=10 p50_us=44 p95_us=55 p99_us=66 max_us=77",
            "[DM_COST] feed n=1 p50_us=11 p95_us=11 p99_us=11 max_us=11",
            "[DM_FRAME_GAP] previous_ms=50.012 display_tick=Some(137) index=25",
            "[DM_STEADY] frames=26 p999_ms=50.012 max_ms=50.012 gt33=1 gt50=1 gt125=0 gt250=0",
            "[DM_RIG_COVERAGE] alive=[1, 0] sampled_joints=[4, 0]",
        ])
        self.assertEqual(result["startup_cumulative_us"]["bvh"], 123)
        self.assertEqual(result["before_steady_us"]["prewarm"], 456)
        self.assertEqual(result["cost_blocks"][0]["feed"]["p95_us"], 55)
        self.assertEqual(result["cost_blocks"][1]["feed"]["p95_us"], 11)
        self.assertEqual(result["worst_gaps_ms_index_tick"], [(50.012, 25, "Some(137)")])
        self.assertNotIn("gap_count_mismatch", result)
        self.assertEqual(result["joint_samples"], [4, 0])

    def test_spike_rows_preserve_phases_and_separate_preparation(self):
        def spike(frame, steady, us):
            return f"[DM_SPIKE] frame={frame} steady={steady} us={[*range(14), us]}"

        trace = profile([
            "[DM_PREP] roots=12 textures=20 models=4 overrides=1 elapsed_us=4567",
            spike(3, 'false', 1400000),
            spike(77, 'true', 40000),
            spike(80, 'true', 80000),
        ])
        self.assertEqual(trace['prewarm_passes'][0]['elapsed_us'], 4567)
        self.assertEqual(trace['unmeasured_spikes_us'][0]['prewarm'], 7)
        self.assertEqual(trace['measured_spikes_us'][0]['interval'], 80000)
        self.assertEqual(trace['measured_spikes_us'][0]['frame'], 80)
        with self.assertRaisesRegex(ValueError, 'unrecognized DM_SPIKE'):
            profile(["[DM_SPIKE] frame=1 steady=true us=[222, 333]"])

    def test_steady_sample_filter_and_missing_gpu_counters(self):
        series = [
            dict(elapsed=n * 0.5, cpu_secs=n, peak_working_mib=80,
                 peak_commit_mib=90, working_mib=70 if n < 8 else 45,
                 private_mib=51, handles=12)
            for n in range(50)
        ]
        bench = dict(startup=dict(gpuReadySeconds=1), fps=60, samples=900)
        result = process_metrics(series, bench)
        self.assertEqual(result["cpu_cores"]["p50"], 2)
        self.assertEqual(result["working_mib"]["max"], 45)
        self.assertEqual(result["process_peak_working_mib"], 80)
        self.assertEqual(result["last_minus_first_quarter_handles"], 0)
        self.assertIsNone(result["gpu_busiest_engine_pct"])
        self.assertIsNone(process_metrics([], bench))
        with_encoder = [dict(row, encoder_cpu_secs=row["cpu_secs"] / 2) for row in series]
        extra = process_metrics(with_encoder, bench)
        self.assertEqual(extra["encoder_cpu_cores"]["p50"], 1)
        self.assertEqual(extra["cpu_cores"]["p50"], 2)
        with self.assertRaises(ValueError):
            process_metrics(list(reversed(series)), bench)

    def test_partial_json_must_not_look_like_a_complete_run(self):
        with tempfile.TemporaryDirectory() as root:
            data = Path(root) / "samples.ndjson"
            data.write_text('{"a":1}\n{"a":', encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "samples.ndjson:2"):
                list(rows(data))


if __name__ == "__main__":
    unittest.main()
