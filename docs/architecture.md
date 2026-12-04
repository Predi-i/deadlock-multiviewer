# Architecture and operator flow

Director is the operator's preview. The official game client on the same Windows computer supplies the program video. This keeps the broadcast on the game's normal spectator picture, with its native assets, effects, animation, HUD and camera behavior. The preview uses a separate, low-cost reconstruction driven by match data. It can show several fights before the operator chooses which player to put on air.

```mermaid
flowchart LR
    Relay["Public SourceTV relay"] --> Feed["Director match reader"]
    API["Deadlock API discovery and compatibility feed"] --> Feed
    Replay["Recorded player poses and events"] --> Feed
    Feed --> Timeline["Match timeline"]
    Timeline --> Scene["Shared Bevy scene"]
    Assets["Locally prepared Midtown and hero assets"] --> Scene
    Scene --> Cameras["Camera previews"]
    Cameras --> Operator["Operator selects a player"]
    Operator --> Cut["Windows spectator shortcut"]
    Cut --> Game["Deadlock spectator client"]
    Game --> OBS["OBS game capture"]
```

| Path | Role |
| --- | --- |
| [`ingest/`](../native/src/ingest/mod.rs) | Relay discovery, SourceTV entities and events, hosted compatibility and rehearsal sources |
| [`match_state/`](../native/src/match_state/mod.rs) | Shared frame types, match clock, interpolation, roster projection and queued effects |
| [`director/`](../native/src/director/mod.rs) | Feed connection, operator session and safeguards for game camera cuts |
| [`scene/`](../native/src/scene/mod.rs) | World setup, Midtown assets, hero appearances, objectives and combat effect pools |
| [`animation/`](../native/src/animation/mod.rs) | Hero clip selection, directional movement, rig binding, aim and zipline attachment |
| [`cameras.rs`](../native/src/cameras.rs) and [`operator/`](../native/src/operator/mod.rs) | Camera targets and cadence, UI layout, input and HUD |
| [`app/`](../native/src/app/mod.rs), [`content.rs`](../native/src/content.rs) and [`diagnostics.rs`](../native/src/diagnostics.rs) | CLI and application setup, asset labels, screenshots and measurements |
| `native/src/preview_map.rs` and `native/src/midtown_preview.wgsl` | Render the batched Midtown preview material |
| `native/src/camera_clip.rs` and `native/src/ziplines.rs` | Keep cameras clear of collision geometry and evaluate authored zipline routes |
| `native/src/hotkeys.rs` and `native/spectator.cfg` | Send Windows keyboard input and define the spectator bindings |
| `tools/` | Captures public match data and prepares game assets from the local installation |
| `extractor/`, `map-extractor/` and `web/` | Replay inspection, map and collision extraction, and the historical browser prototype |

## Live and rehearsal clocks

Live runs on a separate reader thread with a bounded message channel to Director. The session accepts increasing demo ticks and ignores duplicate or out-of-order frames. The timeline advances independently of UI and rendering. At 64 ticks/s it targets 3.5 seconds of buffered frames and recovers when the backlog exceeds 6.8 seconds. Old inbound frames are bounded to a roughly 20-second tick window. This buffer is separate from the relay delay, the official client's spectating delay and any OBS stream delay.

Rehearsal replays normalized records locally. Playback waits for map readiness and loops when it reaches the end. `--replay-file` selects a different capture or a shortened clip for a repeatable comparison.

Each display update advances the timeline, applies operator input, and updates the scene in order. Actors update before hero animation and camera framing. The UI consumes the same scene state. Roster safeguards run for every applied match frame, including intermediate ticks between two rendered frames.

## Selecting and cutting a camera

Director orders players by lobby slot 1–12, split into Amber and Sapphire. The operator selects a player by clicking its tile or using a preview shortcut. A separate action sends the cut. In the game the configured bindings call `citadel_spectate_topbar_player <slot>`; the key sequence for slots 1–12 is F1–F5, Home, F8–F12 and Insert.

The operator tests the actual observer top bar, then arms cuts. The app requires a fresh live signal, a complete valid roster, the connected match ID in the input, unpaused playback and a closed match edit. It disarms on a roster change, lost or ended feed, or a pause. The Windows action brings the game to the foreground and sends the bound key. The OBS monitor is the confirmation of the resulting shot. Game client match selection and the cut result are verified by the operator.

The preview's lead can help the operator anticipate events. A cut targets whichever player the game client is ready to show at that moment. Quantify the lead on the target network before using it as part of a broadcast workflow. See [the timing procedure](telemetry.md#measure-preview-lead).
