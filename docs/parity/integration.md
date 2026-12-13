# Integration walkthrough

Use the [assignment cards](README.md) for individual work and [verification](verification.md) for actual inputs. Start with one event that crosses the whole system. Keep separate results for input, attribution, simulation, submission and retirement. A missing stage gives the next owner a precise reproduction.

## First joint case · parry

1. **A03, A04** — select the first occurrence of each resource below with an identifiable owner. Save raw tick, packet sequence, particle index, resource ID, control point updates, target, stop reason and the relevant pawn and ability snapshots. Collect a nearby non-parry interval on the same pawn. If a cast predates the sampled interval, decode the prefix. Keep fixture provenance in the local report.
2. **B03, B05** — in `ingest/source2/animation.rs` keep the handle and serial validation in `pawn_animation`. The existing code decodes even slot words and then indexes a four-slot array. Probe innate parry before discarding other slots. Verify identity by actual entity class and owner, with no assumed slot number. Compare start, duration, attack result, success end and bit 231 independently. Check the encoding used by a given recording. An absent field remains unknown.
3. **C10, B04** — join melee evidence by the two actual participants and time. Distinguish windup, contact, deflection, failed attempt, success and attacker debuff. When the attacker is unknown retain a defender-only result. Keep original packet-only visuals even if the gameplay outcome cannot be reconstructed. Counterspell is a separate item route. Carry the confirmed tick and lifetime to E and D.
4. **D01–D03, D06** — prefer an original resource start. For proven missing phases use a derived request with the same stable identity. Resolve same-tick packet order before spawning. A later matching authoritative request takes over without a second onset. Preserve genuine parallel effects, separate attacker and defender, and allow tails on ordinary stops. Track the constrained symbol through moving and stationary cases. Compare its distance against authored limits at fixed simulation steps.
5. **E03, E11** — sample the correct animated attachment for that pawn at that tick, including after a dash cancellation. Expose missing joints explicitly. Verify that a recycled handle, alternate model or spectator switch cannot acquire the previous pawn's state.
6. **F01, F02, F07** — submit the applicable model, rope, sprite, trail, light and status passes to eligible cameras. Validate light and symbol separately. Confirm any observer restrictions and refresh masks. A new light cannot prove the main effect was submitted. Keep one world simulation per instance.
7. **A07, A08 and an independent reviewer** — replay two defenders at once, success, miss, interruption, held state, item variant, death, seek and same-index reuse. Compare an original-first trace, a derived-first trace, a missing-original trace and a control with neither. Require exactly one logical onset per expected phase and target after deduplication. Count individual children and render passes separately. Verify stop and final retirement, including the next refreshed Grid tile and a separate Focus run. Any unobserved real case retains its own open entry even after synthetic tests pass.

| Historical row | File under particles/ | Direct starts | First unresolved question |
| --- | --- | ---: | --- |
| observed-156 | abilities/melee/melee_parry.vpcf | 639 | D06 ConstrainDistance and F02 StandardLight, plus owner timing |
| observed-269 | abilities/melee/melee_parry_success.vpcf | 206 | Is the correct defender receiving one success at the correct time? |
| observed-569 | upgrades/spellbreaker_parry.vpcf | 35 | F02 Omni2Light, item identity and visibility |
| observed-650 | upgrades/spellbreaker_parry_success.vpcf | 21 | Can success be distinguished from an ordinary melee parry? |
| archive-5795 | abilities/melee/melee_parry_debuff.vpcf | 0 | Does a child, modifier or client-only event supply the victim phase? |

The zero is an observation over the historical corpus. Do not generate a victim phase on every active start. Avoid hard-coded durations. Estimate missing timing only as a labelled approximation.

## Next integrations

| Slice | First producer | Consumers and minimal test | Failure attribution |
| --- | --- | --- | --- |
| Kelvin short flight | A04 and C05 isolate ticks 3761 and 4229 | D preserves the flight until its own impact, F submits it, A checks slot 2 and a negative shot at 3853 | Separate missing input, queue admission, motion sampling, cached tile and missing mesh submission. Check physical versus displayed slot numbering. |
| NPC fire | C03 joins real owner, variant, shot and muzzle | E03 supplies the joint, D04 orients the control point, F03 handles the sheet, A counts positives and false matches | A matched muzzle cannot close projectile motion. Replay shifted timestamps and swapped variants. |
| New neutral | E01 maps the real model and E02 handles late model data | E05 samples idle, attack and death, C resolves contact, D samples effects, F submits model and material | Missing prepared assets, missing mounted assets and a failed decode require different remedies. |
| Persistent aura | B08 identifies caster, targets and radius | E03 supplies poses, D03 keeps scalar channels, D08 samples the mesh, F05 projects onto surfaces | Compare moving caster, two victims, split floors and last victim removal. Check independent aura expiry. |
| Cable | C11 or B09 provides two lifetimes | E03 samples both, D10 simulates points, F04 emits the cable, A verifies both views | Distinguish detached endpoint, invalid constraint, zero width, clipping and stale batches. |
| Objective and pickup | E06, E09 and E10 provide phase and ownership | B13 updates score and timers, D02 resolves linked effects, F renders, A checks phase ordering | PVS exit is not proof of death. A carried bag, a dropped bag and an award have different lifetimes. |
| Per-camera effects | B07 and B11 expose team, target, status and missing data | F12 and F13 apply camera-local behavior, A12 uses the chosen listener | Switching Focus cannot transfer effects to a new pawn, leak hidden targets or duplicate sound. |

