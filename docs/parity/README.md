# Deadlock spectator parity · six-agent implementation plan

**Goal** — a reliable reconstruction of match action in all twelve Grid feeds and Focus. The primary success case is a real cast or interaction whose identity, motion, outcome, draw and cleanup can be traced through the integrated application. The scope includes every outstanding family from the December audit, including later audio, HUD, physics and map work. Preserve a usable build between increments. An approximation or an unavailable input stays visible in the register.

## Start here

Read [the integration walkthrough](integration.md) for the first joint cases, [the roster](roster.md) for exact signature keys and [verification](verification.md) for commands, tick selectors and final checks.

The original **local** checkpoint is `e0fbe201cec6aad15f5a9d8096a01bc80a3d66a4`. Its parent is `abf8612`. Start from the latest working tree. These revisions identify the audit inputs and are not checkout instructions.

**Six concurrent subagents total.** Dot dispatches six peers. A is the technical lead and owns the A workstream. B through F are the five implementation owners. Every reference to the lead means A. Dot handles launches, status, message relay and the delivery of A's report. A owns technical decisions, interface contracts, integration, tests, commits and acceptance. A never approves its own changes.

### Dispatch and review queue

1. Dot checks the current session's actual capacity and available settings. Request `gpt-6.3-astra` with `ultra` for all six, including A and any later reviewer. Report any mismatch. Do not silently substitute a different model. Use fresh contexts with explicit briefs. Launch A first, then B–F as direct peers. No nested agents. Send A the five handles and give each peer A's handle. Relay messages via Dot if direct messaging is unavailable.
2. A publishes ownership, the initial interfaces and the integration order. B–F may immediately inspect their files and build failing cases. A keeps the shared checkout coherent, schedules expensive runs and prioritizes unblocking the five workers over later A tasks. Keep all 84 original tasks, six mandatory migrations, subsequent findings and historical rows in scope. Continue across waves.
3. Keep an independent review **pending** from the start. Treat this as a dispatch instruction. Never assume a native queue. A nominates a stable integrated commit, changed paths, task IDs, tests and risks. Wait for a B–F worker to finish its handoff and for the host to confirm free capacity. Do not count a silent worker as a free slot. Keep A available. With five active agents and one confirmed vacancy, Dot may start one fresh reviewer R. At most six are active, including R. If only existing sessions can be reused, give the review to a free non-author. Never displace unfinished work by force.
4. R is read-only on project files and ledgers. Check that the supplied revision is still being tested. Report drift, independent positive and negative results, any new identity-based override, false acceptance, missing draw, duplicate, regression and reproduction command. Send findings to A. A routes fixes to the owner, integrates them and requests another check at the new revision. Repeat within capacity. Keep pending reviews and owner follow-ups with A and Dot until complete.
5. Require a non-author for each sign-off, particularly A's integration and audit code. A records the external verdict for A14. If R is unavailable, use an independent peer or leave the review open. The final review covers the combined revision, including changes made after earlier reviews. A provides the Russian technical report with commits, evidence, remaining IDs, blockers and next steps. Dot forwards it with actual dispatch and model details.

## Shared implementation rule

The six migrations A+001 through F+001 are required. Start them alongside the first wave. Every hero or ability named in a card is a regression case. Implement the underlying mechanic once. Reject production behavior selected by a specific hero ID, ability substring, resource hash, model name, replay tick or equivalent hand-written exception. Moving the same switch to JSON, a recipe per hero, a shader or a build script does not satisfy this rule.

1. Select the implementation by recorded event, authored component, graph operator, rig structure, material or validated field semantics. Keys may locate authored data. Preserve real differences in that data, exact protocol fields and named test fixtures. Trace the source of each parameter. Do not erase existing asset mappings simply because they name a hero.
2. Before replacing a special case, record what it actually does, including missing output. Require a regression test for that case, an unrelated consumer of the same mechanism or a renamed synthetic equivalent, and an adverse case. Change identifiers while preserving semantics, then vary the data while keeping identifiers constant. Prove behavior follows the data.
3. Replace one family at a time. Compare inputs, lifecycle, transforms, Grid and Focus submissions, cleanup and cost. Remove the obsolete bypass, duplicate constants, registration, dead consumers and stale documentation in the tested integration. Preserve existing user assets. A dependency that cannot yet be derived stays PARTIAL or BLOCKED with an owner, evidence and next step. Do not count compatibility fallbacks as completed migrations.
4. The lead reviews the production diff and records the removed branches and remaining exceptions for every lane. A owns detection and independent replay evidence. B owns classification, C owns the area tracker and its content module, D owns link semantics and ingest routing, E owns rig preparation and F owns renderer routing and the combat exporter. The lead edits shared registration and rehearsal code. Reject a patch that passes only the named example.

