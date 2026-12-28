# Deadlock Multiviewer

A live 12-camera 3D multiviewer and switch-alert co-pilot for Deadlock tournament observers.

It connects to Valve's SourceTV broadcast **19–25 seconds ahead** of the in-game spectator client, renders all 12 third-person player cameras in real time on a shared Midtown scene, and highlights off-camera fights worth switching to (solo 1v1s, ganks, parries, teamfights, Mid Boss / Rejuvenator, Patron, and Urn contests).

![12-camera grid overview](docs/screenshots/grid-overview.png)

## What it does

- **12 live 3D cameras on one GPU** — Renders Hidden King (`#1–#6`) and Archmother (`#7–#12`) side by side with animated AG2 hero rigs, hero portrait icons extracted directly from Deadlock's VPK, ziplines, combat particles, and Midtown world geometry. Street Brawl (3v3) automatically splits teams and expands the 6 active tiles to fill the screen.
- **20-second lookahead switch alerts** — Clusters upcoming combat episodes across the SourceTV buffer using 3D BVH visibility and live Source 2 signals (kills, HP% burst damage, ultimates, low-HP turnarounds, PvP parries & Spellbreaker reflects, contested Mid Boss / Rejuvenator, Weakened Patron, contested Walkers, and Soul Urns).
- **Stays out of your way mid-fight** — Recognizes ongoing fights (including 3–4 second reload/cover pauses), enforces a post-switch dwell window and anti-ping-pong guard between simultaneous fights, and dims idle cameras when a highlight is ready.
- **Clean death & respawn state** — Dead heroes immediately switch to the base respawn camera, dim the tile, and display the live Source 2 respawn countdown.
- **Global hotkeys & alert audio** — Rebindable hotkeys in `Settings → Hotkeys` (including side mouse buttons) work even while Deadlock is focused in fullscreen. Includes `Ping`, `Chime`, or any custom `.mp3` / `.wav` alert sound.
- **Direct camera control** — Works with the included `Deadlock-Mod` Panorama bridge for click-to-switch (`spec_target`), freecam-aware `LIVE` tracking, and a `Previous Camera` hotkey.

![Settings dialog](docs/screenshots/settings-dialog.png)

## Verified results

Benchmarked on **18 real Deadlock Night Shift (DLNS) broadcasts** (6 development + 12 held-out matches) using the Rust engine directly:

| Mode | Cues / match | Active-fight interrupts | Precision (`kill` or `≥50% HP`) | Median warning | Idle missed kills caught |
| --- | ---: | ---: | ---: | ---: | ---: |
| **Escalate (Balanced)** | 13.33 | 7.5% | 99.2% | 3.00 s | 78.9% (86/109) |
| **Never Interrupt (Calm)** | 12.67 | 0.0% | 99.1% | 2.75 s | 75.2% (82/109) |

Closed-loop simulation across all 18 matches (accepting every alert) averages **0.33** rapid re-switches (`≤8s`) and **0.39** `A → B → A` bounces (`≤18s`) per match.

**Rendering performance** (RTX 3070, Vulkan, all 12 cameras active in `Full` quality):
- **254–380 FPS** uncapped (`p50 3.8 ms`, `p99 6.7 ms`, 0 frames over 33 ms).
- Defaults to a **60 FPS** cap so Deadlock and OBS keep GPU headroom (`Settings → Graphics` also exposes `Full / Balanced / Low` presets, tile resolution, bloom, and draw distance).

## Setup

1. Sign in to Steam on Windows with Deadlock installed.
2. Launch Deadlock with `-condebug` and install the `Deadlock-Mod` Panorama bridge (needed for click-to-switch, global hotkeys, and live `LIVE` / Freecam sync).
3. Run `DeadlockMultiviewer.exe` (keep the sibling `assets/` directory next to it; Midtown geometry caches automatically from your Deadlock install on first launch).
4. Open a live match in Deadlock **Watch** — Multiviewer attaches automatically from `console.log`, or paste a Match ID / SourceTV URL into the top-right box and press `Enter`.
5. Open **Settings → Hotkeys** to bind `Jump to Alert`, `Previous Camera`, `Dismiss Alert`, or `Toggle Alerts` (no hotkeys are bound by default; right-click the header reminder to hide it permanently).

### Controls

- **Left-click a tile** — switch Deadlock spectator camera to that player.
- **Right-click a tile** — dismiss the active alert on that slot for 15 seconds.
- **Settings → Dev** — open a local `.dem` replay offline with simulated `+20s` lookahead, toggle the built-in LAN Phone Mirror, or show the header FPS counter.

## Building from source

Requires Windows x64, Rust (MSVC toolchain), and `protoc` (on `PATH` or via `PROTOC`). See [docs/build-and-release.md](docs/build-and-release.md) for the sibling crate layout (`haste`, `source2-model`) and asset extraction steps.

```powershell
# Run core tests
cargo test --locked --manifest-path native/Cargo.toml -- bridge:: operator:: dlns:: hero_icons:: perf::

# Build release executable
cargo build --release --locked --manifest-path native/Cargo.toml

# Stage portable folder under dist/Deadlock Multiviewer
./native/package.ps1 -NoBuild
```

## Further reading

- [Operator Guide](native/operator-guide.md)
- [Interest Radar Specification](docs/interest-radar.md)
- [Architecture](docs/architecture.md) · [Rendering](docs/rendering.md) · [Build & Release](docs/build-and-release.md)
- [Full Docs Index](docs/README.md)

<sub>Asset extraction uses <a href="https://s2v.app">Source 2 Viewer</a> (<a href="https://github.com/ValveResourceFormat/ValveResourceFormat">ValveResourceFormat</a>).</sub>
