<div align="center">

# Deadlock Multiviewer

Live 12-camera 3D spectator grid with switch alerts for Deadlock observers.

<img src="docs/screenshots/grid-overview.png" alt="Deadlock Multiviewer" width="100%">

</div>

## Overview

Valve's SourceTV relay runs **19–25 seconds ahead** of the in-game spectator client. Deadlock Multiviewer renders all **12 player cameras** on a shared 3D map from that feed and highlights off-camera fights worth cutting to before they happen on broadcast.

- **12 live cameras at once** — Hidden King on the left, Archmother on the right. Dead players dim to monochrome with respawn timers.
- **Advance switch alerts** — Flags off-camera kills, 1v1s, teamfights, Urn, Patron, and optional Mid Boss fights (~3s warning on average) while staying quiet during active fights on your current camera.
- **Direct camera control** — Click any tile or press a global hotkey (keyboard or side mouse buttons, works over fullscreen Deadlock) to switch the in-game spectator camera via `Deadlock-Mod`.
- **Made to run alongside Deadlock + OBS** — Capped at 60 FPS by default, with `Full / Balanced / Low` presets in Settings.

## Quick Start

1. Download **`Deadlock-Multiviewer-Setup.exe`** *(or the portable `.zip`)* from **Releases**. *(Unsigned Windows build: if SmartScreen prompts, click **More info → Run anyway**.)*
2. Make sure Steam is running with Deadlock installed, and add `-condebug` to Deadlock's launch options.
3. Launch **Deadlock Multiviewer** (first launch builds the Midtown map cache automatically, ~1–2 min).
4. Click **Setup Bridge** in the top bar (or **Settings → General → Install**) to install `Deadlock-Mod`, then restart Deadlock.
5. Open a live match in Deadlock **Watch** — it attaches automatically, or paste a Match ID / SourceTV URL in the top bar and press `Enter`.

## Controls

<div align="center">
  <img src="docs/screenshots/settings-dialog.png" alt="Settings dialog" width="90%">
</div>

<br>

| Action | Control |
| :--- | :--- |
| Switch camera | **Left-click** a tile *(or double-click; keeps focus on Borderless Deadlock)* |
| Dismiss alert (15s) | **Right-click** a tile |
| Deadlock Mod, click mode & Always on Top | **`Settings → General`** |
| Global hotkeys | **`Settings → Hotkeys`** *(unbound by default)* |
| Alert mode & sound | **`Settings → Alerts`** |
| Quality & FPS cap | **`Settings → Graphics`** |
| Offline `.dem` replay & FPS counter | **`Settings → Dev`** |

<details>
<summary><strong>Building from source</strong></summary>

Requires Windows x64, Rust (MSVC), and `protoc` on `PATH`. Local dependencies (`haste`, `source2-model`, `vpk-parser`) are bundled under `third_party/`.

```powershell
cargo test --locked --manifest-path native/Cargo.toml --bins
cargo build --release --locked --manifest-path native/Cargo.toml
./native/package.ps1 -NoBuild
```

See [docs/build-and-release.md](docs/build-and-release.md) for asset extraction and packaging details.

</details>

## Docs & Credits

- [Operator Guide](native/operator-guide.md) · [Interest Radar](docs/interest-radar.md) · [Architecture](docs/architecture.md) · [Rendering](docs/rendering.md) · [Build & Release](docs/build-and-release.md)

<sub>GPL-3.0 · Built with <a href="https://bevyengine.org">Bevy</a>, <a href="https://github.com/blukai/haste">haste</a> (BSD-3-Clause), <code>source2-model</code> &amp; <code>vpk-parser</code> from <a href="https://github.com/deadlock-mod-manager/deadlock-mod-manager">Deadlock Mod Manager</a> (GPL-3.0), and <a href="https://github.com/ValveResourceFormat/ValveResourceFormat">ValveResourceFormat</a> (MIT).</sub>
