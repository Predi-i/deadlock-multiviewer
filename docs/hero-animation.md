# Reconstructing hero animation

The viewer decodes signature-ability handles, cast delay, completion and channel state from the pawn and its ability entities. The timeline samples the selected authored phase by replay tick. It tracks airborne starts, landings and observed hits, and resets action state on replay restart or pawn changes. The ability slot arrives as a signed-enum wire word. The four signature slots appear as `0, 2, 4, 6` in the checked recordings. [Network fields](../native/src/ingest/source2/animation.rs) · [Timeline](../native/src/match_state/animation.rs) · [Runtime selection](../native/src/animation/playback.rs)

The build 6899 export has 2,602 clips per asset variant, including 326 ability-phase clips across 49 of 50 rigs. Detailed and Grid models use the same clip names and phase selection. Locomotion includes directional, sprint, jump and landing clips where available. Measured aim and shot deltas layer over weapon stances, with procedural aiming disabled during full-body authored actions. Assets from the previous export can still play their generic cast and ultimate clips. [Clip catalog](../tools/hero-action-clips.json) · [Hero preparation](../tools/prepare-authored-heroes.mjs) · [Asset tests](../tools/hero-animation-assets.test.mjs)

## Locomotion and transitions

Legacy sequences and compiled animation clips can put the same pose in different `root_motion` bases. Asset preparation folds the animated basis into its children before the clips enter the blend graph. Standalone poses retain their placement while blends share a common joint space. Ground loops remove residual horizontal drift because the match timeline owns the actor's travel. [Pose preparation](../tools/hero-pose-basis.mjs)

The renderer blends neighboring directions on one gait cycle. It uses each rig's low-foot trajectory to estimate stride length and align left-foot contact across directions. It advances the shared cycle from match time and horizontal speed. Existing clip weights fade through interrupted transitions. Reload clips affect the upper body while the underlying gait continues. Aim extremes are relative to the neutral pose and recoil returns to identity. [Gait sampling](../native/src/animation/stride.rs) · [Blend state](../native/src/animation/blend.rs)

Directly sampled poses hold the requested keyframe, including the final key of a windup or death. Free-running clips advance at the replay clock's rate. This keeps them aligned with the rest of the replay during buffering, capture and playback speed changes.

## Authored action layers

Asset preparation can read the original graph and skeleton data alongside the GLB export. It matches the actual source clip by resource path and uses a static state mask or clip speed when its observed uses agree. The renderer applies fractional joint weights to an action overlay while locomotion, airborne poses and landings continue underneath. A movement ability can still override the base pose. Reloads use the same overlay blending with the exported upper-body channels. Conditional masks and ambiguous clip uses retain the existing selection path. [Graph metadata extraction](../tools/hero-action-layers.mjs) · [Overlay blending](../native/src/animation/overlay.rs)

To include the verified action metadata in the generated hero stances, dump the original DATA blocks from the archive and pass the dump directory to asset preparation.

```powershell
& $viewer -i $archive -f 'animgraphs/animgraph2/' -e 'vnmgraph_c' --block DATA > "$work/animgraph-data.txt"
& $viewer -i $archive -e 'vnmskel_c' --block DATA > "$work/animgraph-skeletons.txt"
node tools/prepare-authored-heroes.mjs "$work/hero-exports" "$work/heroes" "$dependencies" "$work/groups" --lod "$work/heroes-lod" --stances "$work/hero-stances.json" --graph-dumps "$work"
```

## Grid skin support diagnostics

The authored reduction and the in-memory Grid reduction both pin the extrema of each
dominant joint's indexed support plus one peak for joints with only secondary weights.
IDs are local to the primitive's skin. The second pass may retry one lost one-ring,
but does not load a Full GLB as a fallback. Existing generated assets need a new
offline bake to recover vertices that were already absent from Grid.

