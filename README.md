# Deadlock Multiviewer

**A real-time 12-camera 3D broadcast co-pilot for live Deadlock tournament observing.**

Deadlock Multiviewer connects directly to Valve's SourceTV broadcast **19–25 seconds ahead** of the in-game spectator client, reconstructs all twelve third-person player POVs simultaneously in a single native Bevy/wgpu window, and runs a future-looking **Interest Radar** to surface rare, high-impact off-camera fights — solo 1v1 duels, surprise ganks, ultimates, Mid Boss, and Urn contests — without distracting the observer mid-fight.

---

## Why It Exists

In competitive Deadlock, a single human observer already catches most major teamfights. What slips through the cracks are sudden off-camera picks, cross-map 1v1 duels, and unexpected skirmishes that unfold before anyone realizes they started.

Because SourceTV delivers broadcast frames ~20 seconds before the spectator client displays them, Multiviewer turns that lookahead into a calm, distraction-free spotlight:

- **12 Static 3D Cameras** — All 12 heroes rendered live on a shared Midtown scene (`2×3` Hidden King on the left, `2×3` Archmother on the right), occupying ~95% of the monitor.
- **Event/Story Interest Radar** — Clusters future combat episodes across the full 19–25s lookahead buffer using 3D BVH frustum visibility (`geometry.rs`) plus live Source 2 combat, ability, Mid Boss, and Urn signals.
- **Dark Cockpit Spotlight UI** — Strictly **2 semantic colors** (Ice-Cyan `LIVE` + Luminous Amber-Gold `CUE`), selective dimming of non-featured tiles instead of noisy rainbow borders, a spatial bottom progress bar instead of stressful numeric countdowns, and zero blinking.
- **Zero-Latency Camera Switching** — Click any tile (or press `Space`, `F1–F12`, `1–6`) to switch the Deadlock spectator client instantly via the lightweight Panorama WebSocket bridge (`Deadlock-Mod`). Freecam-aware (`spectateModeRoaming`) so stale hero cards never linger.
- **Built-In Phone Companion Mirror** — Optional one-click LAN HTTP mirror (`Phone` button or `--phone`) built straight into the native Rust binary for second-screen monitoring and tap-to-jump.

---

## Architecture

```mermaid
flowchart LR
    Log["Deadlock Watch / Match ID"] --> GC["Steam Game Coordinator"]
    GC --> STV["Valve SourceTV (+19–25s ahead)"]
    STV --> Dec["Single Source 2 Decoder (Haste)"]
    Dec --> TL["45s Timeline Buffer"]
    Dec --> Tap["4 Hz Observation Ring (BVH + Combat + Objectives)"]
    TL --> Scene["Shared Bevy/wgpu Midtown 3D Scene (12 Cameras)"]
    Tap --> Radar["Event/Story Interest Radar"]
    Bridge["Panorama Bridge (Deadlock-Mod)"] <--> Radar
    Radar --> UI["Dark Cockpit Spotlight UI + Optional LAN Phone Mirror"]
    UI -- "spec_target <pawn>" --> Bridge
```

---

## Interest Radar: Verified on 18 Real DLNS Matches

Evaluated causally across **18 real Deadlock Night Shift (DLNS) tournament broadcasts** (6 development matches + 12 blind held-out matches, verified directly in Rust via `verify_rust_radar_on_18_dlns_matches`):

| Metric | Legacy Policy | **Interest Radar (New)** | Improvement |
| --- | ---: | ---: | --- |
| Cues per match | 37.89 | **15.78** (`~4.7 / 10 min`) | **2.4× less spam** |
| Active-fight interruptions | 53.4% | **8.8%** | **6.1× fewer interruptions** |
| Precision (`kill` or `≥50% HP` trade) | 89.7% | **98.9%** | **9.4× fewer weak/empty cues** |
| Advance warning before action (median) | 0.25 s | **3.00 s** | **12× earlier notice** |
| Missed idle kills caught | 52.3% | **81.7% – 83.2%** | **+30 pp recall** |
| — Solo 1v1 idle kills caught | 50.0% (4/8) | **100.0% (8/8)** | **Every missed 1v1 caught** |
| — Skirmish (3–4p) idle kills caught | 56.7% (17/30) | **93.3% (28/30)** | **+36.6 pp** |
| Closed-loop net kills (`R = 2.5s` / `3.5s`) | `+3` / `+2` | **`+96` / `+80`** | **32×–40× gain at human reaction speed** |

> Flat plateau across `16s`, `20s`, and `24s` SourceTV lookahead — zero horizon depth cliffs.

---

## Quick Start (Live Tournament)

1. Sign in to Steam on Windows with Deadlock installed.
2. Launch Deadlock with `-condebug` and install the `Deadlock-Mod` Panorama bridge.
3. Run `DeadlockMultiviewer.exe` (keep the sibling `assets/` directory next to the executable).
4. Open any live match in Deadlock **Watch** — Multiviewer automatically attaches to the SourceTV relay from `console.log`. Alternatively, paste a numeric Match ID or Valve SourceTV URL into the top-bar field and press `Enter`.

### Controls

| Action | Control |
| --- | --- |
| Switch Deadlock camera | **Left-click** tile (optional double-click guard in **Settings**) |
| Jump to Active Cue | **`Space`** |
| Dismiss cue (15s cooldown) | **Right-click** tile or **`Esc`** |
| Direct camera jump | **`F1`–`F12`** or **`1`–`6`** |
| Mute cues / Phone mirror / Settings | Top-right bar (`Cues ON`, `Phone`, `Settings`) |
| Offline `.dem` quick-test | **Settings → Test .dem…** (simulated `+20s` lookahead with `Pause`/`Resume`) |

---

## Building from Source

Requires Windows x64, Rust toolchain (MSVC), and `protoc` (set `PROTOC` if not on `PATH`). See [docs/build-and-release.md](docs/build-and-release.md) for local workspace dependencies (`haste`, `source2-model`) and asset preparation.

```powershell
# Run core unit tests
cargo test --locked --manifest-path native/Cargo.toml

# Build release executable
cargo build --release --locked --manifest-path native/Cargo.toml

# Stage portable package under dist/Deadlock Multiviewer
./native/package.ps1 -NoBuild
```

## Documentation

- [Operator Guide](native/operator-guide.md) — Tournament desk setup, Dark Cockpit reading guide, and hotkeys
- [Build & Release](docs/build-and-release.md) — Dependencies, CLI flags, and packaging
- [Architecture](docs/architecture.md) & [Rendering](docs/rendering.md) — Shared 3D scene, camera collision, skinning, and particle pipeline
- [Full Documentation Index](docs/README.md)

Asset preparation uses [Source 2 Viewer](https://s2v.app) ([ValveResourceFormat](https://github.com/ValveResourceFormat/ValveResourceFormat)).
