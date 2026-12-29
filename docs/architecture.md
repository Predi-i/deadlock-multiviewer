# Architecture

Deadlock Multiviewer is a single Windows Rust/Bevy executable paired with a small Panorama HUD script (`Deadlock-Mod`) inside Deadlock.

```mermaid
flowchart LR
    Watch["Deadlock Watch / Match ID"] --> STV["Valve SourceTV (+19–25s)"]
    STV --> Dec["Single Rust Source 2 Decoder"]
    Dec --> TL["45s Timeline Buffer"]
    Dec --> Radar["4 Hz Interest Radar"]
    TL --> Scene["Shared 3D Midtown Scene\n(12 GPU Atlas Cameras)"]
    Radar --> UI["Spotlight UI + Hotkeys + Audio"]
    UI <--> Bridge["WebSocket Bridge (127.0.0.1:47821)\n<-> Deadlock-Mod Panorama"]
```

## Module Layout

| Path | Role |
| --- | --- |
| [native/src/ingest/](../native/src/ingest/mod.rs) | SourceTV HTTP streaming with pause/reconnect handling (`live.rs`), `console.log` auto-follow (`watch_log.rs`), Steam GC fallback (`steam.rs`), Source 2 entity/event/particle decoding (`source2/`) |
| [native/src/match_state/](../native/src/match_state/mod.rs) | Frame snapshots, 45s ring buffer, client-clock pacing & fallback recovery (`timeline.rs`), interpolation, projectiles, pickups, world props |
| [native/src/director/](../native/src/director/mod.rs) | Active session state, feed worker lifecycle, demo-stream playback |
| [native/src/dlns/](../native/src/dlns/mod.rs) | 3D BVH visibility (`geometry.rs`), 4 Hz observation ring (`live.rs`, `ingest.rs`), causal episode clustering & scoring (`radar.rs`) |
| [native/src/map_vpk/](../native/src/map_vpk/mod.rs) | Direct Midtown VPK loader & disk cache (`world.rs`, `materials.rs`, `vis.rs`, `physics.rs`, `ziplines.rs`) |
| [native/src/grid_atlas.rs](../native/src/grid_atlas.rs) & [preview_clusters.rs](../native/src/preview_clusters.rs) | 12-camera GPU atlas render node, PVS/Hi-Z culling, BC6H skybox, 2K HDR lightmap, bloom, FXAA, dead-hero monochrome grading |
| [native/src/scene/](../native/src/scene/mod.rs) | Shared 3D actors, objectives, breakables, pickups, ziplines, VPK model cache, warmup |
| [native/src/animation/](../native/src/animation/mod.rs) | Native AnimGraph 2 v3 pose evaluator (`ag2/`) and GLB clip fallback |
| [native/src/particles/](../native/src/particles/mod.rs) | Runtime `.vpcf_c` compiler, CPU simulator, and GPU sprite/ribbon/cable/model/light renderer |
| [native/src/operator/](../native/src/operator/mod.rs) | Broadcast UI layout, HUD, Settings modal, global hotkeys, alert audio, auto-watch, optional LAN Phone Mirror |
| [native/src/bridge.rs](../native/src/bridge.rs) & [Deadlock-Mod/](../Deadlock-Mod/panorama/scripts/multiviewer_bridge.js) | Local WebSocket bridge (`127.0.0.1:47821`) syncing active POV, Freecam, match clock, and `spec_target` switches |
| [third_party/](../third_party/) | Vendored `haste`, `source2-model`, and `vpk-parser` crates |

## Live Sync & Recovery

1. **Match discovery**: When Deadlock runs with `-condebug`, `watch_log.rs` reads the tail of `game/citadel/console.log` (up to 4 MiB, gated by file metadata) and attaches to the active SourceTV relay without touching Steam GC. Manual Match IDs check `console.log` first and fall back to a short-lived `--steam-lookup` worker.
2. **SourceTV resilience**: `ingest/live.rs` retries transient HTTP errors and re-queries `/sync` across tournament pauses (up to 5 minutes) instead of blanking the grid after 15 seconds of 404 delta responses. Switching matches cancels in-flight requests within 100 ms.
3. **Timeline pacing**: When the Panorama bridge reports Deadlock's HUD clock, `Timeline` locks presentation to the client's current second (keeping the ~20s SourceTV lead available for Interest Radar). If the bridge disconnects for >8 seconds, presentation falls back smoothly to autonomous SourceTV pacing (~3.5s behind relay head) instead of freezing.
4. **Camera switching**: Clicking a tile or hitting `Jump to Alert` sends `spec_target <pawn_index>` using the current client-time `pawn_index` from `timeline.shown`. `bridge.rs` runs WebSocket ping/read timeouts to reap stale sockets after client restarts and validates `Origin` headers on `/ws`.
