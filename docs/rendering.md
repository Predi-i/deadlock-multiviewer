# Rendering

Director shares scene geometry, images, hero actors and animation across its preview cameras. A tile is a 384 × 240 render texture showing a reconstructed third-person viewpoint on the match map. The Focus or **Single view** target is 1280 × 720 and uses the detailed map. The game client renders the broadcast independently.

## Camera and movement

Source yaw and pitch define the camera's aim. The common position mapping from Source `[x,y,z]` to the preview is `[x,z,-y] * 0.01`. VRF exports glTF positions in a different basis, with metres already applied. The asset preparation path composes that basis conversion and node transforms with Director's scale. Hero files remain in their exported basis and the runtime applies the matching transform.

The shoulder camera starts from the player, aims along the sampled view, and tests candidate shoulder positions against the collision hash. It tries the alternate shoulder if the preferred camera is blocked. Where neither shoulder has clearance it moves toward eye height, and that camera's layers can hide its own actor while other previews still show the actor. Camera pose and player movement interpolate between received snapshots; angular interpolation follows the shortest yaw arc. The reconstructed camera has Director's own shoulder offset, height and collision policy.

Body facing uses sampled view yaw. Movement direction relative to facing chooses forward, back or lateral gait from the available original clips, with a speed-dependent playback rate and transitions. [Animation](../native/src/animation.rs) uses idle, forward, back, left, right and zipline slots. A missing directional variant falls back to a suitable available clip. McGinnis used the forward fallback for several directions in the audited assets. The raw `root_motion` orientation is preserved where needed. External locomotion comes from the pawn timeline, so root displacement and certain pelvis travel tracks are removed to prevent double motion. Death behavior and weapon pose are simplified.

Zipline detection compares observed positions and movement against authored routes, accounting for height and route alignment. That estimate selects the authored riding clip and aligns movement with the route. It derives riding from positions over time; an explicit network latch is not part of the preview frame.

## Hero skinning

Some source rigs exceed the 256-joint palette available to one mesh in the target renderer. Abrams' source rig had 499 joints. Preparation partitions triangles into compatible palettes, remaps their joint indices, and preserves each used joint's original bind transform and inverse-bind data. Weight preparation keeps up to four strongest normalized influences. Trimming a skin to the first 256 source joints breaks parts of the mesh.

Authored optional body, cosmetic and ability geometry is restricted to the default visible selection. Cloth joints authored for game simulation can stretch when played as ordinary bones. Preview preparation anchors affected cloth to the body while preserving its rest-space position. This stabilizes idle and motion clips without simulating the game cloth system. The prepared character meshes and embedded maps use original material data within the supported subset; expression morphs and many hero-specific animation states are still absent.

## Map paths

| Path | Rendering role |
| --- | --- |
| Detailed Midtown | Source-derived material textures, PBR material inputs, baked irradiance and separate decals. Used by Single view and available as a grid comparison. |
| Batched Midtown | Same prepared positions, triangle topology, base UVs, colors and baked lightmap UVs. Uses texture-array albedo and a less expensive preview shader. |
| Collision binary | CPU spatial hash for camera rays. The collision polygons are read for intersection tests. |

At the verified map revision the detailed stage had **5,851 batches**, **10,686,443 triangles**, **1,485 texture files**, and **3,689 lightmapped meshes**. The batched stage combined it into **1,898 mesh batches** and **13 materials** with the same triangle count. Base colors are sampled from two BC7 sRGB array pages with 256 and 169 layers. Final spatial cells are 12 × 24 × 12 in Director scene units. Opaque and masked geometry can batch by cell and compatible material. Transparent primitives keep separate draw ordering.

[The preview material](../native/src/preview_map.rs) consumes a custom `_DIRECTOR_SURFACE` vertex attribute with the array layer, alpha cutoff, lightmap participation and unlit flags. [The shader](../native/src/midtown_preview.wgsl) reads the original UVs, vertex color/tint and baked atlas, and uses lower-cost lighting and fog. Alpha test, blend, cull and depth bias choices keep foliage, transparent props and surface overlays from being grouped into incompatible passes. The atlas build uses the original exported textures instead of the four projected materials from the early collision renderer.

The detailed path includes a [local Bevy PBR patch](../native/vendor/bevy_pbr) that shares a GPU lightmap slot by image asset ID across mesh instances and reference-counts each slot. The UV rectangle and sampling settings stay per instance. Replacement and deduplicated loading matter when several thousand meshes sample one atlas. Layered Source materials, detail shaders, light probes and full dynamic map lighting remain approximations. The base-color and baked-lightmap export cannot reproduce every runtime layer.

## Control and frame scheduling

Full rate updates all twelve tiles each render frame. Balanced updates six per frame and Economy updates four, rotating through them. The UI displays camera refresh separately from UI FPS. A cached camera pool keeps entity and target setup stable during these rotations. Single view draws one detailed camera with the shared scene. The native CLI can use the original detailed map in the grid for comparison. The preview draw distance defaults to 45 scene units and can be overridden within the supported range.

The map, rigs and lightmap-dependent draw path are checked before capture and benchmark warm-up. Steady render time and asset-ready time are distinct from the timed benchmark sample. The UI's first painted frame can precede a useful grid.

## Combat cues

Health-loss and enemy-proximity rules highlight a tile. The default HP change threshold is 100; the operator can adjust it from the UI. Raw shot events produce short visual cues with source position and direction. Important ability events and ability-as-bullet messages can produce generic ability cues. These help identify action. Matching the complete effect, camera effect or skill animation remains the responsibility of the game client on the broadcast output.
