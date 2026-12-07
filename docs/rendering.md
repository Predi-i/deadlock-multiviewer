# Rendering

Multiviewer shares scene geometry, images, hero actors and animation across its preview cameras. A tile is a 384 × 240 render texture showing a reconstructed third-person viewpoint on the match map. The diagnostic single-camera target is 1280 × 720 and uses the detailed map. The game client renders the broadcast independently.

## Camera and movement

Source yaw and pitch define the camera's aim. The common position mapping from Source `[x,y,z]` to the preview is `[x,z,-y] * 0.01`. VRF exports glTF positions in a different basis, with metres already applied. The asset preparation path composes that basis conversion and node transforms with Multiviewer's scale. Hero files remain in their exported basis and the runtime applies the matching transform.

The shoulder camera starts from the player, aims along the sampled view, and tests candidate shoulder positions against the collision hash. It tries the alternate shoulder if the preferred camera is blocked. Where neither shoulder has clearance it moves toward eye height, and that camera's layers can hide its own actor while other previews still show the actor. Camera pose and player movement interpolate between received snapshots; angular interpolation follows the shortest yaw arc. The reconstructed camera has Multiviewer's own shoulder offset, height and collision policy.

Hero facing uses the pawn's eye yaw and converts the network skeleton yaw into the same basis. Camera angles are sampled separately. Movement relative to facing selects an authored directional clip. If a direction is missing, the model turns toward travel while it uses the forward clip. The runtime keeps the raw `root_motion` orientation where the skeleton requires it and applies the recorded pawn position. Aim offsets are applied after animation evaluation and removed before the next evaluation.

Zipline detection compares position and movement against an authored route and confirms the transmitted modifier near the cable. When several original ride clips are available, preparation selects one that keeps a hand raised through the loop. The preview aligns that hand to a nearby cable and moves the shoulder camera sideways away from it.

The death camera holds the last valid body position for five seconds of replay time. It uses an authored collapse where available and a procedural fall for rigs without a collapse clip. The next view frames the six `info_team_spawn` points in the player's Midtown base until the player respawns.

Gunfire uses the reported origin and direction. The trace is clipped against Midtown and the muzzle attachment is used when available. The tracer and muzzle flash sample the extracted default particle textures. The preview captions show the localized name from the reported ability event. Full Source 2 ability particle simulation is provided by the game client.

## Hero skinning

Some source rigs exceed the 256-joint palette available to one mesh in the target renderer. Abrams' source rig had 499 joints. Preparation partitions triangles into compatible palettes, remaps their joint indices, and preserves each used joint's original bind transform and inverse-bind data. Weight preparation keeps up to four strongest normalized influences. Trimming a skin to the first 256 source joints breaks parts of the mesh.

Authored optional body, cosmetic and ability geometry is restricted to the default visible selection. Cloth joints authored for game simulation can stretch when played as ordinary bones. Preview preparation anchors affected cloth to the body while preserving its rest-space position. This stabilizes idle and motion clips without simulating the game cloth system. The prepared character meshes and embedded maps use original material data within the supported subset; expression morphs and many hero-specific animation states are still absent.

## Map paths

| Path | Rendering role |
| --- | --- |
| Detailed Midtown | Source-derived material textures, PBR material inputs, baked irradiance and separate decals. Used by Single view and available as a grid comparison. |
| Batched Midtown | The tactical export keeps the playable layout and uses simplified geometry, texture-array albedo and a less expensive preview shader. |
| Collision binary | CPU spatial hash for camera rays. The collision polygons are read for intersection tests. |

Final spatial cells are 12 × 24 × 12 in Multiviewer scene units. Opaque and masked geometry can batch by cell and compatible material. Transparent primitives keep separate draw ordering.

[The preview material](../native/src/preview_map.rs) consumes a custom `_DIRECTOR_SURFACE` vertex attribute with the array layer, alpha cutoff, lightmap participation and unlit flags. [The shader](../native/src/midtown_preview.wgsl) reads the original UVs, vertex color/tint and baked atlas, and uses lower-cost lighting and fog. Alpha test, blend, cull and depth bias choices keep foliage, transparent props and surface overlays from being grouped into incompatible passes. The atlas build uses the original exported textures instead of the four projected materials from the early collision renderer.

The detailed path includes a [local Bevy PBR patch](../native/vendor/bevy_pbr) that shares a GPU lightmap slot by image asset ID across mesh instances and reference-counts each slot. The UV rectangle and sampling settings stay per instance. Replacement and deduplicated loading matter when several thousand meshes sample one atlas. Layered Source materials, detail shaders, light probes and full dynamic map lighting remain approximations. The base-color and baked-lightmap export cannot reproduce every runtime layer.

## Control and frame scheduling

Full rate updates all twelve tiles each render frame. Balanced updates six per frame and Economy updates four, rotating through them. The UI displays camera refresh separately from UI FPS. A cached camera pool keeps entity and target setup stable during these rotations. Single view draws one detailed camera with the shared scene. The native CLI can use the original detailed map in the grid for comparison. The preview draw distance defaults to 45 scene units and can be overridden within the supported range.

The map, rigs and lightmap-dependent draw path are checked before capture and benchmark warm-up. Steady render time and asset-ready time are distinct from the timed benchmark sample. The UI's first painted frame can precede a useful grid.

## World actors

Lane troopers, neutrals, towers and breakable props use the model resource, pose and scale from their SourceTV state. The same renderer handles both teams and changes model if the server updates the resource. It interpolates position and orientation between observations of the same lifetime. It hides objects when SourceTV stops transmitting their visibility or reports a hidden or destroyed state. Respawn and re-entry use the next observed state.

The renderer selects authored idle and forward locomotion clips when available. It derives locomotion selection from the change in sampled positions. The reference fragment contains no usable active sequence or animation-graph state for these classes. Exact attack, spawn, break and death playback and phases need additional observed signals and same-tick client comparisons.

## Combat cues

Projectile entities use one recorded trajectory for Grid and Focus. The SourceTV class table identifies projectile families. The scene interpolates position and orientation between observations with the same entity serial, uninterrupted visibility and appearance. It resolves a direct model handle or the body exported from the recorded particle definition. The installed game's null model delegates to the particle definition, including for Essence Bomb. Removal from the visible set removes the scene instance. Detonation, ground warnings and residue continue to follow their recorded effect events.

Health-loss and enemy-proximity rules highlight a tile. The default HP change threshold is 100; the operator can adjust it from the UI. Raw shot events produce short visual cues with source position and direction. Important ability events and ability-as-bullet messages can produce generic ability cues. These help identify action. Matching the complete effect, camera effect or skill animation remains the responsibility of the game client on the broadcast output.
