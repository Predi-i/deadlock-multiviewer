<div align="center">

# Deadlock Multiviewer

**Live 12-camera 3D broadcast co-pilot that turns Valve SourceTV's 19–25s lead into calm, accurate switch alerts for a single Deadlock observer.**

[![Rust](https://img.shields.io/badge/Rust-2024-000000?style=flat-square&logo=rust&logoColor=white)](native/Cargo.toml)
[![Bevy](https://img.shields.io/badge/Bevy-0.18_Vulkan-232326?style=flat-square&logo=bevy&logoColor=white)](native/Cargo.toml)
[![Platform](https://img.shields.io/badge/Windows-x64-0078D6?style=flat-square&logo=windows&logoColor=white)](docs/build-and-release.md)
[![DLNS Benchmark](https://img.shields.io/badge/18_Pro_Matches-99.2%25_Precision-D4870C?style=flat-square)](#benchmarks)

[Overview](#overview) · [Features](#features) · [Benchmarks](#benchmarks) · [Controls](#controls) · [Quick Start](#quick-start) · [Build](#building-from-source)

<br>

<img src="docs/screenshots/grid-overview.png" alt="Deadlock Multiviewer — 12 live 3D player cameras on Midtown" width="100%">

</div>

---

## Overview

In live Deadlock tournaments, one observer handles the entire broadcast camera. Major teamfights are easy to track, but sudden off-camera action like solo 1v1 duels, cross-map ganks often ends before anyone spots it on the minimap.

Valve's SourceTV relay runs **19–25 seconds ahead** of the in-game spectator client. Deadlock Multiviewer decodes that stream once in native Rust, renders all **12 third-person player cameras** simultaneously on a shared 3D Midtown scene, and highlights only the off-camera fights worth cutting to—without interrupting you mid-fight.

---

## Features

|               | Capability                         | Details                                                                                                                                                                                                                                                     |
|:------------- |:---------------------------------- |:----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **3D Grid**   | **12 live third-person cameras**   | Shared Bevy/wgpu Midtown scene with animated AG2 hero rigs, VPK hero portrait icons, ziplines, objectives, and combat particles. Dead heroes crush to dark monochrome with live Source 2 respawn timers so living action pops immediately.                  |
| **Radar**     | **19–25s lookahead switch alerts** | 4 Hz causal episode clustering using 3D BVH frustum visibility and live Source 2 signals (kills, 1.5s burst DPS, ultimates, low-HP turnarounds, PvP parries & Spellbreaker reflects, Rejuvenator / Mid Boss, Weakened Patron, contested Walkers, and Urns). |
| **Stability** | **Zero ping-pong mid-fight**       | Tracks ongoing fight continuity across 3–4s reload/cover pauses, enforces a post-switch dwell window, and blocks `A → B → A` bounce-backs between simultaneous fights. Two modes: **Escalate** and **Never Interrupt (`0.0%`)**.                            |
| **Control**   | **Global hotkeys & alert audio**   | Fully rebindable hotkeys (including side mouse buttons) that work over fullscreen Deadlock—`Jump to Alert`, `Previous Camera`, `Dismiss Alert`, and `Toggle Alerts`—paired with built-in (`Ping` / `Chime`) or custom `.mp3`/`.wav` cue audio.              |
| **Bridge**    | **Direct spectator camera sync**   | Ships with a lightweight Panorama bridge (`Deadlock-Mod`) for single-click / hotkey `spec_target` switching and freecam-aware `LIVE` tracking.                                                                                                              |

---

## Architecture

```mermaid
flowchart LR
    Watch["Deadlock Watch / Match ID"] --> STV["Valve SourceTV (+19–25s)"]
    STV --> Dec["Single Rust Source 2 Decoder"]
    Dec --> Scene["Shared 3D Midtown Scene\n(12 GPU Atlas Cameras)"]
    Dec --> Radar["4 Hz Interest Radar\n(3D BVH + Combat & Objective Hooks)"]
    Radar --> UI["Spotlight UI + Global Hotkeys & Audio"]
    UI <--> Bridge["Panorama Bridge (Deadlock-Mod)\nspec_target · LIVE / Freecam Sync"]
```

---

## Benchmarks

### Interest Radar — 18 Real DLNS Tournament Matches

Evaluated causally in Rust on 18 Deadlock Night Shift broadcasts (6 development + 12 held-out matches):

| Mode                       | Cues / match | Active-fight interrupts | Precision (`kill` or `≥50% HP`) | Median warning | Idle missed kills caught |
|:-------------------------- | ------------:| -----------------------:| -------------------------------:| --------------:| ------------------------:|
| **Escalate (Balanced)**    | 13.33        | **7.5%**                | **99.2%**                       | 3.00 s         | **78.9%** (86/109)       |
| **Never Interrupt (Calm)** | 12.67        | **0.0%**                | **99.1%**                       | 2.75 s         | **75.2%** (82/109)       |

> In closed-loop simulation across all 18 matches (accepting every alert), the radar averages **0.33** rapid re-switches (`≤8s`) and **0.39** `A → B → A` bounces (`≤18s`) per match.

### 12-Camera Rendering Performance

Measured on **NVIDIA GeForce RTX 3070 (Vulkan)** with all 12 cameras active in `Full` quality:

| Metric                                  | Result                                                                                                                                |
|:--------------------------------------- |:------------------------------------------------------------------------------------------------------------------------------------- |
| Uncapped 12-camera throughput           | **254–380 FPS** (`p50 3.8 ms` · `p99 6.7 ms` · `0` frames `>33 ms`)                                                                   |
| Default runtime FPS limit               | **60 FPS** (keeps GPU headroom free for Deadlock + OBS)                                                                               |
| Quality presets (`Settings → Graphics`) | **Full** (`12/frame · 640p`), **Balanced** (`6/frame · 384p`), **Low** (`4/frame · 256p`) + manual tile res, bloom, and draw distance |

---

## Settings & Controls

<div align="center">
  <img src="docs/screenshots/settings-dialog.png" alt="Deadlock Multiviewer — Settings dialog" width="90%">
</div>

<br>

| Action                                                                    | Control                                                                                                        |
|:------------------------------------------------------------------------- |:-------------------------------------------------------------------------------------------------------------- |
| Switch Deadlock camera                                                    | **Left-click** any camera tile                                                                                 |
| Dismiss alert on a tile (15s)                                             | **Right-click** the tile                                                                                       |
| Global hotkeys (`Jump`, `Previous Camera`, `Dismiss`, `Toggle Alerts`)    | Bind in **`Settings → Hotkeys`** *(all unbound by default; right-click the header notice to hide permanently)* |
| Alert mode & sound (`Ping` / `Chime` / Custom `.mp3` / `.wav`)            | **`Settings → Alerts`**                                                                                        |
| Quality presets, FPS limit, resolution, bloom & draw distance             | **`Settings → Graphics`**                                                                                      |
| Offline `.dem` playback (`+20s` lookahead), LAN Phone Mirror, FPS counter | **`Settings → Dev`**                                                                                           |

---

## Quick Start

1. Sign in to **Steam** on Windows with Deadlock installed.
2. Launch Deadlock with `-condebug` and install the `Deadlock-Mod` Panorama bridge.
3. Run `DeadlockMultiviewer.exe` with its sibling `assets/` folder intact (Midtown geometry caches automatically from your Deadlock install on first launch).
4. Open a live match in Deadlock **Watch** — Multiviewer attaches automatically via `console.log`, or paste a Match ID / SourceTV URL into the header field and press `Enter`.

---

## Building from Source

<details>
<summary><strong>Prerequisites, build commands, and packaging</strong></summary>

Requires **Windows x64**, **Rust (MSVC toolchain)**, and **`protoc`** (on `PATH` or via `PROTOC`). See [docs/build-and-release.md](docs/build-and-release.md) for the sibling crate layout (`haste`, `source2-model`) and asset extraction pipeline.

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

## Documentation

- [Operator Guide](native/operator-guide.md) — Live booth setup, tile states, and controls
- [Interest Radar](docs/interest-radar.md) — Scoring model, anti-ping-pong logic, and benchmark methodology
- [Architecture](docs/architecture.md) · [Rendering](docs/rendering.md) · [Build & Release](docs/build-and-release.md) · [Docs Index](docs/README.md)

<sub>Asset extraction uses <a href="https://s2v.app">Source 2 Viewer</a> (<a href="https://github.com/ValveResourceFormat/ValveResourceFormat">ValveResourceFormat</a>).</sub>
