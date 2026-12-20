# Operator rehearsal: what is in the preview

This is an experimental second-monitor tool for one camera operator who also
works the production switcher. It does **not** drive OBS or automatically
change the game camera. A local camera, a reported game camera and the
program output of OBS are different things.

## Five-minute trial, no terminal

1. Keep the supplied folder intact and start **Deadlock Multiviewer.exe** at its root. Do not start the engine inside `runtime` separately. You do not need to start the game or OBS for a
   recording.
2. Select **Open replay…**, then a compatible local Deadlock `.dem`. This opens
   selection, not playback. Choose a section (up to two minutes) and a POV.
   Press **Play replay**. There is no mandatory JSON, special filename or match ID.
   The app may read the prefix of a long recording and prepare game data.
   Cancel a pending load instead of starting another viewer.
3. **SIM #N** is your local selection. Double-click any available tile to
   choose it. The number is a tile address, not a game-console player ID.
   If a camera goes out, choose another. Waiting never switches it.
4. Choose **Scenes** to compare the experimental direction and passive
   context against **Mix**. Keep the selected shot while moving your
   attention elsewhere for five seconds, then try to answer: which camera
   is selected, did anything happen in it, and is there another exchange?
   A muted or empty second line is *not* an all-clear.
5. The single gold suggestion in Scenes is optional. Its timer is the time
   left to act, not the time until a kill. Double-click the suggested
   tile, take another, press **Skip** or do nothing. No automatic return
   follows. **Cue+** toggles the extra emphasis on the target tile, not
   the decisions.
6. When **Stats 5s?** is available in Scenes, press it once to ask whether
   a five-second insert appears reasonable. No graphics are sent.
   **Low pressure (estimate)** is limited evidence, not permission or a
   guarantee. **Busy (estimate)** does not predict a kill. **Estimate
   unavailable** means the check cannot support a conclusion. The answer
   expires in one second or less. Check again if you delayed the insert.
   The button is intentionally unavailable during an active suggestion,
   without the 4 Hz history or when the **visible** clip cannot accommodate
   all seven seconds plus delivery reserve. A valid answer already shown
   can finish its original lifetime; another click cannot extend it.

**Replay comparison.** Start each run with the same file, section, initial
POV and manual responses. For the independent control `144508467.dem`,
the optional preset selects ticks 19361 through 24481, POV #10. Keeping
that camera throughout, legacy Mix has a known no-click control: #9 about
5.25 s into the section, #3 at 23.50 s and #4 at 48.50 s. Real elapsed time
from opening the file includes loading and warmup. Different manual choices
change later suggestions. Changing modes in place preserves the quota, so
reopen the recording before comparing counts.

**Static start.** On an unprofiled copy of `144525386.dem`, a start at
00:12 is before play. The game clock holds at 9.5 s, including while replay
ticks progress. Use **+5 min** once to set 05:12 and select #1 before
**Play replay**. This 80 s section covers ticks 19969–25088. A later start is
specific to this recording, not an instruction to skip five minutes on
every file. A missing preset is not a missing camera.

An ordinary early lane clip can legitimately have no suggestions. Use
`141230379.dem` if available, ticks 769 through 5888, starting #1. With
Scenes, compare current and other contacts about 25–55 seconds into the
section. Check whether a useful angle is available **before** the action
is over. No recording is included in the repository. Neither this clip
nor a simple cue counter is a measure of operator preference.

## Reading the desk

- **Hits** and the recent-contact recap use direct player interactions as
  estimated from the selected view. **Just closed in** is a short-lived
  past observation, not a prediction. **Solo view** describes the current
  field of view, not all players on the map.
- A quiet secondary label such as `#8: P4 vs P10` describes a candidate
  angle and the participants. **P** numbers are player slots, not the
  direction of damage. A label such as `#8: P4 vs P8+P10` is an angle
  on recent interactions of P4 with each of P8 and P10, not a claim that
  they happened simultaneously. On very narrow layouts this can be
  abbreviated to `#8 P4vP8,10`. Under **Past hits**, a proven trio can
  briefly remain while the same camera keeps all three in view and still
  covers one of its pairs. A group of four does not establish pairings.
  Two angles sharing a participant can suppress
  each other. The panel can miss overlapping action and lag a short trade.
  Do not hide the twelve fixed manual sources.
- **HK Guardian hit** or **AM Guardian hit** refers to a recent nearby hit on
  a low-health lane Guardian on that side. It does not assert that a tower
  will fall. A quiet line can also mean that data did not support a label.
