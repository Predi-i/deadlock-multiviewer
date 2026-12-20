# Observer acceptance: what a second pair of eyes can establish

**Verdict for the operator:** rehearse with it as a manual second opinion. Historical results favour offering a different camera in some fights, not handing over control of the show. Taking every available suggestion also loses existing shots. No result here establishes how fast a person can react while running OBS, or whether the audience ever saw that camera. Do not equate time spent on a dashboard with better coverage.

## What was fixed before measuring

1. **Trust boundary.** Never offer a camera on an invalid source, match, POV, clock or confirmation; never act automatically; do not reveal future outcomes. A loss is not a request to HOLD the old camera. A repeated log heartbeat is not a new suggestion.
2. **Story and cost.** Report offers, modelled takes, and actual changes in the historical **game** POV separately. Count covered and missed onsets, gained and lost exchanges, concurrent stories, objectives and endings. Do not treat undocumented action as human confirmation or a game POV as OBS Program.
3. **Timeliness.** Report p10/median/p90 and <1, 1–<2, ≥2 s of uninterrupted advance before a switch offer. That is not time-to-human-action. Separate the raw clock difference from the validated lookahead; no assumed fixed delay or manufactured values when no source exists.
4. **Comparable windows.** Grade the same known intervals on each path. Report missing sources, outages, economic and strength context, unknown camera/clock and unobservable scenes. Do not tune the release planner on these results.

**Operational onset:** a pair of opposing players registers positive damage in at least one direction in three or more distinct 250 ms bins within three seconds (one-way damage is sufficient). Require no hit by either member on the other for at least 4 s before the first bin, and at least 8 s between accepted starts for that pair. Different pairs in a bigger fight remain separate; this is not a human list of important scenes. Eligible onsets have an uninterrupted known historical camera for 3 s and at least one single available camera which can frame both for ≥4 of the 12 bins. A covered onset satisfies that visibility condition along the evaluated camera path. A concurrent marker has another eligible **disjoint pair** starting within ±2 s. A kill tag is evaluated in the single 250 ms bin containing it; this does not establish that the entire ending or the finishing blow was shown.

**Comparator:** actual historical DLNS *observer HUD path*. For each actionable offer the alternative path waits 1 s. If the same camera and offer persist to that point, the target remains available for the full hold, there are no pauses or unknown historical intervals and no overlapping override, it stays on that POV for 4 s then returns to the archived path. This is a deliberately bounded counterfactual, **not** a resimulation of all later recommendations following an accepted change. Restoring to the archived path can be an editorial cut in reality. Unknown/paused/tail intervals are skipped, not asserted to be misses. The 18 numeric fixture+trace pairs are prior research data, including six development matches, not new blind matches; inputs are never modified. The source visibility approximation uses the archived frustum/range and active flags, not actual pixels, occlusion proof or OBS scenes.

## What happened on all 18 matches

145,100 quarter-second samples; 117,866 adjacent bins with a known continuous game-camera path. **1,265 historical POV transitions** (25.76 per ten known minutes), **682 suggestions**, **441 modelled takes**. Of the 241 skipped: 190 lacked an uninterrupted known five-second history/tail, 40 changed POV/offer before the response, 11 lost target availability. **Not 441 extra historical cuts.**

| What is evaluated | Historical | With 1 s response + 4 s override | Gained / lost |
|---|---:|---:|---:|
| Eligible pair onsets (4,972) | 1,592 | 1,821 | 285 / 56 |
| Missed eligible onsets | 3,380 | 3,151 | 229 fewer, net |
| Concurrent pair onsets (2,656) | 823 | 947 | 124 more, net |
| Kill-tag bins with both framed (808 tags with known POV) | 312 | 379 | 69 / 2 |
| Twelve maps held out from *old* policy fitting (3,266 onsets) | 1,051 | 1,187 | 181 / 45 |
| Six development maps (1,706 onsets) | 541 | 634 | 104 / 11 |

An additional 1,953 pair markers couldn't be graded because the camera/clock interval was not continuously known; 417 had no qualifying single camera. The net onset gain is positive on each map (+4 to +25); even dropping the best leaves +204. The larger gain doesn't erase the 56 lost scenes. On 14 takes the original path had at least one objective-context bin over the 4 s and the alternate view had none. This is the archived objective visibility mask, not proof the director was telling that story. An adverse follow-up found that the original objective proxy lasted ≥1 s in 11 of those 14 shots, ≥2 s in 9, and the entire 4 s in 8. The more specific outer-Guardian damage-in-view marker was present in **zero** of those 14 original windows (one alternate window). There is no independent confirmation that a T1 hit was lost; nor can those eight long objective shots be written off as harmless.

