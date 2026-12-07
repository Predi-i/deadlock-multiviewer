# Reconstructing hero animation

The viewer currently reduces each pawn to a single gait and plays one GLB clip. Regular casting and channeling share one `cast` per hero. Ultimate modifiers and event glow share one `ult` per hero. The runtime has no cast identity or stage at this point, and repeats both clips with the frame clock. A procedural aim pass rotates the spine and head after clip playback, including during casts. [Runtime selection](../native/src/animation/update.rs) · [Aim pass](../native/src/animation/layers.rs)

The asset preparation picks the first available clip for each role and removes morph and root translation channels. The pose-root correction estimates some travel from pelvis endpoints. This was designed around ordinary movement and can change the spatial relationship between the pawn and a special-action pose. In the 50 current detailed and Grid hero exports, 49 models have `cast` and 17 have `ult`. The two asset sets have matching clip-name coverage and skeletal channels for those clips. Lash, Abrams, Geist, Bebop and Yamato each have only `cast` for abilities. Haze and Holliday have one of each. [Hero preparation](../tools/prepare-authored-heroes.mjs)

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

The audit extracts the network containers. Decoding the task topology and sampling the resulting poses remain open. The schemas expose Source 2 sample, blend, overlay, additive, foot IK and other pose task types. Esoterica's public task serializer is a starting point for investigating the encoding. Confirm Valve's version, task IDs and bit layout against actual captures. [Esoterica task serializer](https://github.com/BobbyAnguelov/Esoterica/blob/main/Code/Engine/Animation/TaskSystem/Animation_TaskSerializer.cpp)

## Playback roadmap

1. **Decode one recorded pose end to end.** Use a short window with base movement and a change of topology. Resolve the graph, skeleton and clip references from the matching game build. Verify the first sampled clip and phase at several ticks against the official spectator replay. Establish how the active slot and serialization iteration control cached topology and recover after joining mid-match.
2. **Evaluate the observed tasks.** Start with clip sampling, synchronized cycles, blending, additive offsets and bone masks. Add IK, secondary skeletons and constraints in the order they appear in verified traces. Reuse shared model and clip data and evaluate each pawn pose once for all cameras. Use SourceTV ticks for pose time and interpolate compatible samples for display. Invalidate cached state on identity, graph or serialization changes. Keep the existing pose path available for unsupported versions and tasks.
3. **Apply the result to the complete rig.** Keep replicated movement at the actor transform. Preserve the evaluated model-space body and pelvis offsets, including vertical displacement. Map the skeleton to the detailed and Grid skins and use the same pose for weapon, hand and particle attachment queries. Suppress the procedural aim layer and pelvis correction on poses that already include those adjustments.
4. **Compare against the official client.** Match game build, pawn, view and tick. Compare action order, impact timing, the pelvis, head, hands, feet and weapon anchors. Include Lash grounded and dropped from several heights, Abrams ground and airborne charge, hit and miss, Geist moving while casting, Holliday zipline transitions, ordinary directional movement, reload, stun and death. Repeat the checks whenever the archive or recipe version changes. Measure frame-time tails with all twelve cameras active.

While the recipe decoder is under development, the existing path can use an ability-specific clip catalog with start, active, impact and recovery phases. Use ability identity and observed phase ticks where the feed provides them. Preserve authored loop flags, apply aim only on the intended joints, and keep the locomotion pose for unknown ability states. This offers an incremental improvement for assets with good evidence and leaves the recipe decoder as the route to spectator pose fidelity.
