<div align="center">

# Deadlock Multiviewer

**A real-time 12-camera 3D broadcast co-pilot that turns Valve SourceTV's 19–25 second lead into a calm, distraction-free observer spotlight.**

[![Rust](https://img.shields.io/badge/Rust-2024_Edition-000000?style=flat-square&logo=rust&logoColor=white)](native/Cargo.toml)
[![Bevy](https://img.shields.io/badge/Bevy-0.18_wgpu%2FVulkan-232326?style=flat-square&logo=bevy&logoColor=white)](native/Cargo.toml)
[![Platform](https://img.shields.io/badge/Platform-Windows_x64-0078D6?style=flat-square&logo=windows&logoColor=white)](docs/build-and-release.md)
[![Performance](https://img.shields.io/badge/12_Cameras-60_FPS_%C2%B7_p95_17.0ms-22C55E?style=flat-square)](#measured-performance)
[![Verified](https://img.shields.io/badge/DLNS_Benchmark-18_Pro_Matches_%C2%B7_99%25_Precision-FFB020?style=flat-square)](#interest-radar-verified-on-18-real-dlns-matches)

<br>

<img src="docs/screenshots/spotlight-cue.png" alt="Deadlock Multiviewer — Dark Cockpit Spotlight active cue on real DLNS68 match" width="100%">

<sub><strong>Dark Cockpit Spotlight in action (real DLNS68 match, +22s SourceTV lead):</strong> Ice-Cyan <code>#1 LIVE</code> (current observer camera), Luminous Amber-Gold <code>#3 FIGHT</code> (primary spotlight cue with bottom spatial progress bar), muted amber dot on <code>#12</code> (simultaneous secondary fight), and smooth 34% dimming across the 9 idle cameras.</sub>

</div>

---

## Table of Contents

- [Why Deadlock Multiviewer](#why-deadlock-multiviewer)
- [Dark Cockpit Spotlight UI](#dark-cockpit-spotlight-ui)
- [Interest Radar: Verified on 18 Real DLNS Matches](#interest-radar-verified-on-18-real-dlns-matches)
- [Measured Performance](#measured-performance)
- [Architecture](#architecture)
- [Quick Start](#quick-start)
- [Controls & Hotkeys](#controls--hotkeys)
- [Building from Source](#building-from-source)
- [Documentation](#documentation)

---

## Why Deadlock Multiviewer

In live Deadlock broadcasts, a single human observer already catches most major teamfights. The moments that hurt broadcast quality are the **rare, sudden off-camera fights** — cross-map solo 1v1 duels, surprise ganks, sneaky Mid Boss burns, and contested Urns that erupt and end before anyone notices on the minimap.

Because Valve's SourceTV relay streams match state **19–25 seconds ahead** of the in-game spectator client (`rtdelay ≈ 22.7s`), Deadlock Multiviewer decodes that future window once in native Rust and solves both halves of the problem:

1. **See everything at once** — Renders all **12 static third-person 3D cameras** simultaneously on a shared Midtown scene (`60 FPS` across all 12 tiles on a single GPU).
2. **Surface only the fights worth cutting to** — Clusters future combat episodes across the full 19–25s lookahead using 3D BVH frustum visibility (`geometry.rs`) + live Source 2 signals (kills, uncapped HP% damage, ultimates, low-HP duels, parries, Mid Boss pit contests, and Urns), without interrupting the observer mid-fight.

---

## Dark Cockpit Spotlight UI

Broadcast tools fail when they demand reading text or decoding rainbow borders mid-teamfight. Multiviewer follows an aviation **Dark Cockpit** philosophy: quiet when nothing needs attention, unmistakable when something does.

<div align="center">
  <img src="docs/screenshots/grid-overview.png" alt="12-camera idle cockpit with automatic dead-hero dimming and zipline rendering" width="100%">
  <sub><strong>12-Camera Full-Rate Grid:</strong> Hidden King (<code>#1–#6</code>, left) and Archmother (<code>#7–#12</code>, right). Dead heroes (<code>#2</code>, <code>#3</code>, <code>#8</code>) automatically dim to 58% scrim so live action stands out immediately.</sub>
</div>

### Design Highlights

- **Strictly 2 semantic colors** — **Ice-Cyan** (`#7DD3FC`) anchors the `LIVE` camera; **Luminous Amber-Gold** (`#FFB020 → #FFD166`) spotlights the single recommended `CUE` with a one-shot `260ms` arrival bloom (zero blinking or strobe).
- **Selective Dimming Scrim** — Instead of thick noisy borders, non-featured tiles smoothly dim (`16%` during `HeadsUp`, `34%` during `Prime`/`Active`), letting peripheral vision lock onto `LIVE` and `CUE` in `<150ms`.
- **Spatial Progress Clock (No Countdown Stress)** — A `3–4px` bottom-edge amber bar fills `0% → 65%` during early Heads-Up and `65% → 100%` into the Prime cut window.
- **Zero-Jitter Framing** — Fixed `2px` frame borders ensure 3D viewports never shift or resize when cues activate, preserving the familiar Hidden King / Archmother adaptive `2×3` / `3×2` layout.
- **Instant Startup & Resilient Cache** — Midtown loads asynchronously after the window opens (so you immediately see status even after a Deadlock map update), and the cache only rebuilds when `dl_midtown.vpk` actually changes — daily `pak01_dir.vpk` hotfixes never force a 2-minute rebuild.
- **Instant Auto-Resolve & Calm Mode** — Switching to the cued hero (or any participant in the same fight) clears the spotlight immediately. Click **`Radar: Balanced`** in the header to cycle **`Balanced` → `Calm 0%` → `OFF`**.
- **Built-In Phone Companion Mirror** — Click **`Phone`** (or launch with `--phone`) to serve a zero-dependency LAN mirror directly from Rust — with tap-to-jump, `DISMISS`, `CUES ON/OFF`, and subtle mobile haptic pulse on `Prime`.

---

## Interest Radar: Verified on 18 Real DLNS Matches

Benchmarked causally on **18 real Deadlock Night Shift (DLNS) tournament broadcasts** (6 development matches + 12 blind held-out matches, verified directly by the compiled Rust engine via `verify_rust_radar_on_18_dlns_matches`):

| Metric | Legacy Policy | **Interest Radar (Balanced)** | **Interest Radar (Calm 0%)** | Impact |
| --- | ---: | ---: | ---: | --- |
| Cues per match | 37.89 | **15.78** (`~4.7 / 10 min`) | **15.28** | **2.4× less spam** |
| Active-fight interruptions | 53.4% | **8.8%** | **0.0%** | **6.1× fewer (or zero)** |
| Precision (`kill` or `≥50% HP` trade) | 89.7% | **98.9%** *(Held-12: 99.4%)* | **98.9%** | **9.4× fewer weak cues** |
| Advance warning before action (median) | 0.25 s | **3.00 s** *(≥3s: 52.6%)* | **3.00 s** | **12× earlier notice** |
| Missed idle kills caught | 52.3% (56/107) | **81.7% – 83.2%** | **82.2%** | **+30 pp recall** |
| — Solo 1v1 idle kills caught | 50.0% (4/8) | **100.0% (8/8)** | **100.0% (8/8)** | **Every missed 1v1 caught** |
| — Skirmish (3–4p) idle kills caught | 56.7% (17/30) | **93.3% (28/30)** | **90.0% (27/30)** | **+36.6 pp** |
| Closed-loop net kills (`R = 2.5s` / `3.5s`) | `+3` / `+2` | **`+96` / `+80`** | **`+86` / `+71`** | **32×–40× gain at human reaction speed** |

- **Flat Lookahead Plateau:** Consistent across `16s`, `20s`, and `24s` SourceTV lead (`16.1 / 15.9 / 15.8` cues/match, `3.00s` median warning) — zero horizon cliffs.
- **Full End-to-End Real `.dem` Audit (`151564134.dem`, 27-min DLNS68 match):** `6,503 / 6,503` (100%) 3D BVH visibility bins, all live Source 2 hooks active (`84` ultimate rising edges, `1,199` low-HP combat bins, `8` parries, `230` Mid Boss pit contest bins, `230` Urn contest bins), **`28 / 28` (100% precision)** cues (`3 BOSS`, `2 URN`, `1 ULT`, `7 GANK`, `15 FIGHT`).

---

## Measured Performance

Measured on an **NVIDIA GeForce RTX 3070 (Vulkan)** rendering **all 12 Full-Rate 3D cameras** simultaneously on Deadlock build `6959` Midtown (`28,531` geometry clusters, `12` animated AG2 hero rigs, `3` zipline routes):

| Metric | Measured Result |
| --- | ---: |
| Aggregate & per-camera frame rate | **60.00 FPS** on all 12 cameras (`60.0 Hz` each) |
| Frame time (`p50` / `p95` / `p99` / `max`) | **16.65 ms** / **17.04 ms** / **17.44 ms** / **18.47 ms** |
| Frames over 33 ms | **0** (`0.0%` drops) |
| Warm-cache startup to steady 12-cam render | **5.18 s** (`2.70 s` assets, `4.56 s` GPU ready) |

> Preset cadences (**Full** `12/frame`, **Balanced** `6/frame`, **Low** `4/frame`) and a configurable FPS cap are available inside **Settings** for tuning GPU headroom alongside Deadlock + OBS.

---

## Architecture

```mermaid
flowchart LR
    Log["Deadlock Watch / Match ID"] --> GC["Steam Game Coordinator"]
    GC --> STV["Valve SourceTV (+19–25s ahead)"]
    STV --> Dec["Single Source 2 Decoder (Haste)"]
    Dec --> TL["45s Timeline Buffer"]
    Dec --> Tap["4 Hz Observation Ring<br/>(3D BVH + Combat + Ults + Boss/Urn)"]
    TL --> Scene["Shared Bevy/wgpu Midtown 3D Scene<br/>(12 Independent Cameras)"]
    Tap --> Radar["Event/Story Interest Radar<br/>(Balanced / Calm 0%)"]
    Bridge["Panorama Bridge (Deadlock-Mod)<br/>spec_target + Freecam-aware Sync"] <--> Radar
    Radar --> UI["Dark Cockpit Spotlight UI<br/>+ Built-In LAN Phone Mirror"]
    UI -- "spec_target &lt;pawn&gt;" --> Bridge
```

---

## Quick Start

1. Sign in to **Steam** on Windows with Deadlock installed.
2. Launch Deadlock with `-condebug` and install the `Deadlock-Mod` Panorama bridge (enables click-to-switch and live POV/Freecam sync).
3. Run `DeadlockMultiviewer.exe` (keep the sibling `assets/` directory next to the executable; first launch after a Deadlock update automatically builds the local Midtown cache).
4. Open any live match in Deadlock **Watch** — Multiviewer automatically attaches to the SourceTV relay from `console.log`.
   - Or click **Match ID** in the top bar, paste a Match ID or Valve SourceTV URL, and press `Enter`.
5. **No live match right now?** Click **`.dem`** in the header to stream any local `.dem` replay with simulated `+20s` lookahead (`Pause`/`Resume`, `1x`/`2x` speed, `Stop`).

---

## Controls & Hotkeys

| Action | Control |
| --- | --- |
| Switch Deadlock camera | **Left-click** any tile |
| Jump to Active Cue | **`Space`** |
| Dismiss current cue (15s) | **Right-click** tile or **`Esc`** |
| Direct camera jump | **`F1`–`F12`** (slots 1–12) or **`1`–`6`** (slots 1–6) |
| Radar mode / Mute | Click **`Radar: Balanced`** in the header (`Balanced` → `Calm 0%` → `OFF`) |
| Phone Companion Mirror | Click **`Phone`** in the header *(click the LAN URL underneath to copy)* |
| Offline `.dem` quick-test | Click **`.dem`** in the header (`Pause`, `1x`/`2x`, `Stop`) |

---

## Building from Source

Requires **Windows x64**, **Rust (MSVC toolchain)**, and **`protoc`** (on `PATH` or via `PROTOC`). See [docs/build-and-release.md](docs/build-and-release.md) for local sibling crates (`haste`, `source2-model`) and asset extraction.

```powershell
# Run core unit tests (bridge, operator ECS, phone mirror, Interest Radar, timeline)
cargo test --locked --manifest-path native/Cargo.toml -- bridge:: operator:: dlns:: director::

# Build optimized release executable
cargo build --release --locked --manifest-path native/Cargo.toml

# Stage portable package under dist/Deadlock Multiviewer
./native/package.ps1 -NoBuild
```

<details>
<summary><strong>CLI Flags & Offline Verification Benchmarks</strong></summary>

| Flag | Purpose |
| --- | --- |
| `--match <id>` | Open a live match via Watch log or Steam GC |
| `--broadcast-url <url>` | Connect directly to a Valve SourceTV relay URL |
| `--follow-watch` | Require and follow Deadlock Watch `console.log` (`-condebug`) |
| `--phone` | Start the built-in LAN Phone Companion mirror on launch |
| `--replay-file <path.dem>` | Stream a local `.dem` file with simulated `+20s` lookahead |
| `--cadence <full\|balanced\|low>` | Set initial camera update cadence |
| `--fps-cap <0\|10–1000>` | Override the default 60 FPS cap (`0` = uncapped) |
| `--benchmark <report.json>` | Run automated 12-camera GPU performance benchmark |
| `--screenshot <out.png>` | Capture native GPU screenshot (`DM_CAPTURE_ON_CUE=1` captures on active cue) |

```powershell
# Panorama bridge JS unit tests (including freecam spectateModeRoaming)
node --test tools/multiviewer-bridge.test.mjs

# 18-match DLNS Interest Radar parity benchmark (requires local fixtures)
cargo test --release --locked --manifest-path native/Cargo.toml -- --ignored --nocapture verify_rust_radar_on_18_dlns_matches
```

</details>

---

## Documentation

- [Operator Guide](native/operator-guide.md) — Live tournament desk setup, reading Dark Cockpit cues, and hotkeys
- [Interest Radar & Dark Cockpit Spec](docs/interest-radar.md) — Mathematical specification, 18-match DLNS evaluation, and UX architecture
- [Build & Release](docs/build-and-release.md) — Workspace dependencies, CLI options, and packaging
- [Architecture](docs/architecture.md) & [Rendering](docs/rendering.md) — Shared 3D Midtown pipeline, AG2 hero skinning, camera collision, and particles
- [Full Documentation Index](docs/README.md)

<sub>Asset preparation uses <a href="https://s2v.app">Source 2 Viewer</a> (<a href="https://github.com/ValveResourceFormat/ValveResourceFormat">ValveResourceFormat</a>).</sub>
