# A · Evidence, regression automation and audio

## Assignment

Apply the [shared implementation rule](README.md#shared-implementation-rule) to every change. Start A+001 in wave 1 and keep it open until the old exceptions are retired and tested.

Read [the launch instructions](README.md) and [the fixture matrix](verification.md). Establish the reproducible baseline, give each worker exact examples, then automate the rerun. Own `extractor/src/**`, new audit tools, `native/src/diagnostics*`, `grid_atlas_*_audit.rs`, `perf.rs` and a new audio module. Leave plan bookkeeping to the lead except this file and your own local ledger. Request hooks in shared files. Coordinate any edits to the existing AG2, NPC or JavaScript test tools with their owners.

Start by sending the lead the installed build, inputs that actually exist, gaps in instrumentation and one positive and negative case per lane. Give B the earliest unambiguous active and successful parry examples with their owners. Give D raw ordered commands. Give F a tiny set of effects with countable draw submissions. Keep working while integrations are queued.

## Work register

| ID | Wave | State | Implementation | Required evidence | Record |
| --- | --- | --- | --- | --- | --- |
| A01 | 1 | OPEN | Record commit, source differences, tool versions, game and tracking builds, archive tree hashes, fixtures, GPU and settings. Inventory unsupported CLI paths and conditional tests. | Run twice from the same input. Identify changed inputs and distinguish absent fixtures from real test passes. | - |
| A02 | 1 | OPEN | Compose the five existing extractor audits into an offline batch. Stream long demos, keep bounded samples and report malformed, unknown and retired IDs separately. | Run the bundled broadcast and an available demo. Test a truncated packet, missing file and early exit. Missing input cannot yield success for its case. | - |
| A03 | 1 | OPEN | Index messages and classes by build and source, including user, game, entity and ParticleManager traffic. Record zero-occurrence IDs and fields absent from Haste. Redact user text and account data. | Reconcile all 69 Citadel user messages and 10 game events plus separate entity 500 and generic 145. Deliver the relevant cases to B through F. | - |
| A04 | 1 | OPEN | Generate a fixture index from first, repeated, shortest, overlapping, stopped and interrupted instances. Include owner, serial, tick, event order, source and expected result. | Reproduce the two Kelvin windows and the barrel. Differentiate 8-slot cue audits from full 12-slot performance samples. | - |
| A05 | 2 | OPEN | Refresh the historical inventory from mounted archives and VData. Resolve Citadel, Core and the active map. Compare by stable keys and explain every addition, removal, ambiguous ID and dependency change. | Historical report stays immutable. Reproduce historical totals or publish a diff with build and input reasons. Simulate one addition, rename, removal and collision. | - |
| A06 | 2 | OPEN | Build an offline ValveResourceFormat reference harness with D. Drive fixed seeds where supported, initial control points before start, ordered updates, children and replay clock. Keep it outside the shipping app. | Compare two runs and rewind. Record version and supported inputs. Compare count, bounds, age, radius, colour and child intervals for a shot, bomb, Warp Stone and Victor. | - |
| A07 | 2 | OPEN | Extend DM_CUE_AUDIT_MODEL instrumentation to attribute mesh, sprite, ribbon and projected batches to effect instances and updated views. Preserve batching. F supplies draw hooks. | A hidden, stale, empty or skipped batch must yield no positive. Verify two effects sharing one texture and an unrelated model in the same slot. | - |
| A08 | 2 | OPEN | Collect paired Grid and Focus evidence by tick and visibility mask. Separate resolved, simulated, extracted, submitted and retired. Track rejected or budget-dropped instances with reasons. | Run the cadence suite in verification.md. Demonstrate a missed two-tick launch fails the check. Encoded draws alone cannot prove pixel equivalence. | - |
| A09 | 2 | OPEN | Make a report grouped by class, hero slot, item, object and source with links to reproducible cases. Weigh both distinct graphs and recorded creates, deduplicating repeated children. | Reconcile denominators, custom paths and zero observations. One missing class or an unexpected duplicate must produce a specific failure or open entry. | - |
| A10 | 3 | OPEN | Measure full, balanced, low and Focus before and after each costly feature. Include frame tails, refreshed tile masks and gaps, peak allocations, GPU passes and upload costs when measurable. | Same device, assets, resolution, recording, window, cap and warm-up. Publish raw metrics and mark unavailable counters. Keep user screenshots untouched. | - |
| A11 | 3 | OPEN | Inventory sound events, speaker and listener evidence, scripts, VSND variants and parameters. Check 340–344, 358 and particle sound requests with D. Separate client-generated cues. | Prove at least one start, stop and parameter change or document the exact missing source. No fabricated voice timing or implicit 12-view mix. | - |
| A12 | 3 | OPEN | Prototype opt-in single-listener playback with spatial attenuation, loops, voice priority, deterministic variants and pause, seek and spectator switching. Cover weapon, impact, item, NPC, environment, announcer and music families. | Test numeric mix envelopes, exclusive listener, stale stop, duplicated source, silent default and cleanup. Validate content availability and licensing constraints before any shipping change. | - |
| A13 | 3 | OPEN | Turn the supported offline suite into one repeatable command with per-step exit status and resource bounds. Keep heavy live and mounted checks explicit. Reopen changed families on patch drift. | An intentionally missing resource, hidden short launch, skipped fixture, renderer failure and stale result each prevent false acceptance. Rerun after incremental change. | - |
| A14 | 3 | OPEN | Reconcile all six ledgers, named cases and new findings with the lead. Re-run high-risk cross-lane scenarios on the integrated revision and report unmatched evidence. | Deliver per-stage totals, unresolved cases with IDs, exact reproduction instructions, comparison reports and remaining client checks. The lead signs off independently. | - |

## Implementation notes

Use `extractor/src/main.rs` for the real argument order. `audit-world` and `audit-particles` accept the input first. `audit-projectiles` and `audit-pickups` expect the report first. `audit-animation` accepts tick bounds. Reuse the reference trace with origins, preserving the distinction between sampled positions and actual packets. Consult [VFX automation](../vfx-automation.md) and [historical batch](../vfx-batch-audit.md). Check that any named helper actually exists in this checkout.

Send B, C, D, E and F reproducible fixture selectors as soon as they are indexed. Keep audio work independent of the audit path. If a dependency or settings change needs approval, finish the decode and offline numerical checks while that decision stays open.

## Findings

| ID | Wave | State | Implementation | Required evidence | Record |
| --- | --- | --- | --- | --- | --- |
| A+001 | 1 | OPEN | Inventory production branches tied to hero names, numeric IDs, ability substrings, resource hashes, clip lists, shaders and asset exporters. Classify data lookups, protocol fields, test fixtures and behavioral overrides separately. Add a repeatable diff check for new overrides and reconcile removals with B–F. | Show a seeded name check and an equivalent hash check fail review while a fixture and VData lookup pass. Track each existing override to a removal commit or an open ID. Verify Grid and Focus submissions for each retired bypass. | - |
