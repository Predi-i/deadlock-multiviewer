# Game asset extraction

Use assets from an installed copy of Deadlock. The extraction and preparation tools read the archives and write to a work directory and Multiviewer's asset tree. A complete stage uses the Midtown map archive `maps/dl_midtown.vpk` and the main `pak01_dir.vpk` alongside its archive shards under `game/citadel`.

## Export authored Midtown

Use Source 2 Viewer CLI from commit `3c6de04c077234a69cd5ed9067ded5c099c33b43` with [the lightmap metadata patch](../tools/source2-viewer-lightmap.patch) for the documented map export. It annotates each primitive with the correct glTF lightmap UV channel. This matters because the source UV lands on different channels across material layouts. The observed dump had 15,517 tagged primitives, split into 6,157 using UV1 and 9,360 using UV2. The patched exporter was built with .NET 11.

Set `$mapViewer`, `$midtownArchive`, `$texconv`, `$ffmpeg` and `$work` to your own tool and input paths. Use a fresh work directory with sufficient free disk space. Run these commands from the repository root in PowerShell 7.

```powershell
New-Item -ItemType Multiviewery -Force $work | Out-Null
npm install --prefix "$work/node-deps" sharp meshoptimizer gl-matrix
& $mapViewer -i $midtownArchive -f maps/dl_midtown.vmap_c -o "$work/vrf-map/midtown.gltf" --gltf_export_format gltf --gltf_textures_adapt
node tools/prepare-authored-midtown.mjs "$work/vrf-map/midtown.gltf" "$work/midtown" "$work/node-deps"
node tools/compress-midtown-textures.mjs "$work/midtown/midtown.gltf" native/assets/midtown $texconv
& $mapViewer -i $midtownArchive -f maps/dl_midtown/lightmaps/directional_irradiance_sh2_dc.vtex_c -d -o "$work/irradiance"
node tools/prepare-director-lightmap.mjs "$work/irradiance/maps/dl_midtown/lightmaps/directional_irradiance_sh2_dc.exr" native/assets/midtown $ffmpeg $texconv
node tools/prepare-authored-midtown.mjs "$work/vrf-map/midtown.gltf" "$work/grid" "$work/node-deps" --tactical
node tools/compress-midtown-textures.mjs "$work/grid/midtown.gltf" "$work/grid-dds" $texconv
node tools/prepare-director-preview-map.mjs "$work/grid-dds/midtown.gltf" "$work/grid/textures" native/assets/preview $texconv
```

[Map preparation](../tools/prepare-authored-midtown.mjs) converts VRF coordinates and node transforms into the scene reference frame, including inverse-transpose normal transforms and the winding/tangent sign for reflected instances. It reconstructs invalid vertex normals from adjacent faces before simplification. It preserves texture sampling inputs and tints, batches compatible geometry, and tracks lightmapped primitives individually. The detailed output retains normal maps where exported, base-color factors, alpha and compatible secondary textures.

[Texture conversion](../tools/compress-midtown-textures.mjs) produces mipmapped BC7 DDS maps, using sRGB for color and linear format for data maps. [Lightmap preparation](../tools/prepare-director-lightmap.mjs) reads the constant term of the authored directional irradiance, downsamples to 4096², scales the HDR values for Bevy's lighting units and encodes a BC6H atlas. The other spherical-harmonic terms and the full Source 2 baked shading response are outside this pipeline. A primitive with an occupied UV1 can also require the unlightmapped path when the coordinates cannot be remapped without replacing a secondary texture's UVs.

[Preview map preparation](../tools/prepare-director-preview-map.mjs) consumes the tactical glTF and the intermediate PNGs. It produces `preview.gltf`, `preview.bin` and its DDS texture arrays. Keep those arrays alongside the glTF. The detailed stage files are `midtown.gltf`, `midtown.bin`, `textures/` and `lightmap.dds`. See [Rendering](rendering.md) for what differs between them.

## Export authored heroes

Use the compatible Source 2 Viewer CLI and the local main game archive. The successful hero export used Source 2 Viewer 21.2. The map viewer can also be supplied if it supports the same CLI flags and model version.

```powershell
./tools/export-authored-heroes.ps1 -Viewer $heroViewer -GameArchive $gameArchive -WorkDirectory $work -AllAnimations
node tools/prepare-authored-heroes.mjs "$work/hero-exports" native/assets/heroes "$work/node-deps" "$work/groups" --lod native/assets/heroes-lod --stances native/assets/hero-stances.json
```

[The export script](../tools/export-authored-heroes.ps1) matches the [hero ID and model path list](../web/data/heroes_models.json) to model resources present in the archive and skips the generic test model. `-AllAnimations` includes the authored ability phases, directional movement and weapon poses used by the viewer. The `DATA` and `MDAT` dumps supply mesh groups and model attachment transforms.

[Hero preparation](../tools/prepare-authored-heroes.mjs) reads the authored default mesh group using a 64-bit mask, keeps the intended visible geometry and separates geometry into skin palettes within the GPU joint limit. It normalizes the strongest four influences as needed, retains compatible bind pose and animation tracks, and embeds resized original textures. Both model variants include the `idol`, `carry` and `ability_apply` attachments under the authored bones. Output is `<hero-id>.glb`. Optional additional arguments after the group directory select individual hero IDs for targeted iteration. The verified build had **50 hero GLBs** in each variant. Re-export changed hero IDs after game updates and run `node --test tools/hero-animation-assets.test.mjs tools/hero-dash-assets.test.mjs`.