## Inventory reconciliation

All counts below are historical. The ID prefix and row number locate the exact record within the immutable report. Use the original key when comparing builds. Preserve case, resource root and serial where applicable. Assign one primary owner to each row and link supporting evidence from every dependent lane.

| Prefix | Rows | Routing and first split |
| --- | ---: | --- |
| hero | 168 | B01 → B02, B10, B14. See the [roster](roster.md) for the 135 flagged slots and all unflagged controls. |
| development | 8 | B01 keeps Violet and Baba separate. Check recorded builds even when unavailable in current selection. |
| observed | 834 | D12 distinguishes 596 with missing class names including three dedicated paths. A07 and F01 check actual draws. |
| operation | 237 | D, F and A share the implementation by function. Check all 69 names found in native branches for partial semantics as well as the other 168. |
| item | 173 | B09 separates activation, passive, proc, owner and effect dependencies. Keep removed shop entries for historical recordings. |
| projectile | 173 | C01 separates 11 short-prediction candidates, 15 dual routes, three incomplete parameter sets and 144 others. |
| neutral | 46 | E01 starts with 14 absent model mappings. Check dock creature, park watcher, rooftop pigeon and street trash in all three strengths plus normal and weak mushroom. Retest the other 32. |
| network | 70 | C01 checks 69 name matches plus the excluded `CCitadelProjectileTouchVolume`. Verify actual motion before classifying a volume as a shot. |
| state | 360 | B06 checks 18 apparent reads and 342 others, including indirect handling. Distinguish a state used in logic from its presentation. |
| message | 79 | A03 reconciles each numeric ID with the assigned lane in `tools/parity-plan.mjs` and checks generic and entity messages separately. |
| animation | 44 | E04 joins model variants, actual available clips and runtime graph choice. |
| particle-message | 41 | D01 checks nine apparent reads, three partial fields, one index-only route and 28 absent fields against actual packet handlers. D11 covers overrides. |
| ability | 850 | B10 joins all definitions, including helper and replacement routes, to the slot, item and cast index. |
| archive | 18,079 | D12 walks Citadel plus Core once. Reuse shared decoded nodes but retain repeated parent edges. A05 covers new resources, map mounts and changed keys. |

For the 11 candidates start with `ability_ice_grenade` and `ability_baba_hexing_brew_throw`. Include Nano proximity ritual, Necro kill summon trigger, Nurse leech therapy, Trapper fear and poison jar, Werewolf net, Chrono pulse grenade, Tengu urn and Operative Blindside. The three incomplete records are `ability_baba_hexing_brew`, `ability_skyrunner_flakshot` and `ability_werewolf_unloadgun`. Keep the 15 dual paths in a separate test set. Verify which source actually exists for each launch before deriving any additional motion.

## Evidence and recovery

- Each reproducible case needs the input digest, build, source ID, inclusive tick window, owner and target lifetimes, actual resource or field, expected positive and negative outcomes, measured stage results, exact command and tested revision. Use a short run identifier to join logs. Exclude user chat and account data.
- For bulk reconciliation join each report to ledger keys, reject duplicates or ambiguous matches and leave unmatched rows open. Preserve prior evidence and write a separate candidate file locally. Compare row counts, IDs, key and task with the original. Validate the candidate set with the checker, then have the sole owner apply the reviewed differences. Keep the previous copy until the next verified checkpoint.
- At each integration commit record the last passing case, remaining IDs, first failed stage, expected producer, consumer, next command and run identifier. After an interruption inspect current changes, reconcile any partial writes, rerun the checker and reproduce the last passing and first failing controls. Never overwrite newer changes with a historical checkout.
- Review partners rerun independent controls on the combined revision. Return work to PARTIAL if only a subset is proven. Preserve the difference between unsupported behavior, unavailable input and an untested branch. A successful process exit with no matching samples cannot close a case.
