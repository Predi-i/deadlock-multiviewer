<div align="center">

# Deadlock Multiviewer

**Live 12-camera 3D broadcast co-pilot that turns Valve SourceTV's 19–25s lead into calm, accurate switch alerts for a single Deadlock observer.**

[![Rust](https://img.shields.io/badge/Rust-2024-000000?style=flat-square&logo=rust&logoColor=white)](native/Cargo.toml)
[![Bevy](https://img.shields.io/badge/Bevy-0.18_Vulkan-232326?style=flat-square&logo=bevy&logoColor=white)](native/Cargo.toml)
[![Platform](https://img.shields.io/badge/Windows-x64-0078D6?style=flat-square&logo=windows&logoColor=white)](docs/build-and-release.md)
[![License: GPL v3](https://img.shields.io/badge/License-GPLv3-3B82F6?style=flat-square)](LICENSE)
[![Tested on DLNS](https://img.shields.io/badge/18_DLNS_Matches-99%25_Real_Fights-D4870C?style=flat-square)](#tested-on-real-tournaments)

[Overview](#overview) · [Features](#features) · [Tournament Results](#tested-on-real-tournaments) · [Controls](#settings--controls) · [Quick Start](#quick-start) · [Build](#building-from-source)

<br>

<img src="docs/screenshots/grid-overview.png" alt="Deadlock Multiviewer — 12 live 3D player cameras on Midtown" width="100%">

</div>

---

## Overview

In live Deadlock tournaments, one observer handles the entire broadcast camera. Major teamfights are easy to track, but sudden off-camera action like solo 1v1 duels, cross-map ganks often ends before anyone spots it on the minimap.

Valve's SourceTV relay runs **19–25 seconds ahead** of the in-game spectator client. Deadlock Multiviewer decodes that stream once in native Rust, renders all **12 third-person player cameras** simultaneously on a shared 3D Midtown scene, and highlights only the off-camera fights worth cutting to—without interrupting you mid-fight.

---

## Features

- **All 12 player cameras live at once** — Hidden King on the left, Archmother on the right, rendered in real time on a shared 3D Midtown map with animated heroes, hero portrait icons, ziplines, objectives, and combat effects. Dead heroes turn dark monochrome with live respawn timers so active players stand out immediately.
- **20-second lookahead switch alerts** — Uses SourceTV's built-in delay to spot upcoming kills, 1v1 duels, ganks, parries, teamfights, Mid Boss / Rejuvenator contests, Patron pushes, and Urn fights before they happen on the broadcast feed.
- **Calm mid-fight behavior** — Knows when a fight on your current camera is still going (even across brief reload/cover pauses), avoids bouncing back and forth between two fights, and includes a strict **Never Interrupt** mode.
- **Global hotkeys & alert sounds** — Bind `Jump to Alert`, `Previous Camera`, `Dismiss Alert`, or `Toggle Alerts` to any keyboard key or side mouse button—they work even while Deadlock is focused in fullscreen. Pair with built-in (`Ping` / `Chime`) or custom `.mp3`/`.wav` alert audio.
- **Direct in-game camera switching** — Includes a lightweight Deadlock Panorama bridge (`Deadlock-Mod`) so clicking any tile or pressing your hotkey switches the spectator camera directly and keeps the `LIVE` indicator in sync (including Freecam).

---

## Architecture

```mermaid
flowchart LR
    Watch["Deadlock Watch / Match ID"] --> STV["Valve SourceTV (+19–25s)"]
    STV --> Dec["Single Rust Source 2 Decoder"]
    Dec --> Scene["Shared 3D Midtown Scene\n(12 GPU Atlas Cameras)"]
    Dec --> Radar["Interest Radar\n(Visibility + Combat & Objective Signals)"]
    Radar --> UI["Spotlight UI + Global Hotkeys & Audio"]
    UI <--> Bridge["Panorama Bridge (Deadlock-Mod)\nspec_target · LIVE / Freecam Sync"]
```

---

## Tested on Real Tournaments

We tested the alert engine on **18 real Deadlock Night Shift (DLNS) tournament matches**, comparing what the live human observer actually showed against what was happening off-camera:

- **99% real fights, almost zero false alarms** — Alerts only fire for genuine kills, heavy trades, parries, or major objectives (about 12–13 alerts per full match).
- **~3 seconds of advance notice** — Enough time to glance at the highlighted camera and cut smoothly before the kill lands.
- **Catches ~8 out of 10 missed off-camera kills** — Picks up the surprise 1v1s and cross-map ganks that happen while the broadcast camera is on a quiet lane.
- **Zero interruptions if you want it** — In **Never Interrupt** mode, the alert system stays completely quiet whenever a fight is already happening on your live camera (`0.0%` interruptions across all 18 matches).
- **Built to run alongside Deadlock + OBS** — Defaults to a **60 FPS** cap so your game and stream keep GPU headroom (tested at **250+ FPS** uncapped across all 12 3D cameras on an RTX 3070; `Full / Balanced / Low` presets available in `Settings → Graphics`).

---

## Settings & Controls

<div align="center">
  <img src="docs/screenshots/settings-dialog.png" alt="Deadlock Multiviewer — Settings dialog" width="90%">
</div>

<br>

| Action | Control |
| :--- | :--- |
| Switch Deadlock camera | **Left-click** any camera tile |
| Dismiss alert on a tile (15s) | **Right-click** the tile |
| Global hotkeys (`Jump`, `Previous Camera`, `Dismiss`, `Toggle Alerts`) | Bind in **`Settings → Hotkeys`** *(all unbound by default; right-click the header reminder to hide permanently)* |
| Alert mode & sound (`Ping` / `Chime` / Custom `.mp3` / `.wav`) | **`Settings → Alerts`** |
| Quality presets, FPS limit, resolution, bloom & draw distance | **`Settings → Graphics`** |
| Offline `.dem` playback (`+20s` lookahead), LAN Phone Mirror, FPS counter | **`Settings → Dev`** |

---

## Quick Start

1. Sign in to **Steam** on Windows with Deadlock installed.
2. Launch Deadlock with `-condebug` and install the `Deadlock-Mod` Panorama bridge.
3. Run `DeadlockMultiviewer.exe` with its sibling `assets/` folder intact (Midtown caches automatically from your Deadlock install on first launch).
4. Open a live match in Deadlock **Watch** — Multiviewer attaches automatically via `console.log`, or paste a Match ID / SourceTV URL into the header field and press `Enter`.

---

## Building from Source

<details>
<summary><strong>Prerequisites, build commands, and packaging</strong></summary>

Requires **Windows x64**, **Rust (MSVC toolchain)**, and **`protoc`** (on `PATH` or via `PROTOC`). All local Rust dependencies (`haste`, `source2-model`, `vpk-parser`) are bundled under `third_party/` so the repository builds standalone after cloning. See [docs/build-and-release.md](docs/build-and-release.md) for asset extraction and packaging details.

```powershell
# Run core Rust unit tests
cargo test --locked --manifest-path native/Cargo.toml -- bridge:: operator:: dlns:: hero_icons:: perf::

# Run Panorama bridge tests
node --test tools/multiviewer-bridge.test.mjs

# Build optimized release executable
cargo build --release --locked --manifest-path native/Cargo.toml

# Stage portable package under dist/Deadlock Multiviewer
./native/package.ps1 -NoBuild
```

</details>

---

## Documentation & Credits

- [Operator Guide](native/operator-guide.md) — Live booth setup, tile states, and controls
- [Interest Radar](docs/interest-radar.md) — Full scoring formula, anti-ping-pong logic, and raw 18-match benchmark table
- [Architecture](docs/architecture.md) · [Rendering](docs/rendering.md) · [Build & Release](docs/build-and-release.md) · [Docs Index](docs/README.md)

<sub>Built with <a href="https://bevyengine.org">Bevy</a>, <a href="https://github.com/blukai/haste">haste</a> (BSD-3-Clause), <code>source2-model</code> &amp; <code>vpk-parser</code> from <a href="https://github.com/deadlock-mod-manager/deadlock-mod-manager">Deadlock Mod Manager</a> (GPL-3.0), and <a href="https://github.com/ValveResourceFormat/ValveResourceFormat">ValveResourceFormat / Source 2 Viewer</a>.</sub>
