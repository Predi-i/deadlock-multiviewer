# Build, Packaging & Release

## Prerequisites

- **Windows x64** with **Steam** and **Deadlock** installed.
- **Rust** (MSVC toolchain, edition 2024).
- **`protoc`** (Protocol Buffers compiler) on `PATH` or pointed to by `PROTOC` (required by `haste`).
- **Node.js 20+** (for JS tests and offline asset scripts; not needed at runtime).

All local Rust crates (`haste`, `source2-model`, `vpk-parser`) are vendored under `third_party/`. `haste` fetches `valveprotos-rs` and `mars` through the checked-in `native/Cargo.lock`.

## Build & Test

```powershell
# Run all Rust unit tests
cargo test --locked --manifest-path native/Cargo.toml --bins

# Run Node unit tests (Panorama bridge, WGSL shaders, asset helpers)
Get-ChildItem tools\*.test.mjs | ForEach-Object { node --test $_.FullName }

# Build optimized Windows release binary
cargo build --release --locked --manifest-path native/Cargo.toml
```

## Packaging a Release

```powershell
# Stage a clean folder in dist/Deadlock Multiviewer
./native/package.ps1 -NoBuild

# Offline layout, asset, and license notice check
./native/verify-package.ps1 -Offline

# Build Setup.exe (Inno Setup 6), portable .zip, multiviewer_bridge.vpk, and SHA256SUMS.txt in dist/release/
./native/release.ps1 -NoBuild

# Optional GPU benchmark smoke-test against the packaged exe
./native/verify-package.ps1 -MinimumFps 30 -MinimumCameraFps 30
```

`package.ps1` always starts from a clean destination directory and bundles:
- `DeadlockMultiviewer.exe` and `Start Here.md`
- `LICENSE` (GPL-3.0) and `licenses/` (`haste` BSD-3-Clause, ValveResourceFormat MIT)
- `Deadlock-Mod/` (`panorama/`, `relay/`, and compiled `multiviewer_bridge.vpk` if present)
- `assets/` (Grid hero LODs, Grid world-models/pickups, fonts, alert sounds, hero names, rehearsal demo — no local caches or `settings.json`)

User settings (`settings.json`), session logs (`logs/`), and the Midtown map cache (`cache/dl_midtown/`) are stored per-user under `%LOCALAPPDATA%\DeadlockMultiviewer` so updates never overwrite hotkeys or config. Place an empty `portable.txt` next to `DeadlockMultiviewer.exe` to keep settings and logs beside the executable.

> **Note on public distribution:** `DeadlockMultiviewer.exe` and this repository's code are licensed under GPL-3.0. Pre-extracted Valve 3D hero/world assets in `native/assets/` are gitignored and belong to Valve — do not redistribute them as GPL-3.0 code.

## Deadlock-Mod Bridge

`Deadlock-Mod/panorama/` hooks `citadel_hud_combat_log.xml` to load `multiviewer_bridge.js`, which opens a hidden `CitadelHTMLPanel` pointing at an HTTPS relay page (`Deadlock-Mod/relay/bridge.html`) that connects locally to `ws://127.0.0.1:47821/ws`.

- Deadlock's `SetURL` filter requires an `https://` URL (local `http://127.0.0.1` is blocked by the client).
- To self-host the relay, publish `Deadlock-Mod/relay/bridge.html` on any static HTTPS host (e.g. GitHub Pages), update `BRIDGE_URL` in `Deadlock-Mod/panorama/scripts/multiviewer_bridge.js`, and set `DM_BRIDGE_ORIGIN=https://<your-host>` when running Multiviewer.
- Compile `Deadlock-Mod` into a Source 2 addon `.vpk` using your own Deadlock/CSDK mod compiler and place it in `Deadlock/game/citadel/addons/`.

## CLI Options

Launching with no flags auto-follows Deadlock's `console.log` (`-condebug`) or lets you enter a Match ID / SourceTV URL in the header.

| Flag | Behavior |
| --- | --- |
| `--match <id>` | Look up a live match via `console.log` or Steam GC and open its SourceTV feed |
| `--broadcast-url <url>` | Open a Valve SourceTV broadcast URL directly |
| `--follow-watch` | Require and follow Deadlock's Watch log (`-condebug`) |
| `--replay-file <path>` | Stream a local `.dem` replay (+20s lookahead) or load a normalized pose capture |
| `--assets <dir>` | Override the sibling `assets/` directory |
| `--cadence <full\|balanced\|low>` | Initial quality preset (`12` / `6` / `4` cameras per frame) |
| `--fps-cap <0\|10–1000>` | Override the default 60 FPS cap (`0` = uncapped) |
| `--preview-distance <40–220>` | Override the default `95 m` draw distance |
| `--focus <1–12>` | Render a single detailed camera for diagnostics |
| `--phone` | Enable the opt-in LAN Phone Mirror on startup (also in `Settings → Dev`) |
| `--uncapped` | Request non-vsync present mode for throughput benchmarks |
| `--benchmark <report.json>` | Run automated benchmark and write JSON metrics |
| `--seconds <5–180>` | Benchmark duration |
| `--screenshot <image.png>` | Capture a screenshot once scene warmup finishes |
| `--screenshot-tick <tick>` | Capture at or after a specific rehearsal tick |
| `--profile-full-replay` | Profile a full local `.dem` replay alongside `--benchmark` |
| `--resolve-broadcast <id>` | CLI utility: resolve a Match ID to its SourceTV URL |
| `--trace-live <id>` | CLI utility: print live UTC timestamps for deaths and heavy HP drops |
