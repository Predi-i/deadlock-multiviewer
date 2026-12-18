# Scenes replay timing

The local Scenes rehearsal separates a preview from an actionable camera offer.
Keep the current camera during the countdown. A gold cue opens the existing
manual decision window of up to two seconds. Ignoring either state leaves
the camera alone. A direct tile selection overrides the plan.

The replay planner first selects one shot using its existing policy. A second
step can postpone that shot for two to six seconds when there is time to
finish a push or skip a quiet approach to a fight. An immediate offer is
still possible. Only the actionable offer consumes the rolling quota.

* The push signal requires three 4 Hz damage samples from half a second
  before the decision through 1.5 seconds after it. The selected player must
  be active, within 20 metres and facing the damaged lane Guardian. This
  estimates relevance without identifying who shot the tower or proving
  visibility through geometry. It is independent of the low-health warning.
* The delay tracks the last qualifying pressure sample in the next seven
  seconds, allowing one second for a response. For a quiet approach, aim
  to open the cue two seconds before the first projected contact.
* Both cameras must remain available through the response interval. The
  next four seconds need at least four samples with both sides of a hit
  framed by the target camera. A visible early finish vetoes the delay.
  The display omits outcomes and participant counts.
* The original plan keeps its camera across routine reranking. Invalid
  data, an unavailable camera, protected current action, a missed deadline,
  a mode change or a manual override can cancel it. A preview is never a
  request to OBS or the game.

## Reproduce the timing

Use the local APAC #4 replay 144508467.dem with Scenes and POV 4.
With ticks 19361 through 24481, ignore the initial Pocket suggestion.
At tick 20001 expect a six-second preview for slot 2. At 20385 expect the
offer, with no automatic camera change. For a shorter demonstration start
at 19873. The timeline is measured in replay ticks, excluding startup.

Run `cargo test --bins` from native. Set `DLNS_TEST_REPLAY` to this replay
and run `cargo test --bins apac_lane_push_standby -- --ignored --nocapture`
with the collision cache available. This fixture verifies one timing case.
It does not establish a general improvement in coverage or response time.