Target one prepared pair at a time (Python 3.10+ and NumPy). The read limit is
decimal MB of requested spans, not the size of the whole file. The report hashes
the addressed spans only. Compare the same named joint ancestry and inverse binds,
not numeric slots. A zero radius flags a degenerate dominant region, **not** proof
of a complete limb collapse after compositing.

```powershell
python -B tools/test_check_hero_lod.py
$env:DM_MESHOPT_SIMPLIFIER = (Resolve-Path "$dependencies/node_modules/meshoptimizer/meshopt_simplifier.js").Path
node --test tools/hero-lod.test.mjs
python -B tools/check-hero-lod.py native/assets 13 --max-mb 16 --probe "$work/baseline.bin"
node tools/rebuild-hero-lod.mjs native/assets 13 "$work/candidate" 48 24
python -B tools/check-hero-lod.py native/assets 13 --max-mb 18 --lod-dir "$work/candidate" --probe "$work/candidate.bin"
```

Use new paths, outside the asset search tree. The one-model tool expects matching
prepared files; it rejects different part layouts, incompatible shared binds and
more than 10% growth in skinned triangles. It leaves Grid clip and texture data
untouched. This diagnostic is not an asset installer.

The probe contains only positions, joint rows, UV0 and indices for eligible
primitives; the report lists any omitted by the 2 MB cap. Run the separate native
A/B on each probe from `native/` with `DM_LOD_PROBE` set to the absolute path:
`cargo test --bins measured_grid_skin_support -- --ignored --nocapture --test-threads=1`.
It compares retained vertex rows, protected pins and triangle counts. These checks
do not establish live AG2, atlas pose selection, GPU timing or rendered parity.

## Authored examples

The installed build 6899 resolves these variants of the shared AnimGraph 2 hero graph.

| Hero | Verified resource evidence |
| --- | --- |
| Lash | Slot 1 is `citadel_ability_lash_down_strike`. The graph's Ground Strike branch has ground, airborne start, airborne loop and airborne impact states. The ability branch uses a bone mask. The source also has separate Grapple, Flog and Death Slam clips. |
| Abrams | Slot 2 is `citadel_ability_bull_charge`. `abrams_playercontrol_abilities` references a precast and a loop with ground and airborne branches. The ground clip passes through speed scaling and the airborne branch uses a 1D blend. `abrams_ability_mask` references the impact toss. The locomotion graph also has a distinct Siphon weapon stance. |
| Geist | Blood Bomb has directional and crouched movement clips in a 2D blend space. Life Drain has a separate masked cast clip. |
| Haze | The model binds its own AnimGraph 2 variant, with distinct aim, shooting, additive and ability-mask subgraphs. |

