# Build, packaging and release

## Build environment

Use Windows x64, Rust with Cargo and a working MSVC toolchain, and PowerShell 7. The verified development build used Rust 1.96 and Node.js 24.16. Node.js is needed for capture and export tools. Install a Protocol Buffers compiler for Haste; the compiler can be on PATH or set in `PROTOC`. Asset preparation also uses Source 2 Viewer CLI, FFmpeg and DirectXTex's `texconv`. The built Multiviewer is a Windows executable and can run from a package with its sibling `assets` directory.

Cargo resolves several libraries from adjacent source checkouts. Use this directory layout.

```text
workspace/
  deadlock-multiviewer/
  reference/
    haste/
  deadlock-mod-manager/
    packages/
      source2-model/
  dmv-source2-model-archiveapi-next/
    packages/
      source2-model/
      vpk-parser/
```

| Dependency | Checkout and observed revision |
| --- | --- |
| Haste for `native/` and `extractor/` | Local checkout at `8ec2a871691b476faeb02e53e62922e8d26f28a4`, based on [blukai/haste](https://github.com/blukai/haste) `d2cdbf2cc13cadf12ec6c6b765f689a5894a6b36`. The local commits expose Deadlock serializers, entity serials and visibility-leave events. |
| Source 2 model parser for `map-extractor/` | [Predi-i/deadlock-mod-manager](https://github.com/Predi-i/deadlock-mod-manager), `d8df58c2d473e1480162eafaa52ac87961032274` |
| Source 2 model parser for this `native/` candidate | Pinned sibling worktree `dmv-source2-model-archiveapi-next` at `1a20e983d578d87c8ff5d94bf84b36bf44192fc6`, a one-file API exposure over `d6017693fb65b090e829448a2409e830d06bc873`. Its `vpk-parser` is unchanged. |
| Bevy renderer | Cargo-locked Bevy 0.18.1 with the checked-in `native/vendor/bevy_pbr` patch |

Verify the exact sibling revision with `git -C ../dmv-source2-model-archiveapi-next rev-parse HEAD` before building this candidate. This is a local pin; do not change the original source checkout to satisfy it. Native particle workers share the process's mounted Citadel/Core indexes. Close Multiviewer before replacing VPKs, and restart after a Steam update; neither switching matches nor a missing asset triggers a new particle mount.

From the repository root, build and test using the checked-in lockfiles:

```powershell
cargo test --release --locked --manifest-path native/Cargo.toml
cargo build --release --locked --manifest-path native/Cargo.toml
cargo build --release --locked --manifest-path extractor/Cargo.toml
cargo build --release --locked --manifest-path map-extractor/Cargo.toml
```

The packaged binary targets the Windows spectator workflow. Rust handles the feed, renderer, animation and UI in one application. Node is used for offline extraction and inspection and does not have to run alongside Multiviewer.

## Source and generated inputs

| Directory or file | Source and package usage |
| --- | --- |
| `native/assets/fonts/`, `native/assets/hero-names.json` | Checked-in Barlow font resources and hero labels |
| `native/assets/midtown/`, `native/assets/preview/` | Generated glTF, buffers, DDS maps and arrays. See [asset extraction](game-assets.md). |
| `native/assets/heroes/`, `native/assets/heroes-lod/` | Detailed and optional grid hero GLBs from the local game archives |
| `native/assets/combat/` | Optional extracted combat textures, ability names and the imported particle package |
| `native/assets/camera-collision.bin`, `native/assets/ziplines.json` | Outputs of the map helpers |
| `native/assets/demo/player-poses.ndjson` | Normalized rehearsal data. Use a valid local sample as described in [Telemetry](telemetry.md#rehearsal-file-format). |
| `native/assets/demo/shots.ndjson`, `native/assets/demo/combat.ndjson` | Optional rehearsal effects |
| `captures/`, `dist/`, build outputs and legacy generated web data | Local to the machine. Source control includes scripts and documentation for generating or inspecting them. |

The historical `native/assets/midtown.glb` and projected `native/surfaces/` directory are unnecessary for the current package. Source control excludes raw match archives and logs, game archives, generated geometry and textures, rehearsal telemetry and the package itself.

## Package and smoke-test

```powershell
./native/package.ps1
./native/verify-package.ps1 -MinimumFps 30 -MinimumCameraFps 30
```

[Packaging](../native/package.ps1) uses a release build, copies `DeadlockMultiviewer.exe`, `assets/` and `Start Here.md` under `dist/Deadlock Multiviewer`, and checks that required inputs exist. Pass `-AssetSource` to use a separately prepared asset tree, `-Destination` to stage a candidate in a clean directory, or `-NoBuild` to package the existing release executable. The atlas preview is included when its folder exists. Supply all of its DDS array files as well as the checked glTF and buffer. The application locates its default assets beside the executable and the verifier launches it outside the checkout.

[Verification](../native/verify-package.ps1) uses Node.js to probe the packaged Midtown preview and camera collision together when the preview is present. Pass `-Offline` to require this check and exit without launching the viewer. Normal verification then runs Balanced and Economy rehearsal checks. Providing a positive `-MinimumCameraFps` adds an uncapped Full rate test. It checks all twelve rendered rigs, the loaded map, the screenshot and the requested thresholds, including p95 frame time at or below `1000 / MinimumCameraFps` in the Full rate test. Add `-MatchId <active-match-id>` to check a reachable live match. `-Package` and `-Output` override the candidate and evidence directories.

Use an active match to check that the twelve cameras load, the roster fills in and the app can retry an interrupted feed. [Verification](verification.md) describes the measured results and remaining checks.

## Executable options

Launch with no flags to search for a live match. A benchmark without a live match or an explicit replay uses the packaged diagnostic recording. Options can also be supplied to the release binary under `native/target` with `--assets` pointing to the project asset tree.

| Option | Behavior |
| --- | --- |
| `--match <id>` | Resolve the match from the Watch log or Steam, then open its SourceTV broadcast |
| `--broadcast-url <url>` | Open an existing Valve SourceTV broadcast address directly |
| `--resolve-broadcast <id>` | Print the Valve SourceTV address from a matching Watch log entry or from Steam without opening a window |
| `--follow-watch` | Follow the SourceTV connection recorded by Deadlock's Watch menu. Launch Deadlock with `-condebug` to enable the console log. |
| `--trace-live <id>` | Print live frame timing and significant HP changes without opening a window |
| `--assets <dir>` | Resolve preview resources under the supplied directory |
| `--replay-file <path>` | Read a pose file or a directory containing it |
| `--visual-audit` | Visual audit mode with a supplied replay file |
| `--preview-atlas` | Use the standard atlas grid. The app selects it automatically when the packaged preview assets are present. |
| `--original-grid` | Diagnostic comparison only. Render the detailed PBR map in every tile. |
| `--full-rate` / `--balanced` / `--economy` | Set the initial camera update rate |
| `--focus <1–12>` | Render a single camera with detailed geometry and HDR tone mapping for diagnostic captures |
| `--preview-distance <28–68>` | Override the default map preview distance of 45 scene units |
| `--uncapped` | Request the non-vsync present mode for a throughput benchmark |
| `--benchmark <report.json>` | Run an automated sample and write its result |
| `--seconds <5–180>` | Set benchmark duration |
| `--screenshot <image.png>` | Request a screenshot after the readiness gate |
| `--screenshot-tick <tick>` | Capture the first ready benchmark frame at or after a rehearsal tick |

## Historical browser prototype

The browser renderer uses one Three.js WebGL canvas and multiple scissor viewports. Its replay exporter reads local `.dem` data with Haste and writes the browser's JSON format. It includes player identity and team, hero ID, position, angles, health, level, net worth, alive state and recent damage where exposed by the replay. The browser uses its own interpolation, proximity/damage indicators and camera controls. It predates the native asset and live broadcast reader.

After configuring the archive paths in the map extractor, from the project root:

```powershell
cargo run --release --locked --manifest-path extractor/Cargo.toml -- <path-to-demo.dem> web/data/match_frames.json 10
cargo run --release --locked --manifest-path map-extractor/Cargo.toml -- export web/data/dl_midtown_simple.glb
python -m http.server 8123 --directory web
```

Open [the local prototype](http://127.0.0.1:8123). The historical model loader also uses GLBs under `web/data/heroes/` when available. They are separate from the native prepared bundle.
