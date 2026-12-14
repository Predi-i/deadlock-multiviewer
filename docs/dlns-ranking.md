# DLNS · camera scoring experiment

[Previous planner](dlns-planning.md) · [endings audit](dlns-operator.md). Offline, fixed recordings and original WIP. No changes to the native viewer. An offer changes the recorded slot after 1 s for up to 6 s, releasing on inactivity. Rejoin the original path, no operator feedback. Regrade all methods with these timings, including old red onsets and previous planner, whose internal selection windows remain unchanged.

## Before looking at test results

Train on #68 six maps and #67 NA finals two maps. Evaluate all 512 deterministic scrambled Sobol vectors (seed 68067) on all eight. Select by total joint successes +0.5 per uninterrupted ending +0.55 per exchange +0.45 per critical escape −0.10 per offer −0.18 per incoming slot getting a kill within 6 s −0.07 per lost PvP second −0.15 per displaced objective-proxy second −2 per offer above 1.15 per game minute across training. These are editorial preferences. Refit leaving out each map, including the workload penalty, as a diagnostic. Candidate 72 won in five of eight folds. Leave-one-map-out totals were 220 joint, 197 uninterrupted, 207 exchanges. This is a sampled search, not an optimality proof.

The frozen weights in raw feature units are setup 3.93, ending 8.87, team contact 2.04, burst 4.26, low HP survival 0.21, economic or numerical upset 0.28, third POV 1.60, contact 0.16, persistence 1.93, objective 1.03, quiet start −0.61. Require a gain above 6.85 plus 1.48 after recent change or gap, 0.03 during visible combat, 3.65 near a tracked objective. Relative sizes depend on normalization. No claim that these are human preference weights.

Every 250 ms grade 12 cameras, skip invalid starts, never carry through death. Use pair visibility from the five-point model, contact and relative damage, visible 2v2 or larger exchanges, low HP followed by survival, visible death windows and objective proximity. No hero rules. Visibility gates rewards. Compare current gain to later starts over seven seconds against the same current slot. Require eight seconds between offers. The deepest dependency is 28 + 4 + 23 + 16 samples (17.75 s), within 20 s if all events arrive on time. No future recorded switch is used in picking. Use raw damage message field 11 for target maximum HP. Legacy frame maximum can fall far below observed HP. Existing baseline unchanged.

## Measures

- Joint requires the two participants in frame for four of twelve setup bins before −0.5 s, and again in the final available sample before death. Held requires both on a single POV in all four last bins. Only fully identified observed windows count. Slots, death ticks, collision and FOV approximate the broadcast. The grader and ranker share the same visibility model.
- Exchanges require two or more incoming hits, ≥300 and ≥25% max HP in three seconds, both target and primary attacker active throughout ±6 s. Keep separated peaks by recipient (≥10 s), with ≥1.5 s pair coverage in four seconds. These windows can overlap other action and each other. Critical means HP reaches ≤20%. Neither survival nor pressure proves a spectacular save. The grader uses separate fixed thresholds, not the ranking score.
- Matched counts offers whose proposed slot equals the destination of an adjacent known DLNS change within ±2 s of simulated take. All-cut statistics include synthetic returns. For a cost check remove random offers per map to equal counts for both planners over 32 seeded trials without refitting. This tests quantity, not optimal targeting under a budget.

## Result on held-out footage

No retuning on [#65](https://www.youtube.com/watch?v=u1u03ypaNhg) and [#66](https://www.youtube.com/watch?v=zpCifl6aDK8). These are new productions with overlapping teams and HUD. The fitted NA finals contain 244 deaths. Use 177 with the whole setup and ending identified, plus 270 comparable exchange windows. Two undistinguishable slots on map 140025286 caused 514 abstentions. Timer correlations 0.911–0.965 measure alignment, not absolute accuracy.

| Method | Offers | Joint /177 | Held /177 | Exchange /270 | Critical /17 | Incoming kill within 6 s / cuts | Lost PvP seconds |
|---|---:|---:|---:|---:|---:|---:|---:|
| Recorded | — | 59 | 50 | 102 | 6 | 19/348 | 0 |
| Old red | 148 | 72 | 59 | 115 | 10 | 32/544 | 97.75 |
| Previous planner | 113 | 117 | 98 | 111 | 6 | 76/503 | 32.25 |
| Weighted | 145 | 125 | 110 | 117 | 6 | 77/549 | 27.25 |

The weighted route gains joint coverage on four maps and ties one. Only 3/145 offers match recorded changes by slot and timing (previous 5/113, old 7/148). Of 145, 95 frame an imminent pair for at least 1 s and another 20 cover a qualifying exchange without framing such a pair. This leaves 30 to review. Reduced observed cuts with an incoming kill are not proof of reduced spoiler risk.

Training joint totals were 220 vs 201 and exchanges 207 vs 180. After matching budgets the gain disappears. On the five test maps at 112 offers each, mean joint coverage was 112.3 weighted vs 116.3 previous, exchanges 111.8 vs 111.0. Uniform thinning is a stress test, not a way to run the planner. At 1 s reaction but 4 s holds weighted loses 98 vs 107 joint. At 2 s reaction and 6 s holds it loses 107 vs 108. Retain the previous planner for comparison. Next test an explicit budget and a separate nonurgent preview, freeze the rule, then evaluate on fresh material before integration.

## Reproduction

Follow [planning](dlns-planning.md) with the same local WIP, Python, NumPy, pandas, SciPy, threadpoolctl and embreex. Prepare one folder per production with inputs from [the first audit](dlns-68.md). For new finals use the table below. Run the same frame, death, hit, HUD color and name extractors. Choose the stated sample start and length in seconds. Use `python tools/dlns_finals.py $folder @ids` before the native probe and views extraction. The output folder names for the test inputs must be unique.

| Production | Matches | Sample start | Length | Fitted VOD zeros |
|---|---|---:|---:|---|
| 65 | 139972372, 139999621, 140025286 | 16600 | 14300 | 20649.5, 24248.25, 27853.75 |
| 66 | 143834373, 143856448 | 21000 | 9800 | 24581.25, 27672.5 |

```powershell
python tools/dlns_rank.py $root $work $other $output
python tools/dlns_rank.py $root $work $other $output --holdout $folder65 $folder66
python -m unittest discover -s tools -p 'test_dlns*.py'
```

Root/cache refer to #68, other to #67. The training search and grid are exported separately from frozen weights. Per production, summary includes delay and hold variants. Budget contains 32 paired thinnings. Decisions and reasons use VOD seconds and one-based lobby slots. Per-match CSVs contain the 12 ratings at 4 Hz, excluding the last 27 bins where a full shot cannot start. Blank means ineligible. A picked slot of zero means no suggestion. No native settings changed.
