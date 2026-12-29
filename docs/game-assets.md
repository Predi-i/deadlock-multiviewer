# Game Assets

Deadlock Multiviewer loads most game data straight from your local Steam installation of Deadlock at runtime, with a smaller set of pre-extracted GLB assets kept under `native/assets/` for fast skinned hero and objective rendering.

## Loaded Directly From Local VPKs at Runtime

Resolved automatically via Steam Registry + `libraryfolders.vdf` (or `DEADLOCK_DIR` / `DEADLOCK_VPK`):

- **Midtown map** (`game/citadel/maps/dl_midtown.vpk` + `pak01_dir.vpk`): world geometry clusters, BC7/RGBA albedo arrays, BC6H lightmap, BC6H skybox, VVIS visibility, camera collision BVH, and zipline routes. Cached under `%LOCALAPPDATA%\DeadlockMultiviewer\cache\dl_midtown` and automatically rebuilt whenever `dl_midtown.vpk` changes (force rebuild with `DM_REBUILD_MAP=1`).
- **Hero portrait icons** (`scripts/heroes.vdata` + Panorama `.vtex_c` inside `pak01_dir.vpk`).
- **AnimGraph 2 skeletons, graphs & clips** (`.vnmskel_c`, `.vnmgraph_c`, `.vnmclip_c`).
- **Source 2 particle systems, textures & dynamic gameplay props** (`.vpcf_c`, `.vtex_c`, `.vmdl_c` across Citadel and Core VPKs).

## Pre-Extracted Assets (Required in `native/assets/` and Release `assets/`)

| Path | Contents | Generator |
| --- | --- | --- |
| `native/assets/fonts/` | Barlow Regular / SemiBold (SIL OFL 1.1) | Checked into repo |
| `native/assets/sounds/` | Synthesized broadcast `ping.wav` & `chime.wav` | Checked into repo |
| `native/assets/hero-names.json` | Hero ID → display name table | Checked into repo |
| `native/assets/heroes-lod/*.glb` | Simplified Grid hero meshes | `export-authored-heroes.ps1` + `prepare-authored-heroes.mjs` |
| `native/assets/hero-stances.json` | Fallback clip metadata & action bone masks | `prepare-authored-heroes.mjs` |
| `native/assets/combat/world-models/` | Troopers, Guardians, Walkers, Patrons, Mid Boss, breakables | `export-world-models.ps1` + `prepare-world-model.mjs` |
| `native/assets/combat/pickups/` | Soul Urn, Rejuvenator, Powerups, Tomes, Rift assets | `export-pickup-assets.mjs` |
| `native/assets/combat/{tracer,muzzle}.png` | Bullet tracer and muzzle flash textures | `export-director-combat.ps1` |
| `native/assets/demo/` | Local rehearsal recording (`player-poses.ndjson`, optional `broadcast.bin`, `shots.ndjson`, `combat.ndjson`) | Local capture |

If a newly released Deadlock hero has no GLB yet, Multiviewer still decodes its portrait icon and renders a team-colored silhouette capsule without blocking startup.

## Refreshing Pre-Extracted Assets After a Major Deadlock Patch

Asset preparation requires [Source 2 Viewer CLI](https://s2v.app/) (`Source2Viewer-CLI.exe`), Node.js 20+, and PowerShell 7 (`pwsh`).

```powershell
$viewer  = "<path-to>\Source2Viewer-CLI.exe"
$archive = "<steam>\steamapps\common\Deadlock\game\citadel\pak01_dir.vpk"
$work    = "<temp-work-dir>"
$deps    = "<dir-with-gltf-transform-node_modules>"

# 1. Export and prepare hero GLBs + Grid LODs + stances
pwsh tools/export-authored-heroes.ps1 -Viewer $viewer -GameArchive $archive -WorkDirectory $work -ModelList <heroes_models.json>
node tools/prepare-authored-heroes.mjs "$work/hero-exports" native/assets/heroes $deps "$work/groups" --lod native/assets/heroes-lod --stances native/assets/hero-stances.json

# 2. Export world models (troopers, objectives, Mid Boss, breakables)
pwsh tools/export-world-models.ps1 -Viewer $viewer -GameArchive $archive -WorkDirectory $work -Dependencies $deps

# 3. Export pickups and combat tracer/muzzle textures
node tools/export-pickup-assets.mjs --viewer $viewer --archive $archive --work $work --deps $deps
pwsh tools/export-director-combat.ps1 -Viewer $viewer -GameArchive $archive -WorkDirectory $work
```

`native/package.ps1` automatically strips full-resolution world-model and pickup duplicates, shipping only the `-grid.glb` and `grid-*.png` variants needed for the 12-camera Grid (keeping full models only for the two Patrons).
