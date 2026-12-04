# Architecture and operator flow

Director is the operator's preview. The official game client on the same Windows computer supplies the program video. This keeps the broadcast on the game's normal spectator picture, with its native assets, effects, animation, HUD and camera behavior. The preview uses a separate, low-cost reconstruction driven by match data. It can show several fights before the operator chooses which player to put on air.

```mermaid
flowchart LR
    Relay["Public SourceTV relay"] --> Feed["Director match reader"]
    API["Deadlock API discovery and compatibility feed"] --> Feed
    Replay["Recorded player poses and events"] --> View["Director scene and preview grid"]
    Feed --> View
    Assets["Locally prepared Midtown and hero assets"] --> View
    View --> Operator["Operator selects a player"]
    Operator --> Cut["Windows spectator shortcut"]
    Cut --> Game["Deadlock spectator client"]
    Game --> OBS["OBS game capture"]
```

| Path | Role |
| --- | --- |
| `native/src/feed.rs` | Finds the relay, parses SourceTV state, falls back to hosted entity queries and reads the native rehearsal format |
| `native/src/main.rs` | Owns source selection, timeline, roster, arm/disarm state, CLI configuration and measurement |
| `native/src/view.rs` | Renders the console, manages previews and camera targets, and displays alerts and effects |
| `native/src/animation.rs` | Loads hero rigs, drives motion from player state, selects authored clips and handles death transitions |
| `native/src/preview_map.rs` and `native/src/midtown_preview.wgsl` | Render the batched Midtown preview material |
| `native/src/camera_clip.rs` and `native/src/ziplines.rs` | Keep cameras clear of collision geometry and evaluate authored zipline routes |
| `native/src/hotkeys.rs` and `native/spectator.cfg` | Send Windows keyboard input and define the spectator bindings |
| `tools/` | Captures public match data and prepares game assets from the local installation |
| `extractor/`, `map-extractor/` and `web/` | Replay inspection, map and collision extraction, and the historical browser prototype |

## Live and rehearsal clocks

Live runs on a separate reader thread with a bounded message channel to the UI. The UI applies increasing demo ticks and ignores duplicate or out-of-order frames. SourceTV uses 64 ticks/s in the observed stream. At startup the display targets about two seconds behind its newest received tick where enough data is buffered. When the backlog exceeds six seconds it recovers to about two seconds behind. Old inbound frames are bounded to a roughly 20-second tick window. This buffering is separate from the relay's delay, the official client's spectating delay and any OBS stream delay.

Rehearsal replays normalized records locally. Playback waits for map readiness and loops when it reaches the end. `--replay-file` selects a different capture or a shortened clip for a repeatable comparison.

## Selecting and cutting a camera

Director orders players by lobby slot 1–12, split into Amber and Sapphire. The operator selects a player by clicking its tile or using a preview shortcut. A separate action sends the cut. In the game the configured bindings call `citadel_spectate_topbar_player <slot>`; the key sequence for slots 1–12 is F1–F5, Home, F8–F12 and Insert.

The operator tests the actual observer top bar, then arms cuts. The app requires a fresh live signal, a complete valid roster, the connected match ID in the input, unpaused playback and a closed match edit. It disarms on a roster change, lost or ended feed, or a pause. The Windows action brings the game to the foreground and sends the bound key. The OBS monitor is the confirmation of the resulting shot. Game client match selection and the cut result are verified by the operator.

The preview's lead can help the operator anticipate events. A cut targets whichever player the game client is ready to show at that moment. Quantify the lead on the target network before using it as part of a broadcast workflow. See [the timing procedure](telemetry.md#measure-preview-lead).
