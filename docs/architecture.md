# Architecture and match flow

Deadlock Multiviewer reads the public SourceTV broadcast for a match ID. The Windows application uses Bevy and wgpu to render twelve hero cameras from a shared Midtown scene.

```mermaid
flowchart LR
    Search["Match ID search"] --> GC["Steam Game Coordinator"]
    GC --> Feed["Valve SourceTV broadcast reader"]
    Replay["Diagnostic replay"] --> Timeline["Match timeline"]
    Feed --> Timeline
    Timeline --> Scene["Shared Bevy scene"]
    Assets["Midtown and hero assets"] --> Scene
    Scene --> Cameras["Twelve camera previews"]
```

| Path | Role |
| --- | --- |
| [ingest/](../native/src/ingest/mod.rs) | Relay discovery, SourceTV entities and events and diagnostic replay |
| [match_state/](../native/src/match_state/mod.rs) | Shared frame types, match clock, interpolation, roster projection and queued effects |
| [director/](../native/src/director/mod.rs) | Match lookup, reader lifecycle and session state |
| [scene/](../native/src/scene/mod.rs) | World setup, Midtown assets, hero appearances, objectives and combat effect pools |
| [animation/](../native/src/animation/mod.rs) | Hero clip selection, directional movement, rig binding, aim and zipline attachment |
| [cameras.rs](../native/src/cameras.rs) and [operator/](../native/src/operator/mod.rs) | Camera targets and cadence, match search, layout and hero captions |
| [app/](../native/src/app/mod.rs), [content.rs](../native/src/content.rs) and [diagnostics.rs](../native/src/diagnostics.rs) | Application setup, hero names, screenshots and measurements |
| native/src/preview_map.rs and native/src/midtown_preview.wgsl | Batched Midtown preview material |
| native/src/camera_clip.rs and native/src/ziplines.rs | Camera collision and authored zipline routes |
| tools/ | Public match capture and game asset preparation |
| extractor/, map-extractor/ and web/ | Replay inspection, map and collision extraction, and the historical browser prototype |

## Live lookup and playback

Submitting a match ID uses the corresponding Watch address from Deadlock's console log when available. Otherwise the application requests the SourceTV URL over a short-lived Steam Game Coordinator session. The Windows application locates the installed Steam runtime and reads the client version from the local Deadlock installation. A pasted broadcast URL starts at the SourceTV relay. All paths use the same local decoder. The reader runs on a separate thread with a bounded message channel. When the viewer opens another match, the previous reader is cancelled and its roster and timeline are cleared.

The session accepts increasing demo ticks and ignores duplicate and out-of-order frames. At 64 ticks/s the timeline targets 3.5 seconds of buffered frames and recovers when the backlog exceeds 6.8 seconds. The inbound buffer is bounded to roughly 20 seconds of ticks. Each display update applies the current match state to the scene and camera rigs. Slots 1–6 belong to Hidden King and slots 7–12 belong to Archmother.

The game writes the Watch address when its client opens the stream with console logging enabled. With `--follow-watch`, Multiviewer monitors the latest portion of the log and opens each newly logged Watch connection. The app reads the log without changing the game and rejoins an already resolved relay without a new Game Coordinator request.

The diagnostic replay path plays normalized records locally. Playback waits for map readiness and loops when it reaches the end. Use `--replay-file` to select a capture for reproducible checks. A benchmark without a live source uses the packaged recording by default.