**Not every prompt helps.** In an exploratory grouping by the *start* of the 4 s override, 176/441 takes contain a newly covered onset starting inside; 162 contain eligible starts but did not add one, and 103 contain no eligible start. Do **not** label the latter 265 as “wrong”: some may show an in-progress fight or an objective. Within the 103 specifically, a looser contemporaneous marker (any visible pair in the damage bin during the four seconds) was present for both paths in 45, only the alternate in 39, only the original in 1, neither in 18. There is **zero** positive contact/onset evidence for those latter 18; the other 85 are not 85 human-graded successes. As a secondary check, the archived resolution labels for the 450 tentative previews were: 336 same target confirmed, 14 different target, 4 expired, 52 historical changes (6 to target), 44 became unknown. Neither a cancellation nor a camera coincidence proves a false alarm/acceptance.

**Action window.** Continuous prior warning over all 682 actionable offers: p10 **0**, median **0.25**, p90 **2.5 s**. **369** had <1 s, **50** had 1–<2 s and **263** had ≥2 s. Hence the actionable cue alone is not reliable advance while the operator is working on graphics. In the archived prior-policy comparison, 17 → 343 offers had *any* advance. The existing extra warning should stay distinct from an instruction: the target can change and 369/682 still gave <1 s. The human can ignore it or hold an objective without this report concluding they missed a cut.

## Reaction ladder, cost of cutting, and an independently rejected guard

These are **two separate response models**. *Gold*: start processing only upon issue; the same offer must still be active and 2.000 s is already past its exclusive maximum. *Earlier warning*: start preparing on a continuously known preview/prepare for that same POV and target, but never execute until actual gold has been visible for at least 0.25 s. A dropped or changed offer is not executable. No success is recorded at 2+ seconds **after** gold. The operator did not actually take any of these modelled steps.

| Response starts at | Reaction (s) | Model takes | Pair gains | Pair losses | Ending gains | Ending losses | Objective risks | Added change times | Removed original times |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Gold | 1 | 441 | 285 | 56 | 69 | 2 | 14 | 848 | 134 |
| Earlier warning | 1 | 471 | 289 | 64 | 52 | 4 | 18 | 906 | 146 |
| Gold | 1.5 | 406 | 284 | 52 | 72 | 0 | 15 | 775 | 122 |
| Earlier warning | 1.5 | 455 | 292 | 62 | 55 | 3 | 18 | 874 | 141 |
| Gold | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| Earlier warning | 2 | 257 | 162 | 24 | 27 | 3 | 13 | 488 | 81 |
| Gold | 2.5 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| Earlier warning | 2.5 | 236 | 145 | 22 | 26 | 3 | 13 | 450 | 76 |
| Gold | 3 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| Earlier warning | 3 | 215 | 133 | 20 | 32 | 2 | 9 | 408 | 66 |

New transition times include both leaving and restoring the historical path. At gold+1, 1,265 historical changes become 1,979 hypothetical changes (848 times added, 134 removed). This reveals a substantial possible interruption cost of following every offer, **not** 848 proven editorial mistakes. The simulated hold is fixed at four seconds; separately, the median *longest uninterrupted run with the same damage pair visible only in the alternative* was **1.75 s development / 2.0 s held** at gold+1, the same at +1.5. At warning+1/+1.5/+2/+2.5/+3 it was 1.5 s development / 1.75 s held. This proxy includes a pair that registers damage somewhere inside the four seconds; it does not assert a readable shot, true useful dwell or a continuous fight. With no valid takes the median is undefined, never zero utility.

**Why 56 historical pair starts were lost:** the first cut responsible for lost framing was before the pair's onset in 30 cases, in its exact 250 ms bin in 5, and after the story had begun in 21. In 32/56, another disjoint pair started within ±2 s. In one, a kill tag involved that same pair within the next eight seconds. Only one of these 56 losses and one of the 14 threatened objective windows refer to the same causal take. These labels overlap and cannot be summed. Timing does not disclose the director's intention or whether an alternative arrived too late for a commentator. All numeric loss and objective-window identities (plus relative shift, concurrency, economy, alive status) remain in the private study output, not on the broadcast interface.

