# Deadlock Multiviewer — Operator Guide

Deadlock Multiviewer is a 12-camera live tournament co-pilot for a single Deadlock observer. It connects directly to Valve's SourceTV broadcast **19–25 seconds ahead** of the in-game spectator client, renders all 12 static third-person POVs in real time, and surfaces off-camera fights (solo 1v1 duels, ganks, teamfights, Mid Boss, and Urn contests) without distracting you mid-fight.

## Quick Start

1. Sign in to Steam on the same Windows account with Deadlock installed.
2. Launch Deadlock with `-condebug` and install the Multiviewer Panorama bridge (`Deadlock-Mod`).
3. Open `DeadlockMultiviewer.exe` (keep the `assets` folder beside it).
4. Open any live match in Deadlock **Watch** — Multiviewer auto-follows the broadcast from `console.log`.
   - You can also click the **Match ID** box in the top bar, paste a numeric Match ID or Valve SourceTV URL, and press `Enter`.

> Close Multiviewer before updating Deadlock via Steam. If Steam updates Deadlock while Multiviewer is open, restart Multiviewer before loading a new match.

## Reading the Cockpit (Dark Cockpit Spotlight)

The layout puts **Hidden King (#1–#6)** on the left (`2×3`) and **Archmother (#7–#12)** on the right (`2×3`).

Only **two semantic colors** are ever used:
- **Ice-Cyan (`LIVE`)** — the hero currently on air in your Deadlock client.
- **Luminous Amber-Gold (`CUE`)** — the single recommended off-camera switch.

When a cue appears:
1. **Heads-Up (`T-10s .. T-4s`)** — quiet amber border, subtle dimming of non-featured tiles, bottom progress bar fills `0% → 65%`.
2. **Prime Window (`T-4s .. T-0s`)** — brighter gold border with a one-shot arrival bloom (never blinks), deeper spotlight dimming on idle tiles, progress bar fills `65% → 100%`.
3. **Active Hold** — stays lit while the fight is still worth catching, and **auto-resolves instantly** the moment you switch to the cue camera or any hero in the same fight.
4. **Secondary Dot** — a small amber dot in the top-right corner of another tile signals a simultaneous secondary fight.

## Controls & Hotkeys

| Action | Control |
| --- | --- |
| Switch Deadlock camera | **Left-click** any tile (optional Double-click guard in **Settings**) |
| Jump to Active Cue | **`Space`** |
| Dismiss current cue (15s) | **Right-click** the tile or press **`Esc`** |
| Direct camera jump | **`F1`–`F12`** (all 12 slots) or **`1`–`6`** (slots 1–6) |
| Mute cues / Radar mode | Top-right **`Cues ON`** or **Settings → `Radar: Balanced` / `Calm 0%`** (0% active-fight interruptions) |
| Phone Companion Mirror | Click **`Phone`** in the top-right bar, then click the LAN URL in **Settings** to copy it (supports tap-to-jump, `DISMISS`, and `CUES ON/OFF`) |
| Offline `.dem` quick-test | Open **Settings → Test .dem…** to stream a local replay with simulated +20s lookahead (`Pause`/`Resume`, `1x`/`2x` speed, and `Stop` in Settings) |

## Bridge & Freecam Notes

- When you enter **Freecam** in Deadlock, the bridge clears the `LIVE` indicator cleanly so stale hero cards never stay locked.
- Without the Panorama bridge, Multiviewer still renders all 12 live cameras; cues and click-to-switch require the bridge in spectator mode.
- See [Build and release](../docs/build-and-release.md) for CLI flags and developer diagnostics.
