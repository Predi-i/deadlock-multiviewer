# Rehearsal readiness: one observer, two jobs

**Decision:** keep Mix, offer Scenes for comparison, never send a camera or
production command from a suggestion. The objective is to follow a story
while one person also runs the graphics switcher. A greater number of
interruptions is not a measure of success.

This is a release checklist, not evidence that the game or the switcher
has been tested. See [the operating notes](observer-session.md) and
[the timing protocol](observer-perf.md).

## What the recording study says

Six #68 maps were used to develop the comparison. The policies were frozen
before measuring seven #65–67 NA maps and five #4–5 APAC maps. These are
held out from fitting this policy, not tournaments the project had never
seen. The whole archive has 137,196 usable quarter-second observations
after pause margins. Measurements model visibility from a camera and static
collision. They are not a judgement of the pictures or a reconstruction of
what the commentators were discussing.

The simulation starts once in each of twelve viewpoints, follows an
accepted suggestion after one second and stays on that camera until a
further choice or loss. Recovery from a lost camera is counted separately.
It never puts the observer back on the recording's historical camera.
The nominal lead is 20 s, the reserve is eight ticks, the response closes
after two seconds, with at most three offers in a rolling minute and at
least eight seconds between them. The 12-map figures are sums of means
over the starting cameras. A fractional count is expected.

| Held-out comparison | Mix | Scenes |
|---|---:|---:|
| Invitations | 358.9 | 371.8 |
| Changes, including recovery | 438.3 | 456.7 |
| Recoveries after a lost angle | 81.4 | 89.8 |
| Preparation and last view of 678 finishes | 441.0 | 441.4 |
| Same angle throughout the six final narrow-view samples | 262.1 | 258.9 |
| Independent buildup, exchange and follow-through, 1,221 starts | 246.3 | 302.9 |
| Same independent check, 573 starts not near a death | 101.5 | 119.3 |

The independent check takes active opponents within 25 m after four
seconds without a direct exchange, requires hits in at least three bins
totalling at least ten percent of maximum health over three seconds and
suppresses nearby repeats for eight seconds. A qualifying sequence shows a
participant continuously for at least one preceding second and both for
half a second or an approach to the location, both for a second in the
first three seconds, then either for a second in the next two. The quiet
subset excludes deaths within ten seconds. These denominators differ from
a packet-window opening score. Do not mix them.

**Interpretation.** More buildup, not more finishes. Gains are sensitive to
what counts as holding the angle. APAC saw 9.8% more invitations; changing
the camera by hand every 12 s or delaying successive feed bursts can make
the gap much larger. A narrow, continuous view of a finish is slightly
worse. The model still calls for extra manual recoveries. A separate
80-second clip experiment had no invitation in 798 out of 2,802 valid
initial viewpoints with Scenes and 781 with Mix. Do not market the change
as making prompts frequent enough for every window.

**Operational consequences:**

- Keep all twelve manual sources in fixed positions. Use passive,
  time-qualified observations for the selected view and separate exchanges.
  Skip a timely suggestion without a deferred reminder. An expired
  recommendation is not made fresh by the observer returning from graphics.
- Do not use how many damage messages a hero generated as a shortcut for
  importance. A burst of many small hits can be less important than an
  isolated heavy hit in a different exchange.
- Preserve the distinction between an observed interaction and a forecast.
  Requiring the same participants in the next second of neutral labels
  silently removes imminent losses. Don't use it. A take recommendation
  itself can still leak availability: it asks for a target that stays
  usable through the first 12 samples, including the current one.
- The picker can use continuity and availability after the displayed end.
  In the finite-clip sensitivity check, substituting last-known availability
  changed the first proposed moment or angle in one of 2,802 starts in
  Scenes and seven in Mix. Do not call the hidden tail irrelevant.
- A low-pressure answer is not permission to stop watching or proof that
  a graphic will not cover an event. Never expose a participant, outcome,
  reason or countdown inferred from the internal refusal.

## Two-week run-up, gates rather than promised dates

If a gate fails, retain the previous working build and move the experiment
off the production path. Do not advance to a connected rehearsal without
the operator's approval. Never use a public stream for a first check.

1. **Days 1–2: local controls.** Use an unprofiled demo and a preset.
   Test open, cancel, one confirmed selection, manual replacement, rewind,
   a static pre-match, late start, too short a file, real pause, a damaged
   suffix and opening another file in the same process. Verify that every
   tile and the selected label refer to the same player. Check an early
   lane overlap and a separated exchange, including when not to cut.
2. **Days 3–4: operator comparison.** Randomize paired clips across Grid,
   Focus, timeline and context layouts. After five seconds on a separate
   graphics task, allow one second to identify the selected player, what
   was recently visible and whether another exchange is still underway.
   Record errors, look-back time, expired prompts, and accepted, skipped
   and manual cuts. Counterbalance order and avoid revealing the outcome.
   A scripted layout test proves neither comprehension nor fatigue.
3. **Days 5–6: delivery faults.** Compare complete-prefix checks with
   measured serial decode publication, a missing tick, short lead, a six
   second stall, all 16 display phases, repeated clocks and reconnects.
   Distinguish packet arrival from when data becomes usable. No old hint
   may survive a source or viewpoint change. A repeated name and hero are
   not proof that the same match is active.
4. **Days 7–8: sustained load.** Compare Grid and Focus on the same scenes
   with the same frame limit. Separate loading, initial hold, play, rewind
   and reopening. Include frame-time tails, memory peaks, clock drift,
   skipped decisions, geometry and shader failures. A synthetic encoder
   run is a stress test, not the combination of Deadlock and OBS.
5. **Days 9–10: authorized off-air game check.** Independently compare
   selected match, game clock, team, hero and actual player twice, on
   opposite teams. Repeat after reconnect, switching games and returning
   from free camera. Check the real observed lead distribution, including
   low-percentile lead. A manual check is not a client attestation.
6. **Days 11–12: authorized dress rehearsal.** With a private non-production
   setup, compare the game, operator monitor, graphics, Preview and Program
   while the observer runs a normal commentary sequence. Check if alerts
   distract from an unfolding shot and whether five-second inserts cover
   relevant play. Capture no personal material without separate approval.
7. **Days 13–14: freeze and rollback.** Pick the better-supported mode, not
   the newest one. Keep the prior executable and matching data intact.
   Recheck launch and recovery on the intended machine. If source identity,
   freshness, performance, workload or operator clarity is unresolved, use
   the manual workflow and keep the experiment off air.

Before signing off, list **tested in software**, **manually confirmed by
the operator**, and **still disabled** separately. The user-facing check
must be repeatable without running an analysis script.

## Context for integration

The [College Deadlock observer guide](https://www.collegedeadlock.com/news/deadlock-observer-guide)
describes the instability of spectator selection IDs and returning from
free camera. A viewer tile number is not a client command. The
[OBS WebSocket protocol](https://raw.githubusercontent.com/obsproject/obs-websocket/master/docs/generated/protocol.md)
separates Preview, Program and scene items. None establishes that the
client is showing the intended player. These references explain why
separate checks are necessary, not that any connection was made.