**First regression to investigate.** At `e0fbe20`, `ingest/source2/native_particles.rs` and `particles/render.rs` exclude the same five resources. Four belong to Lady Geist and one to carried souls. The Life Drain link reaches the timeline, but the only calls found to `effect_links()` are in a test. Treat the beam as unverified. Trace instance 84005 at tick 114037 to an actual draw before claiming it works. Keep carried souls as a separate positive control during migration.

### Six work orders

Give A the dispatch instructions above and [A.md](A.md). Give B–F the common prompt below and exactly one assignment each. Every agent needs the project root, both sets of workspace rules and paths to the existing reports and ledgers. All file roots in the cards are relative to `native/src/` unless the path starts with `shared/`, `tools/`, `extractor/` or `docs/`.

> You own assignment LETTER. Read the applicable workspace and project rules, docs/parity/README.md, verification.md and LETTER.md. Read current sources and tests before using historical assertions. Work the register in wave order. Start independent tasks when a shared hook is pending. Implement changes and negative tests, then provide the lead small reviewed changes, measured evidence and exact interface requests. Change only your files and your evidence. Do not stage shared work, start game tools, inspect screenshots, create child agents, change global settings or declare parity from asset presence. Report any conflicting edits immediately. Continue until the assigned scope is exhausted or each remaining blocker has a reproducible next step.

| Worker | Deliverable | First independent result | Review partner |
| --- | --- | --- | --- |
| [A · Lead, evidence and audio](A.md) | Coordinate B–F, integrate, own census, test runner, reference simulation, draw attribution, cost and audio | Ownership, interfaces, baseline and fixture selectors | F checks draw attribution, B checks audio ownership, R or a non-author checks integration |
| [B · Gameplay and HUD](B.md) | Slot identity, parry, modifiers, items, spectator state and UI | Slot tests plus a parry lifecycle with original-packet suppression | C checks event attribution |
| [C · Combat](C.md) | Projectiles, NPC fire, impacts, melee and contact queries | NPC positive and negative controls plus both short Kelvin launches | E checks attachments and collisions |
| [D · Particle simulation](D.md) | Protocol, graph compiler, control points, lifetime, CPU operators and providers | Replayable control-point input and first frequent missing operations | A checks deterministic replay |
| [E · Actors and world](E.md) | Missing models, animated NPCs, objectives, loot, attachments, AG2 and physics | Neutral fallback plus current pose sampling contract | D checks attachment semantics |
| [F · GPU and map](F.md) | Particle renderers, projection, map materials, lighting, cameras and screen effects | Countable draw, original light inputs and cable endpoints | A checks both modes |

With fewer slots keep A and rotate B, D, C, E and F as capacity permits, preserving handoffs and prioritizing unfinished implementation. Substitute saved fixture data for a pending live provider only in tests. Require integration on the real provider before acceptance.

## Baseline and safety

1. Read the global and project rules in full. Follow the workspace rule for updating the game tracking checkout before checking native resources. The lead coordinates the refresh and pins the tracking revision for that pass. Do not update the application checkout from a remote as part of this job.
2. Record `git rev-parse HEAD`, `git status --short --branch` and the working diff. The WIP baseline is the local commit immediately preceding the initial plan commit. Verify that `native/src/ingest/source2/{abilities_vdata,bullet_travel,world_props,demo_window}.rs`, `native/src/scene/vpk_model_cache.rs`, `native/src/grid_atlas_cue_audit.rs`, `native/src/diagnostics/focus_cue.rs`, `native/src/bridge.rs` and `extractor/src/pickup_audit.rs` exist. Preserve later changes. Do not reset, stash or overwrite another person's files.
3. Record the actual local client build, package roots and exact input digests. Check that the sibling Haste and source2-model path dependencies in Cargo.toml resolve. Confirm access to the ignored hero, combat and demo assets. A fresh Git checkout alone does not include them. If isolated worktrees are used, follow host worktree rules, carry over the same base and arrange access to dependencies and local inputs without changing committed paths or sharing writable caches. Otherwise use this checkout with strict file ownership.
4. Check for test tools, including local protoc. Run baseline tests before implementation. Use the precise [verification commands](verification.md). Save unique outputs under the designated local task folder. Only the lead schedules full builds and heavy replay or GPU runs in a shared checkout. Use a single test thread if necessary. After any Rust changes run `cargo test --bins` in native on the combined state, plus affected extractor and tool tests. Record which revision and patch set were tested.
5. Keep all existing defaults, schema, cache versions, wire formats, package markers and game content unchanged. Get the user's explicit approval only for changes that actually need it. Keep working on independent pieces. No push or PR. No mod build, resource compiler, game installation, addons access or VPK generation. Use offline and numerical checks exclusively. Preserve all user captures.
6. In a shared checkout only the lead stages and commits. Review diffs and select only the tested paths or hunks. Never stage the entire checkout to collect worker changes. In approved isolated branches, keep focused local commits and tell the lead the exact base and commit order. Follow configured Git identity. If a regression appears, isolate the responsible new hunk and correct it without discarding unrelated work.