VRF can read the original clip poses, root motion, events, float curves and secondary tracks. Its AnimGraph 2 runtime is a reference for evaluating graph resources, with limits around runtime parameters and external slots. Standard GLB export omits the running graph and engine constraints. [Source 2 Viewer format support](https://s2v.app/ValveResourceFormat/guides/format-support)

## Observed network pose recipes

The offline extractor reads `CBodyComponent.m_animationController` from hero entities. It pairs the active entry in `m_SerializePoseRecipeAG2Slots` with `m_SerializePoseRecipeAG2Dynamic` after processing the tick. It records the format version, primary graph ID, external resource IDs when available, graph and serialization iterations, and the raw payloads. Graph IDs resolve against canonical VPK resource paths with the same hash already used for particle resources. [Animation audit](../extractor/src/animation_audit.rs) · [Resource IDs](../shared/source2_resource.rs)

```powershell
cargo run --release --locked --manifest-path extractor/Cargo.toml -- audit-animation native/assets/demo/broadcast.bin "$work/source-tv-recipes.ndjson"
cargo run --release --locked --manifest-path extractor/Cargo.toml -- audit-animation "$replay" "$work/lash-recipes.ndjson" 2317 2429
cargo run --release --locked --manifest-path extractor/Cargo.toml -- audit-animation "$replay" "$work/abrams-recipes.ndjson" 7153 7298
```

Use fresh output paths. Tick bounds are inclusive and restrict the output while retaining earlier decode history. The audit emits changed, complete recipes per pawn index and serial. It also reports pawn updates with missing or empty recipe data.

- The packaged SourceTV window from match **147950421** produced **19,319** changed recipes for 11 pawn identities over ticks 111944–114246. All observed recipes use algorithm 2 and version 3. Topology sizes range from 2 to 47 bytes, and dynamic samples are 96 or 128 bytes. All 11 primary graph IDs resolve against the installed archive. Geist's topology changes on the observed Blood Bomb and Life Drain event ticks, 112141 and 114037.
- Official replay **141230379** contains 105 Ground Strike and 42 Shoulder Charge events. The first events at ticks **2333** and **7169** also match changes to the corresponding ability entities' cast completion fields. Lash's graph topology changes at 2329 and again at 2337 and 2339 around the event. Abrams's topology changes at 7169 and 7170. The bounded traces contain 113 Lash and 146 Abrams pose recipes for the respective heroes. The replay's build is 6864. Confirm the graph dependency revisions before comparing poses against 6899 resources.
- The first four dynamic bytes, read as a little-endian integer, equal the audit tick plus one in 19,316 of the 19,319 SourceTV samples. Around both official replay fixtures the same value is offset from the replay tick by 6803. Treat this as a timing observation until the header semantics and reset behavior are verified. Version 3 samples from the replay also include 64-byte dynamic blocks.

The version 3 topology can be checked from the existing trace without changing its format:

```powershell
node tools/check-pose-topologies.mjs "$work/source-tv-recipes.ndjson" "$work/lash-recipes.ndjson" "$work/abrams-recipes.ndjson"
```

In the recorded version 3 topology, least significant bits come first. The first four bits give the width of task indices. The task count uses that width, followed by one four-bit type and the type's input indices for each task. An input always refers to an earlier task, and the final byte is padded with zeros. The checker verifies this layout and the observed type arities across 22,427 rows. [Topology checker](../tools/check-pose-topologies.mjs) · [Esoterica task serializer](https://github.com/BobbyAnguelov/Esoterica/blob/main/Code/Engine/Animation/TaskSystem/Animation_TaskSerializer.cpp)

A bounded decode resolves Victor's transition at ticks 113170–113179. The base samples are `weapon_run_n` and `out_of_combat_run_n`, with a small `out_of_combat_run_nw` contribution on the first two ticks. The two forward clips share a normalized phase. The out-of-combat blend rises from 60 to 239 out of 255 while ordinary movement flags remain unchanged. The shared phase wraps from 65453 at tick 113173 to 1842 at tick 113174. Both source clips have a duration of 0.5333 seconds. Two single-sample Abrams recipes resolve to `ability_charge_precast` at 7170 and `ability_charge` at 7197. These checks cover resource indices, sample times and the observed task inputs. The client's final bone transforms remain the reference for validating an evaluator.

## Native AnimGraph 2 pose evaluation

When Deadlock's compiled archive (`pak01_dir.vpk`, resolved from the installed game or `DEADLOCK_VPK`) is present and a hero entity provides a version 3 AnimGraph 2 pose recipe (`algorithm == 2`, `version == 3`), the viewer evaluates Deadlock's serialized pose task DAG directly instead of estimating actions from movement flags and the interim clip catalog.

- **Network capture.** Each tick, [source2/animation.rs](../native/src/ingest/source2/animation.rs) reads `CBodyComponent.m_animationController` (`m_SerializePoseRecipeAG2Slots`, `m_SerializePoseRecipeAG2Dynamic`, primary and external graph/clip IDs, graph and serialization iterations) and attaches the compact [PoseRecipe](../native/src/match_state/pose_recipe.rs) to each player frame, deduplicating unchanged topology byte slices.
- **VPK archive & resource table.** [ag2/archive.rs](../native/src/animation/ag2/archive.rs) indexes `.vnmgraph_c` and `.vnmclip_c` entries in `pak01_dir.vpk` by canonical resource ID, reconstructs the exact linear resource table order used by `animationsystem.dll` (recursive subgraph collection + MurmurHash3 64-bit finalizer hash-table ordering + appended external clips), parses `.vnmskel_c` bone hierarchies, parent-space reference poses and two-pass hierarchical bone mask definitions, and decodes `.vnmclip_c` compressed pose tracks on demand with caching.
- **Version 3 DAG decoder.** [ag2/decoder.rs](../native/src/animation/ag2/decoder.rs) decodes LSB-first topology and dynamic bitstreams for all 14 `CNmPoseTask` types (task IDs `0..13`), including 48-bit smallest-three quaternions, quantized positions, bone mask op lists (`Definition`, `Constant`, `Blend`, `Scale`, `Combine`), `TwoBoneIK` targets/blend modes/stretch, and `FollowBone` modes.
- **Source-space pose evaluator.** [ag2/eval.rs](../native/src/animation/ag2/eval.rs) evaluates `Sample`, `ReferencePose`, `ZeroPose`, `CachedPoseWrite`/`Read` (64-slot bank per hero), `Scale`, `Blend`, `OverlayBlend`, `AdditiveBlend`, `ModelSpaceBlend`, `FollowBone` (`RotationAndTranslation`, `RotationOnly`, `TranslationOnly`), and analytic `TwoBoneIK` in raw Source 2 coordinates, then smoothly interpolates between consecutive 64 Hz replay ticks for display frame rates.
- **Rig binding & fallback.** [ag2/apply.rs](../native/src/animation/ag2/apply.rs) maps GLB scene joints to `.vnmskel_c` bones case-insensitively and writes local `Transform`s via model-space transfer with the exact VRF basis rotation (`Quat(-0.5, -0.5, -0.5, 0.5)` and `0.0254` m/in), preserving untouched cloth/attachment nodes and suppressing procedural aiming, cable grip offsets and `DirectorPoseRoot` compensation while AG2 is active. Dead heroes (`!player.alive()`, where Deadlock switches to client-side ragdolls) and environments without Deadlock's VPK or version 3 recipes fall back cleanly to the authored GLB clip player.

## Playback verification

- `cargo test --release --locked --manifest-path native/Cargo.toml` validates:
  - analytic TwoBoneIK accuracy and bone-length preservation,
  - order-independent two-pass hierarchical bone mask interpolation,
  - loading and sampling every hero `.vnmgraph_c` and `.vnmskel_c` from the installed VPK, and
  - zero-error evaluation of all >10,000 version 3 hero pose recipes across `native/assets/demo/broadcast.bin` (including pelvis placement and `FollowBone` weapon-to-hand accuracy).
- Visual checks across `--focus` captures and 12-camera Grid mode confirm 1:1 poses for directional locomotion, sprinting, crouching/sliding, dashing, wall-attach, ziplining, reloading, TwoBoneIK weapon/leg grips, melee, abilities, and ultimates while maintaining >180 FPS in full-rate 12-camera Grid mode.

## Carried items

The Urn uses the carrier model's `idol` attachment. The carrying effect in build 6899 initializes the model renderer's radius to `0.7`, which the viewer applies to the carried model. The ground Urn uses its replicated scene scale.

The carried Soul Bag uses the `carry` attachment on the current rig. The `holding_gold_neutral` particle binds to the owning pawn. Its first control-point component updates as the player's haunted souls change. The viewer applies the authored model scale `0.5 + 0.75 * (clamp(CP1.x, 1, 3) - 1)` independently for each particle instance. The dropped bag uses its replicated entity scale. Match 147950421 records growth and shrinkage on two distinct carrier instances. [Recorded size assertions](../native/src/ingest/source2/carried_souls.rs)