**Development then held-out.** B froze a four-bin causal guard: on the same valid current camera, ≥2 recent 4 Hz in-view outer-Guardian damage observations including one no more than 0.5 s ago suppress the related suggestion chain. Only past/present damage is allowed. No tuning on names, individual moments or the twelve prior held-out maps. SHA-256 `0b8c5b95997f0d3d97d7452a34aa81b805706738db0fc60e579ec0f4118e142d`. Recompute the same paired trace with original program fixed; this is suppression only, not a resimulation of a released planner's budget. F predeclared a narrow gate: at gold+1 save ≥1 existing loss, retain ≥90% of the *same* gains, no newly lost endings or objective risk windows, no rise in offers or additional transition times. The known policy-fitting split was not blind to these historical tournaments.

| At gold+1 | Pair gains | Pair losses | Objective risks | Ending gains/losses | Model takes |
|---|---:|---:|---:|---:|---:|
| 6 development: base → guard | 104 → 101 | 11 → 10 | 3 → 3 | 24/0 → 24/0 | 151 → 147 |
| 12 held: base → guard | 181 → 174 | 45 → 43 | 11 → 11 | 45/2 → 43/2 | 290 → 271 |

On the 12 held-out maps at +1, all 174 of the 181 previous beneficial pair identities were retained (96.1%), with fewer offers (448 → 430) and fewer newly added transition times (552 → 515). One loss was prevented in NA and one in APAC. At +1.5 on the same held set: 180→173 gains, 38→36 losses, 12→12 objective risks and 46→42 ending gains. **A kept the shipping policy unchanged.** The minimal gate passed, but the guard cost seven useful pair starts and two ending gains at +1 to save two pair starts; it did not prevent a single threatened objective window. It would be misleading to call this an objective-story fix. Do not select another threshold on the now-opened 12 matches.

For a new study, capture the *specific* objective's HP trajectory and actual attackers/defenders, whether the present POV frames them readably, what has already aired, and whether OBS has audience game footage or statistics. Two independent observers should annotate hold/start/end and acceptable alternate angles on *new* recordings without seeing policy identity; preserve their disagreements. These are future evidence, not available online inputs. Game packets cannot reveal what commentators are discussing.

## Match context (retrospective evaluation only)

Historical metadata was read only for these 18 IDs; no downloads. Economy is the last **common already-past** 12-player net-worth snapshot with age ≤180 *game* seconds (subtract pauses; never use the final score). Uneven means the absolute team-sum gap ≥10% of the two-team mean. Availability in the view model and death intervals in metadata are different concepts. Alive estimates subtract recorded death durations, not app HUD visibility, and may not describe instant revives. Neither final deaths nor money are inputs to a live suggestion.

| Stratum | Eligible | Historical → model | Gained / lost |
|---|---:|---:|---:|
| Economy <10% difference | 1,958 | 665 → 753 | 114 / 26 |
| Economy ≥10% | 1,372 | 467 → 558 | 106 / 15 |
| Economy unknown / too old | 1,642 | 460 → 510 | 65 / 15 |
| Equal team numbers by recorded death intervals | 3,143 | 960 → 1,100 | 172 / 32 |
| Unequal team numbers by recorded death intervals | 1,829 | 632 → 721 | 113 / 24 |

Count differences by stratum are not a significance test, not a causal effect of gold, and give no evidence of scoring pressure/economy in quiet minutes.

<details><summary>All match IDs; input coverage and outcomes</summary>