## Combat textures and names

The combat export copies the original default tracer, muzzle and Life Drain rope textures, plus the Essence Bomb ground-effect textures, to `native/assets/combat`. It builds the ability label lookup from the supplied English localization files.

```powershell
./tools/export-director-combat.ps1 -Viewer $heroViewer -GameArchive $gameArchive -Localization $localization -WorkMultiviewery $work
```

## Export projectile appearances

Audit replay files and SourceTV fragments together. The audit discovers projectile serializer names from each recording and counts the observed model and particle-definition handles. Supply the installed game archive and any supplemental archives containing the referenced assets.

```powershell
cargo run --release --locked --manifest-path extractor/Cargo.toml -- audit-projectiles "$work/projectiles.json" native/assets/demo/broadcast.bin $replay
node tools/export-projectile-models.mjs $heroViewer $mapExtractor "$work/projectiles.json" native/assets/combat/projectiles "$work/projectile-export" $gameArchive $midtownArchive $coreArchive
```

The exporter writes self-contained GLBs for direct model handles and for model renderers reached through particle definitions. When a particle supplies a sprite body, the exporter stages the authored texture and its basic radius and tint. The generated catalog maps particle IDs to these appearances and the output reports unresolved IDs. Use matching game and capture builds to minimize absent assets. Model particles use their bind pose and base material. Trail simulation, model material overrides and multi-layer sprite playback are outside this appearance pass.

## Export world actors

The world model list covers the resource IDs found in the initial Midtown capture and includes known Guardian, Mid Boss and endgame Watcher assets. The exporter reads the local main game archive and stages each GLB with its texture dependencies under `combat/world-models`. Normal package staging includes this directory.

```powershell
./tools/export-world-models.ps1 -Viewer $heroViewer -GameArchive $gameArchive -WorkDirectory "$work/world-models" -NodeDependencies "$work/node-deps"
cargo run --release --locked --manifest-path extractor/Cargo.toml -- audit-world native/assets/demo/broadcast.bin "$work/world-audit.json"
```

The audit reports observed resources, subclasses, instance scales and available sequence fields per network class. Resolve new resource IDs against the archive directory before adding paths to [the model list](../tools/world-models.json). Keep clip names and authored bind transforms intact. Record missing or unsupported appearances separately from exported ones.

The preparation step uses the authored default mesh groups when the export matches the model metadata. It normalizes the four strongest skin influences and preserves the same node transforms, skin palette and clips in both render variants. The Grid variant simplifies indexed geometry, packs only referenced vertices and caps textures at 512 pixels per axis. The Focus variant keeps detailed geometry and caps textures at 1024 pixels per axis. Both use the same observed instance scale. Existing prepared Grid GLBs can be compacted with `node tools/compact-grid-model.mjs <input.glb> <output.glb>`. Keep the texture files next to the result.

## Export ziplines and camera collision

These tools use the archives read by `map-extractor`. Its current [main function](../map-extractor/src/main.rs) contains machine-specific archive defaults. Adjust `map_vpk_path` and `pak_vpk_path` to the local game archives before building the extractor on another machine and pass explicit output paths as below.

```powershell
cargo run --release --locked --manifest-path map-extractor/Cargo.toml -- export-director-ziplines native/assets/ziplines.json
cargo run --release --locked --manifest-path map-extractor/Cargo.toml -- export-phys "$work/midtown-camera-source.glb"
node tools/prepare-director-map.mjs "$work/midtown-camera-source.glb" "$work/midtown-camera-scratch.glb" 1024 "" native/assets/camera-collision.bin
```

The zipline export scans entity lumps for `citadel_zipline_path`. For each curve it reads origin, yaw, lane, tint and control points, evaluates cubic segments, and writes sampled route points in Source coordinates. The tested Midtown bundle has three routes.

The legacy physics export provides the single-primitive Source-space input for the collision writer. [The writer](../tools/prepare-director-map.mjs) stores the four-byte magic `DLC1`, a little-endian 32-bit triangle count and nine signed little-endian 16-bit coordinates per triangle. The intermediate physics GLB and the scratch GLB are local build outputs. Multiviewer uses only the collision binary for camera placement and draws the authored visual map from the separate map pipeline.

[Midtown's underground bounds](../shared/midtown-underground.json) use Source coordinates in inches. The tactical export keeps the Mid Boss arena, the two central small tunnels and the lower Doorman hotel route inside these bounds. It uses lower simplification error for the retained underground surfaces. The physics export extends its depth crop locally for the hotel. After preparing both assets, run the map and collision check against the same candidate asset tree.

```powershell
node tools/check-midtown-underground.mjs native/assets/preview/preview.gltf native/assets/camera-collision.bin
```

## Historical tools

- `map-extractor -- export` writes simplified worldnode geometry with averaged material colors. The browser prototype can use this GLB. The production preview uses the authored stage.
- `map-extractor -- export-director-surfaces` and the optional surface-directory input to `prepare-director-map.mjs` belong to an older projected-material preview.
- `export-director-heroes`, `export-heroes`, `normalize-hero-skins.mjs` and `prepare-director-skins.mjs` were earlier geometry and skin-preparation paths. The current authored export has its own mesh group and animation preparation.
- See [the build guide](build-and-release.md#historical-browser-prototype) for the browser entry point.
