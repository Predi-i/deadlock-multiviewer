# DLNS · Two angles and predictable cuts

Follow [timing tolerance](dlns-window.md) for definitions and [ranking](dlns-ranking.md) for extraction. One operator handles Deadlock and OBS. Simulation only. The native viewer, user settings and live camera commands are unchanged.

## Comparison

The rules were developed on the 13 earlier maps. Tested on [APAC #4](https://www.youtube.com/watch?v=6PygN2WuKaE) and [APAC #5](https://www.youtube.com/watch?v=AYquYyLH0lc) using the [event schedule](https://www.deadfrag.com/events/deadlock-night-shift-apac) and recorded HUD. These are new productions with overlapping teams. APAC #4 includes only the two finals maps with available demos. No replay URL for the qualifier. APAC #6 had metadata without demo URLs. Excluded #63 and #64 after unsuccessful full replay retrieval.

| APAC | Match | Fitted VOD zero (s) | Timer correlation | Identified samples |
|---|---:|---:|---:|---:|
| 4 | 144508467 | 9263.00 | .959 | 84% |
| 4 | 144525386 | 13059.75 | .877 | 85% |
| 5 | 148439288 | 917.00 | .963 | 82% |
| 5 | 148454807 | 5138.50 | .969 | 73% |
| 5 | 148469221 | 8919.75 | .966 | 80% |

224 of 320 deaths had identified slots through setup and finish. Joint requires both players in frame for at least 1 s of the three setup seconds before −0.5 s, and at the final available sample. Visibility and opposing contact are replay estimates. A recorded miss may be an intentional editorial choice, an obscured HUD, free camera or a model error. Average across four first reactions × four second reactions (0.5–2 s) × two holds (4 or 6 s). Only eight distinct scenarios for a single cue.

| Selection | Offers | Joint /224 | Exchanges /272 | Incoming scorer | Death setup |
|---|---:|---:|---:|---:|---:|
| Recorded | — | 64 | 77 | — | — |
| Old alerts | 170 | 83.5 | 92.3 | 45/166 | 44/166 |
| Previous planner | 139 | 131.0 | 80.5 | 85/137 | 134/137 |
| Window | 132 | 153.6 | 80.4 | 63/128 | 127/128 |
| Window + second angle | 133 | 152.6 | 80.4 | 61/128 | 126/128 |
| Mixed | 145 | 149.3 | 99.5 | 59/141 | 119/141 |
| Muted | 145 | 140.3 | 102.1 | 35/142 | 115/142 |
| Muted + second angle | 145 | 141.0 | 101.1 | 35/142 | 115/142 |

**Two angles.** Among the 224 events, 182 have a single angle that could show setup and end. Twenty have no ending angle. Of the remaining 22, even an arbitrary instantaneous cut could only cover seven. Test a cue 5.5 s before death, second cue 3 s later. Require both cameras available throughout, useful early exposure, final visibility and enough combined setup for at least three of four second delays. Keep an existing opening shot when possible. Protect current objectives and ongoing combat. Reserve both slots in the three-per-minute budget. Keep the original exit time. Suppress the follow-up if the opening camera is lost or time runs out. Against Window, two follow-ups improved two events and worsened two, net −1 joint. On the prior 13 maps four follow-ups netted +0.75/502. Different timings could do better. Do not spend a second manual input on this rule.

**Predictability.** Muted adds up to 5 points for a sustained exchange followed by survival. Subtract 2 for a future scorer and another 2 when entering without contact. Require gain above 7. The two right columns use actual simulated changes caused by offers at 1 s reaction / 6 s hold. Incoming scorer is any kill by the selected player in the next 6 s. Death setup requires at least 1 s of both players during the actual continuous shot before a death in those 6 s. Neither measure establishes what a viewer can guess. In quiet entries scorer incidence drops from 18/39 to 5/40. The incoming player dies on 20/142 muted takes vs 9/128 Window takes. Across all cuts including synthetic returns scorer incidence is 57/693 vs 78/674, recorded 22/514. The occurrence of a kill is still strongly signalled. No fake cuts or outcome labels. Test Muted alongside Window before shipping.

**Control.** Cancel an offer on any new or unidentified recorded slot before take, release it on the next such change, and cap hold at 6 s. At 1 s reaction, Window scores 133 joint, Mixed 130 and Muted 122. The recorded operator never reacted to these suggestions.

## Reproduce

Use the same frozen probe as the previous experiments. Sample from zero for 16250 s (#4) and 11930 s (#5), in both HUD and name passes. Fit each edition with `tools/dlns_finals.py` before probing so the baseline sees its correct on-air inputs. Use folders named 4 and 5, each containing the fitted rerun, traces and views. The final commands operate offline.

```powershell
python tools/dlns_cuts.py $dev $root $work $other $folder65 $folder66 --development
python tools/dlns_cuts.py $test $folder4 $folder5
python tools/dlns_trial.py $html $folder4 $folder5
python -m unittest discover -s tools -p 'test_dlns*.py'
```

Scores contains per-scenario totals. Actions distinguishes offer takes from all program changes. Events uses match, death tick and victim to identify simultaneous deaths. Manual contains the cancellation stress test. The standalone HTML uses anonymous 4 Hz projections with no game assets or OBS interaction. Eight operator tasks compare contact time to staying on the initial POV, with a two-second response limit. Fifteen separate prediction trials show only the incoming frame and ask whether its owner will score within six seconds. Five examples per source are insufficient to establish human predictability. Repeated attempts use the same examples. Responses can be saved locally as JSON.
