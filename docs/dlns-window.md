# DLNS · Timing tolerance

Follow [the ranking study](dlns-ranking.md) for preparation, the definition of joint visibility and the limitations of recorded slot reconstruction. Offline experiment only. We reused eight development maps (#67–68) and five previously examined comparison maps (#65–66). The latter are not a fresh blind test. One operator handles the game and OBS. No one actually followed these proposals.

## Method

Score a single proposed slot against a held current slot at 4 Hz. Simulate all eight combinations of 0.5, 1, 1.5 or 2 s reaction and 4 or 6 s retention. For each directly resolved death, average 8 points for setup plus last bin, 3 for all four final bins, up to 2 for eight setup bins and up to 1 for the fraction of final bins covered. Subtract 4 for either participant on joint success so an equally readable third POV wins. Add 1.5 for success across all eight timings. Add up to 4 for four seconds of contact independent of deaths. Stop credit at the first unavailable sample. No hero rules.

Require 3 s of availability from the invitation and a gain above 6, plus 4 near an objective. Compare starts up to 10 s later using the [two-action scheduler](dlns-planning.md). Each comparison holds the current slot fixed. Only commit the first offer. Limit output to three offers in a rolling minute, ≥8 s apart. The scheduler approximates future opportunities and enforces the rolling quota at emission. At most 40 bins to a later start plus 39 bins to a scored death or survival check, 19.75 s total. This requires timely replay delivery. Match clock, telemetry arrival and the actual time to take a camera remain separate live questions.

## Five comparison maps

Mean counts per timing across the same 177 complete death windows and 270 exchange windows. All eight means weight each timing equally. All-eight counts individual events covered under every timing. Strict requires a single POV throughout the last six bins, using 53° vertical FoV, ≥4 of 5 body points and ≤20 m instead of 63°, 2 and 25 m. This sensitivity check shares the same map, poses and collision model. Incoming counts proposed slots credited with a directly mapped kill within six seconds of the simulated 1 s take. It measures predictability risk, never viewer perception.

| Rule | Offers | Joint | All-eight | Strict | Exchanges | Incoming |
|---|---:|---:|---:|---:|---:|---:|
| Recorded | 0 | 59 | 59 | 27 | 102 | — |
| Old alerts | 148 | 68.8 | 54 | 31.5 | 112.9 | 25 |
| Previous plan | 113 | 109.3 | 84 | 57.8 | 108.3 | 66 |
| Weighted 72 | 145 | 107.1 | 74 | 54.0 | 114.5 | 61 |
| Same previous times, rerank only | 113 | 118.5 | 90 | 61.9 | 107.8 | 66 |
| Optimize for 1 s / 6 s only | 114 | 115.4 | 82 | 58.0 | 108.8 | 62 |
| One start within 7 s | 100 | 127.4 | 122 | 72.9 | 105.9 | 58 |
| Window | 104 | 127.6 | 121 | 72.1 | 106.4 | 60 |
| Window without third preference | 108 | 132.9 | 124 | 81.0 | 106.8 | 76 |
| Window plus quiet opportunities | 109 | 125.6 | 119 | 70.1 | 110.4 | 59 |
| Mixed | 115 | 115.0 | 109 | 60.9 | 128.9 | 43 |

- The main gain comes from reaction tolerance. Compared with the previous plan, Window improves mean joint and strict on each comparison map. At fixed 1 s / 6 s, optimizing for that exact timing wins 135 to 129. At 0.5 s / 4 s it loses 94 to 123. Limiting the forecast to one possible start costs very little. Its deepest dependency is 28 + 39 bins, or 16.75 s.
- Window beats previous 127.1 to 103.9 joint after 32 paired random thinnings to 103 offers each, by map. Displaced combat time rises from 23.3 to 28.1 s across five maps. Under cancellation on recorded input and release on the next change, Window wins 115 to 102 at 1 s reaction. At 2.5 s / 4.5 s, outside the design grid, it wins 112 to 99. None simulates a human adapting subsequent choices.
- Against previous, 15 cases change from zero to all eight and five change in reverse. Of 37 shared misses, seven have no final angle, 15 have a final angle but no single angle covering setup too, three have an angle but unresolved direct credit and 12 remain for scheduling review. Single angle ignores availability at offer time, quota and operator state. A two-angle edit might recover some of the 15. It would also require a second manual action.
- Window offers frame at least a second of a death setup on 103/104 nominal shots. Only 5/104 match a known DLNS change by destination within ±2 s. The ranking directly rewards our grading criterion. Do not equate this with broadcast quality or auto-switch on this signal.
- Mixed adds 6 points for sustained framing of a damaging exchange followed by survival and raises the threshold to 8. Quiet opportunities instead require idle current coverage, no tracked objective there, no directly resolved death in the next 10 s, gain above 8.5 and ≥90 s between optional offers. They displaced two primary offers on one comparison map. Keep optional opportunities separate in the next test. On development maps Window averaged 222.25/325 joint with 205 offers, previous 182.125 with 227, mixed 207 with 223. The quiet variant was explored after viewing comparison results for the other rules.

## Reproduce

```powershell
python tools/dlns_window.py $root $work $other $train --grid
python tools/dlns_window.py $root $work $other $test --test $folder65 $folder66
python -m unittest discover -s tools -p 'test_dlns*.py'
```

Use separate empty output directories and numeric input folder names for test productions. Summary reports seconds and counts. Decisions records the 1 s / 6 s case with one-based slots and aligned VOD time. Events records per-death success counts out of eight. Budget uses 32 seeded draws with the same retained offers across timings. Grid is development only. No native settings changed.