## One writer for shared files

The lead owns `native/Cargo.toml`, lockfiles, `main.rs`, `app/**`, `director/**`, `ingest/source2/mod.rs`, `ingest/source2/ingest_tests.rs`, `ingest/rehearsal.rs`, `match_state/{mod,timeline}.rs`, `scene/mod.rs`, `scene/warmup.rs`, shared `vpk.rs`, application-wide schedule, this README and verification.md. For any uncatalogued shared file ask the lead to assign one writer before editing. Each worker owns their assignment file until handoff. A partner sends review notes to the lead rather than editing another card.

- **Lead → all.** Keep one packet visitor and one timeline. Add small module calls and the minimum internal data needed. Preserve original inputs and backwards compatibility. Prefer feature-local unit tests. Include existing Frame and Player construction sites in any internal change. Never encode a new field in an existing persisted format without approval.
- **B ↔ C.** B publishes key, hero, slot and ability handle resolution. C owns the parser in events.rs and forwards observed shot, contact and melee evidence to B and E. Use full handle or verified lifetime, shooter, shot and pellet when known. A victim-only event cannot identify the attacker.
- **B, C, E → D.** Send candidate visual events with source, raw tick and packet order, owner and optional target lifetimes, effect resource, phase and transform provenance. Match exact original events first. Scope suppression to the same phase of the same instance. Separate start, active, stopped tail and retired. A raw particle index may be reused at the same tick.
- **E → D, C.** Publish pose and attachment samples keyed by entity serial, actor variant and sample time. Capture transforms after the matching pose is applied. Include invalid or unavailable state. Convert Source coordinates once and keep scalar control-point channels raw.
- **C → D, E, F.** Share an immutable contact query with explicit coordinates, normal and optional surface. Keep existing camera queries stable. Preserve unknown material and handle multiple floors. F supplies any material resolution. C owns static physics and F owns map rendering.
- **D ↔ F.** D edits archive.rs and exposes required render parameters. F owns render.rs, particle materials and WGSL. Agree before changing enums or exhaustive matches. Split shared world simulation from per-view facing, visibility, ordering, light and screen effects. Give A a stable mapping from a submitted draw range to its resource instances and active views.
- **A ↔ F.** A owns metric collectors and both cue audit modules. F adds agreed calls to atlas or particle passes. Separate queued from nonempty encoded draws. Never count an entire batch as proof for every item in it. A handles sound requests, B owns listener selection data and F supplies camera transforms.
- **B ↔ F.** B owns operator UI and item or status state. F owns camera-local effects and material application. Keep bridge protocol and existing operator decisions intact. No Panorama edits are required for native features.

An interface request should include producer, consumer, concrete source fields and units, lifetime key, missing-data behavior, smallest change location, one good fixture and one adverse fixture. The lead publishes the agreed call signature and test before two workers depend on it. Use existing types whenever possible.

## Integration order

| Checkpoint | Work in parallel | What the lead accepts before promoting it |
| --- | --- | --- |
| 0 · Reproduce | A01–A04 and each lane's first failing test | Snapshot, input availability, stable fixture identifiers, ownership and existing failures. |
| 1 · Early results | B01–B05, C01–C05, D01–D05, E01–E04, F01–F04 | Actual slot detection, neutral fallback, deduplicated parry, NPC events, two short flights, CPU operators, light and cable primitives. Register remaining missing providers explicitly. |
| 2 · Join providers | B06–B11, C06–C11, D06–D11, E05–E11, F05–F10 and A05–A09 | Poses and collision first, then lifecycle, simulation and GPU consumers. Exercise real controls in both modes. Resolve all phase duplicates and leave approximations open. |
| 3 · Complete families | A10–A14, B12–B14, C12–C14, D12–D14, E12–E14 and F11–F14 | Low-frequency classes, actor physics, atmosphere, camera, HUD, sound, complete replay and inventory reconciliation, compatibility and paired costs. |
| 4 · Independent acceptance | Lead and review partners | Rerun on the integrated revision, compare with baseline, reopen regressions, check every unresolved record and deliver exact next actions. |

Waves indicate order inside a lane. A worker need not wait for all peers to finish a wave. For example B can finish activation evidence before F has a light. Keep the full parry row partial until dependency evidence arrives. Never treat a first-wave demonstration as completion of the later waves.

