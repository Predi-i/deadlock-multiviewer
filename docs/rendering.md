# Rendering Pipeline

All 12 third-person player cameras render in a single custom Bevy render-graph pass (`native/src/grid_atlas.rs`) into one `4×3` GPU texture atlas instead of 12 separate Bevy 3D views.

## Midtown Map & Visibility

- **Direct VPK loading (`native/src/map_vpk/`)**: Extracts geometry, textures, lightmaps, skybox, PVS, camera collision triangles, and zipline splines straight from `dl_midtown.vpk` + `pak01_dir.vpk` and caches them under `%LOCALAPPDATA%\DeadlockMultiviewer\cache\dl_midtown`.
- **Two-level culling (`preview_clusters.rs`, `grid_atlas.rs`, `grid_hiz.wgsl`)**: Static world geometry is grouped into spatial macro-blocks and clusters with baked Source 2 VVIS bitmasks and normal cones, followed by per-slot frustum tests, normal-cone rejection, and GPU Hi-Z occlusion culling (`multi_draw_indexed_indirect_count` where supported, CPU draw loop fallback otherwise).
- **Lighting & atmosphere**: Uses Midtown's directional SH2 BC6H lightmap (downsampled to 2K `Rg11b10Ufloat`, with automatic `Rgba16Float` fallback on GPUs lacking `RG11B10UFLOAT_RENDERABLE`), Midtown's BC6H `env_sky` cubemap for sky/fog, and dynamic local particle point lights.

## Heroes, Animation & Particles

- **AnimGraph 2 (`native/src/animation/ag2/`)**: Decodes Deadlock's version 3 serialized pose recipes (`m_SerializePoseRecipeAG2Slots` / `Dynamic`) each tick and evaluates `.vnmgraph_c`, `.vnmskel_c`, and `.vnmclip_c` directly from `pak01_dir.vpk` (including `TwoBoneIK`, `FollowBone`, hierarchical bone masks, and 64 Hz interpolation). Falls back to authored GLB clips when recipes are absent or on death.
- **Native Source 2 particles (`native/src/particles/`)**: Compiles `.vpcf_c` systems and `.vtex_c` textures directly from mounted Citadel/Core VPKs, simulates sprites, trails, ropes/cables, model renderers, and particle lights on the CPU, and batches them into the 12-camera atlas pass.
- **Dead hero grading (`grid_atlas.wgsl`)**: A 12-bit `dead_mask` drives high-contrast cool-slate desaturation and radial vignette in the tonemap composite shader so dead tiles recede visually while respawn countdowns remain crisp.

## Quality Presets & Budget

| Preset | Cameras / frame (6v6) | Cameras / frame (3v3) | Max tile size | Bloom / FXAA | Draw distance |
| --- | ---: | ---: | --- | --- | ---: |
| **Full** *(default)* | 12 | 6 | `640 × 400` | Bloom + FXAA | `95 m` |
| **Balanced** | 6 | 6 | `384 × 240` | Off | `72 m` |
| **Low** | 4 | 4 | `256 × 160` | Off | `56 m` |

Tile resolution, HDR bloom, draw distance, and FPS cap (default **60 FPS** to preserve GPU headroom for Deadlock + OBS) can be overridden individually in **Settings → Graphics**.