- **Game clock still** means the file is advancing but the reported game
  time is not. Try a later start if appropriate. **Playback stalled** means
  the playhead itself stopped advancing. Neither means the map is safe.
- **Warming up**, **Clock out of sync**,
  **Lead too short**, **Clip ending**, **Late decision**, **Target out**
  and **Cooldown** are different from monitoring a usable feed and choosing
  not to offer a switch. Always check the selected camera.
- **Alerts** retains the original camera alerts, including possible simultaneous
  alerts. **Window**, **Mix** and **Muted** remain comparison modes.
  For CLI-only details, see [the older rehearsal protocol](observer-rehearsal.md).
  Its window and four-mode instructions describe the earlier comparison.
  Current rehearsal also accepts `--dlns-mode scenes`.

## Where the evidence ends

**Recording.** Lead is simulated. The picker may decode up to 20 seconds
past the selected section of that same file. Those ticks are not played;
continuity and camera availability may invalidate a candidate. Hits, kills,
objective pulses and framing beyond the selected end cannot earn points.
The final two seconds do not receive new recommendations. A true EOF,
missing samples and paused clocks are never padded with observations from
the next loop. CLI playback without a picker uses the explicitly selected
window. The last part of a CLI run may therefore differ.

**Scenes.** The planner consumes a verified prefix, not future operator
choices. Four depth tiers (79, 67, 55, 39 quarter-second intervals) and
eight ticks of reserve allow shorter horizons than the original Mix.
Context uses the past and present. Requests for a five-second statistics
insert use a separate bounded seven-second check, including the sample
sealing the last fraction, with coverage and identity checks. Nearby
exchanges, selected objective pressure, delivered anonymous evidence of
objective losses and changes in raw life state are reasons to decline.
An undecodable loss notification in the query window makes it unknown.
It does not stop playback or score a camera. The result is deliberately not a detailed forecast.
Approaches, objectives, protected angles and statistical overlays remain
research hypotheses. Frame visibility is modelled using static collision
and camera geometry, not extracted from the broadcast.

**Live.** Opening a live source ends the local rehearsal. The existing
manual game controls and legacy alerts are distinct from Scenes. A live
diagnostic reports the observed lead of SourceTV over the client clock
and, when possible, the shorter continuous checked prefix. `ID?` means
that a compatible camera and clock do not establish the game match ID:
the bridge does not attest it. Check the game, team, hero and match
yourself. If clients conflict, a heartbeat goes stale or clocks disagree,
treat that state as unavailable. No claim is made about OBS program output.
A double-click in live mode is a real manual game control, not a practice
selection. Do not use a production source for a rehearsal.

## Engineering cross-checks

From `native/`, with a configured local game installation and the normal
asset set:

- Use `cargo test --bins` for all default binary tests and
  `cargo build --release` for the release binary.
- Set `DM_MIX_COLLISION` to the verified Midtown collision file and
  `DM_MIX_UNPROFILED_REPLAY` to the numeric early-lane recording named
  above for the dedicated regression capture. Run
  `cargo test --bins local_preview_reaches_the_display_end -- --ignored --nocapture`.
  The optional `DM_MIX_NUMERIC_TRACE` is a new, private file for analysis.
  Do not show the trace on air.
- Run `cargo test --bins recorded_source_tv_decodes_in_bursts_without_seeing_the_future -- --ignored --nocapture`
  with the same collision file. It incrementally exposes bytes of a recorded
  relay, then uses a simulated spectator. The timing sweep includes
  optimistic immediate publication, serial decode cost and forced stalls
  over all 16 tick phases. A verified phase is not a wall-clock latency
  measurement of issuing the suggestion. OFF AIR manual confirmation is
  a test fixture only, not a control in the connected application. It is
  not a network or OBS test.
- On Windows, supply `DM_MIX_SECOND_REPLAY` as the unprofiled recording
  above and run `cargo test --bins real_picker_five_minutes_then_play_has_movement_in_all_slots -- --ignored --nocapture`
  with the same collision geometry. This drives app controls without
  opening the OS file chooser or validating what the GPU shows.
- See [the production rehearsal checklist](observer-readiness.md) for
  independent comparisons and known failure cases.
- For comparable timing and memory checks, see [performance protocol](observer-perf.md).

Report the file, tick range, initial camera, mode, action taken, what was
visible and what was missed. Collect cases where ignoring the suggestion
was better as well as successful takes. Keep logs, replays, game files and
capture data local unless the owner explicitly approves sharing them.