| Match | Offers | Model takes | Eligible | Historical | Model | Gained | Lost |
|---|---:|---:|---:|---:|---:|---:|---:|
| 139972372 | 48 | 27 | 339 | 96 | 110 | 15 | 1 |
| 139999621 | 34 | 24 | 285 | 92 | 103 | 15 | 4 |
| 140025286 | 29 | 20 | 270 | 80 | 92 | 14 | 2 |
| 143834373 | 29 | 23 | 232 | 70 | 80 | 11 | 1 |
| 143856448 | 37 | 24 | 264 | 105 | 109 | 6 | 2 |
| 144508467 | 45 | 29 | 308 | 116 | 125 | 15 | 6 |
| 144525386 | 40 | 24 | 280 | 95 | 107 | 16 | 4 |
| 147787526 | 35 | 23 | 223 | 69 | 74 | 9 | 4 |
| 147812257 | 40 | 26 | 243 | 75 | 92 | 23 | 6 |
| 148439288 | 35 | 23 | 312 | 102 | 120 | 20 | 2 |
| 148454807 | 40 | 24 | 258 | 80 | 94 | 18 | 4 |
| 148469221 | 36 | 23 | 252 | 71 | 81 | 19 | 9 |
| 151515556 | 44 | 26 | 272 | 97 | 111 | 19 | 5 |
| 151543724 | 33 | 20 | 264 | 79 | 90 | 12 | 1 |
| 151564134 | 44 | 27 | 261 | 87 | 102 | 15 | 0 |
| 151593353 | 37 | 28 | 273 | 70 | 85 | 17 | 2 |
| 151622057 | 38 | 26 | 298 | 99 | 112 | 14 | 1 |
| 151652821 | 38 | 24 | 338 | 109 | 134 | 27 | 2 |

</details>

## Reproduce / grade your private log

```powershell
python -B tools/test_observer_acceptance.py
python -B tools/observer_acceptance.py session .\session.jsonl --text
python -B tools/observer_acceptance.py session .\session.jsonl
python -B tools/observer_acceptance.py rehearsal .\session.jsonl .\input-truth.jsonl
python -B tools/observer_acceptance.py archive $PairedFolder
python -B tools/observer_acceptance.py study $PairedFolder --split held --policy-dir $FrozenHeldTraces --output .\new-held-report.json
# Optional: repeat --metadata-root $OneFolder for each allowed local metadata folder.
```

The portable launcher is intended to write `Live Sessions/*.summary.txt` when the viewer process ends. Its `--session-report LOG_JSONL NEW_TXT` option can regenerate a report to a **new** file without starting the game, network or OBS; source-level checks used a mock native process. The `session` command reads only the single named local journal and prints a Russian operator summary with `--text` (structured JSON otherwise); it cannot read or control OBS, start games or publish anything. It separates adjacent authenticated game-POV changes from advice starts, rejects missing/invalid fields, uses strict freshness <600 ms (and a shorter remaining TTL), breaks continuity on malformed input, changed source, invalid clock and sequence gap, and flags the producer's 100,000-line cap. Consecutive lines with the same active target are one offer, not repeated cuts. Raw lead is measured head minus HUD time; verified is the bounded usable lookahead, and is never substituted for raw lead. An old log without raw fields is marked unmeasured. "Camera changed to proposed" is an observed coincidence, never a proof of operator intent.

`rehearsal` compares the actual producer journal with the separately written stimulated inputs at the exact same monotonic time. When the journal did not emit a row at a step, that native state is *unknown*; a secondary tally indicates whether the previous logged cue would still be fresh under the companion's TTL. It deliberately does not equate a null heartbeat with disconnect. Simulated accepts/ignores, matched rows and fault-phase output are counted separately. A scenario that never elicits a real offer is insufficient as a positive test. These checks do not replace a real game+human+OBS rehearsal.

Archive digest (filename + NUL + digest of each sorted pair): `311a99df64acf140220e488a3a2064e5675480c0f67d667c379e0aeaa40b4f6e`. Optional matching metadata digest: `27bb742a996ad569b1547576d3a73a6a869f35b5dc5cadbeac4693cd2a1c6b8b`. Negative controls: the two earlier offline producer logs had 135 and 100 lines, all offline; zero eligible camera intervals, *not* “zero faults in a real match.”

## What is left for the operator

1. On a rehearsal, keep the same tasks and cues for the operator: protect an objective/push, open a stats scene for a named interval, then return to the game. Compare sections with and without advice. Record when the person actually noticed a cue, took/declined it, missed another play, cut away prematurely or returned late. The app doesn't observe those answers; do not infer them from its log.
2. Judge coherent arrival and conclusion of real stories, not only new players visible. A new paired exchange may belong to the same big fight; a continuation with no new hit may be exactly the right shot. The safe default with a doubtful cue is to stay with the current story.
3. Keep source outages, unknown camera, low clock lead and reconnection explicit. Check actual reconnect after a manually changed POV. If the suggested camera or clock is untrustworthy, keep the app informational and operate normally. A raw nonnegative clock difference alone never authorizes switching.