## Tracking and resumption

Use [the checker](../../tools/parity-plan.mjs) with Node 24. It reads all six assignment tables. The local historical report `Deadlock-6913.html` contains 14 sections. The companion `Plan-VFX-6913.html` helps choose operator combinations. Keep both in the workspace's dated parity report folder. The original local directory `ledger-6913` has already been initialized. Find the dated folder using the workspace temp convention. Do not create a second ledger if progress already exists.

```powershell
node tools/parity-plan.mjs
node --test tools/parity-plan.test.mjs
# Define $Audit and $Ledger as paths to the original HTML and existing ledger directory.
node tools/parity-plan.mjs --audit $Audit --review $Ledger
node tools/parity-plan.mjs --audit $Audit --review $Ledger --strict
```

Only for recovery with a **new, unused** directory use `node tools/parity-plan.mjs --audit $Audit --init $NewLedger`. The checker verifies the exact historical data digest and refuses a changed report. If the HTML is missing, preserve the current ledgers, use the cards and fixture matrix, and have A regenerate a separately labelled census. Do not weaken the historical check. Compare future builds by real resource key, slot and class, not by historical display order. Append new findings with owner, reproduction and evidence to the affected card in a separate findings section and the fresh local report. Keep A05 and A14 open for unresolved additions.

### Task status

Edit only the state and record cells of the 84 baseline rows and six mandatory migration rows during execution. Preserve IDs and criteria. No raw pipe inside a cell. Use stable test names, relative files and run IDs. Keep personal paths and raw logs local.

| State | Record requirement |
| --- | --- |
| OPEN | Initial `-` until started. |
| ACTIVE | Current branch or patch, scope and first failing case. |
| PARTIAL | Delivered stage, missing stage and `next=...` with concrete input or change. |
| BLOCKED | Exact evidence of missing dependency or decision and `next=...`. Continue unrelated work. |
| REVIEW | `test=... result=...` with tested revision, counts and artifact locator. |
| DONE | Lead records `test=... result=... review=...` after independent verification. Reopen if dependencies change. |

Example partial record — `source=115804130 tick=4229 flight=sampled next=verify-encoded-slot-2-before-4231`. Example review format — `test=<actual-test> result=<run-id-and-outcome> review=<reviewer-and-revision>`. Replace all examples with measured results.

The checker pins the original order, wave, work and acceptance columns by digest, including the six mandatory migrations. Append new findings under **Findings** in the relevant card with the same six columns and sequential IDs starting at `B+002` for lane B. Include the source or new build key in the work column. Each new row participates in the same checks and final gate. Keep rows even when superseded and link the replacement. Review the Git diff for deleted findings, especially the last one. The tool cannot discover an issue that nobody recorded.

### Exact historical coverage

The six local NDJSON files account for **21,162 overlapping rows**. Each row has an immutable id, task and key. Each owner updates only status and evidence in their own file. A provides the batch join from measured outputs. D's large definition inventory is a programmatic dependency walk. Do not ask D to classify 18,079 entries by hand. Index the source once and attach reports for coherent families. Preserve per-resource exceptions. Bulk changes require actual per-key evidence in the referenced output.

- `OPEN` is the starting state. `PARTIAL` and `BLOCKED` need evidence with `next=...`. `VERIFIED` means verified at the row's exact scope. `NONVISUAL` requires evidence that a row contributes no presentation within scope. An absent observation, unknown activation, client-only cue or unsupported visible resource cannot be excluded as nonvisual.
- The owner of a historical row reconciles it with other lanes. For example D records a root and F proves renderer behavior. A subgraph that is only a child needs a tested parent route or separate controlled invocation. An archive entry can establish parsed definition coverage only. No graph-level evidence automatically closes an ability, world object, message or camera result.
- With `--review` missing, duplicates, reassignments and unsupported statuses fail. `--strict` also fails for open work or unresolved historical records. It deliberately exits nonzero on the initial plan. It does not inspect evidence quality, execute tests, validate new-build completeness or certify client parity. The lead must inspect the references and fresh-build diff.
- On interruption, preserve each patch, last tested commit, commands, last good tick, missing provider, next action, local row changes and review requests. Resume from the first incomplete prerequisite. Keep known failures with an owner. Never reset a ledger to improve counts.

### Final handoff

For each lane return delivered IDs, changed files, commits, executed tests and denominators, skipped and failed cases, artifact IDs, remaining work with owner and next step, user decisions if any, and separate offline versus client results. The lead reports proven functionality separately from approximations and unverified behavior. Include integrated commit, build compatibility, source coverage, simulation and submission results for both modes, measured performance and exact gaps. If a gate is red, report partial completion and preserve the run so it can continue.
