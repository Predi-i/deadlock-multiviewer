# DLNS · deciding when to offer a shot

Offline continuation of [the angle test](dlns-angles.md). [#68](https://www.youtube.com/watch?v=ScIu38-FlC8) provided six development maps. Two NA finals maps from [#67](https://www.youtube.com/watch?v=JvxOjBEaHE0) provided a transfer check with overlapping teams. No changes to the viewer. Use the same local WIP as the previous checkpoint.

| Method | #68 offers | Hits / 253 | Sustained | #67 offers | Hits / 86 | Sustained |
|---|---:|---:|---:|---:|---:|---:|
| Recorded slot | — | 96 | 64 | — | 32 | 12 |
| Old red, 4 s | 213 | 123 | 70 | 66 | 43 | 16 |
| Old red, 8 s | 213 | 169 | 123 | 66 | 57 | 35 |
| New, 4 s | 182 | 221 | 154 | 45 | 64 | 37 |
| New, 6 s | 182 | 219 | 168 | 45 | 63 | 42 |
| Hindsight maximum, 4 s | — | 226 | — | — | 74 | — |

**Interpretation.** Use a 4–6 s shot in the next operator test. Leave timing and final framing to the operator. Longer holds alone rescue many old cues. At four seconds the new plan loses one old hit on #68 and three on #67 while gaining 99 and 24 respectively. At six seconds it loses two recorded hits on #68 and one on #67. More offers do not guarantee better shots. At 1 s reaction, 4 s holds and the same four-bin criterion, changes between consecutive known samples on #68 total 439 recorded, 753 old and 692 planned. Returning to the recording generates artificial cuts. Never treat these as actual workload.

**Metric.** Require a known recorded slot throughout 12 quarter-second bins strictly preceding death minus 32 ticks. 95/348 and 29/115 omitted. A hit means both players geometrically framed in ≥4 bins, including the camera owner. Sustained requires four consecutive bins on one slot ending in either of the last two bins. Neither measures the killing frame itself. Same visibility approximation in selection and evaluation. Regrading fixed planned paths at 53°/3 points and 73°/1 point yields 216–223 hits on #68 and 64 on #67. OBS and free camera remain unresolved. No blind adjudication of shot quality.

**Miss audit, #68.** Of 126 missed by recorded and old, 17 have no one-second fixed POV (14 lack enough visibility even across cameras). Of the remaining 109, 14 overlap an objective proxy, 44 have ≥1 s of PvP on the recorded path without a flagged objective, 51 have neither. Plan recovers 0, 10, 38 and 47 respectively if grouped by those rules. See cases.csv for exact rows. Of the 58 old offers reducing any-PvP time, 16 have no contact on the proposed slot for four seconds. In 38 the same slot has more contact in some equal window starting 0.25–2 s later. These overlap. Seven still gain a death hit, three lose one. Metrics can disagree. Only 178/213 old and 139/182 planned offers have four fully recognized seconds. Among those, 58 and 10 respectively lose PvP time.

**Model.** Use previous geometry and damage coverage. Direct cross-player kill messages inside the relay lead supply the upcoming pair. Require exact tick and pawn agreement. Exclude unresolved killer entities from planning (4/348 and 1/115), retain for grading. Metadata checks IDs. This assumes timely relay delivery of kills and all-player state, unverified live. No outcome bonus for choosing the killer. Because the model knows the pair and timing, selection can still reveal the result. Among hits where the opening slot is a participant on #68, 81/111 are the killer, versus 81/93 old. Avoid automatic cuts.

- Compare a four-second intervention against holding the current slot, assuming one-second reaction. Reward pair exposure from one second, saturate at 1.5 s. Add change in pressure seconds, subtract 6.25 points and three more near a tracked objective. Pair weight is seven plus half the local player count (up to four points) plus three times relative team soul gap (up to one). Neither side is privileged. Flat nine gives 219/63, so evidence for the extra terms is weak. The ten-second variant gives 217/64. A 20 s lead mainly permits waiting or combining two opportunities.
- Each quarter second consider starting now or waiting up to 11 s. Reserve the rest of the 20 s for reaction, shot and event confirmation. Require eight seconds between suggestions. Use the highest total over at most two nonoverlapping offers assuming the current slot would persist. Commit only the first if due now. Never plan against future recorded choices. At evaluation resume the recording after the shot or on inactivity. The operator path and old detector are open loop. The recording itself was aligned offline.
- Exact hindsight bound for these interventions only. Evaluate every eligible time and camera against the actual future recording, including losses. A three-second event can overlap at most one four-second shot at eight-second spacing. Per-time net gains therefore add. Weighted interval scheduling with a per-map budget gives 150, 203, 226 hits for budgets of 48, 101, 204 on #68 and 49, 64, 74 for 14, 29, 60 on #67. This bound has no editorial costs. Old and longer holds follow different constraints.
- Investigate interruptions, actual closing frames, nonlethal fights and objective coverage separately. New thresholds deliberately prevent standalone nonlethal alerts. Further testing needs a different production and real reaction times.

## Reproduce

Use the previous checkpoint inputs and native probe. Run from repository root. Set `$other` to a separate directory with #67 video at 854×480/30 as shift.mp4, metadata and decompressed demos for 147787526 and 147812257. Check compressed payload magic, both were Zstandard. Use the same frame extraction, dlns-deaths and dlns-hits commands with those IDs. Provide `$out` for the CSVs.

```powershell
python tools/dlns_watch.py "$other/shift.mp4" "$other/sample" --start 18600 --seconds 8900
python tools/dlns_watch.py "$other/shift.mp4" "$other/names" --names --start 18600 --seconds 8900
python tools/dlns_finals.py $other
foreach ($id in 147787526,147812257) { & $probe $id $other $other $mesh }
python -c "import sys; sys.path.insert(0,'tools'); from dlns_views import *; scene=load_scene(Path('native/assets/cache/dl_midtown/collision.bin')); root=Path(r'$other'); [extract(root,root,i,scene) for i in [147787526,147812257]]"
python tools/dlns_plan.py $root $work "$out/68"
python tools/dlns_plan.py $other $other "$out/67"
python -m unittest discover -s tools -p 'test_dlns*.py'
```

#67 sync offsets 21913.25 and 25135.50 seconds. Timer correlations 0.901 and 0.951. One weak slot by elimination on the first map. 12,208/14,508 recognized samples. CSVs use VOD seconds and one-based lobby slots. Results aggregate per match, cases include unknown windows, signals include incomplete windows with blank differences, budgets are hindsight limits, timing replays fixed offers at alternative reactions and holds. In signals, early_best shifts the shot later, late_best shifts it earlier.
