# Deadlock Multiviewer — Operator Guide

Deadlock Multiviewer renders all 12 third-person player cameras from Valve's SourceTV broadcast (**19–25 seconds ahead** of the in-game spectator client) and highlights off-camera fights worth switching to.

## Quick Start

1. Sign in to Steam on Windows with Deadlock installed.
2. Launch Deadlock with `-condebug` and install the `Deadlock-Mod` Panorama bridge.
3. Run `DeadlockMultiviewer.exe` (keep the sibling `assets/` folder next to it).
4. Open any live match in Deadlock **Watch** — Multiviewer attaches automatically via `console.log`. You can also paste a Match ID or SourceTV URL into the `Match ID` box and press `Enter`.
5. Open **Settings → Hotkeys** to bind keys for jumping to alerts or returning to your previous camera (no hotkeys are bound by default; right-click `Set up hotkeys` in the header to dismiss the reminder permanently).

> Close Multiviewer before updating Deadlock via Steam. If Steam updates Deadlock while Multiviewer is open, restart Multiviewer before opening a new match.

## Reading the Grid

- **Hidden King (`#1–#6`)** is on the left (`#D4870C` bar) and **Archmother (`#7–#12`)** is on the right (`#4E76C4` bar). In 3v3 Street Brawl, unused slots hide automatically and the 6 cameras expand to fill the screen.
- **Cyan (`LIVE`)** marks the camera currently shown in your Deadlock client.
- **Gold (`CUE`)** highlights the recommended off-camera switch:
  1. **Heads-Up** — amber frame, subtle dimming on idle cameras, bottom bar fills `0% → 65%`.
  2. **Prime / Active** — bright gold frame with arrival flash, deeper dimming on idle cameras, alert sound plays once, bar fills `65% → 100%`. Clears immediately when you switch to the fight.
  3. **Secondary dot** — small amber dot in the top-right corner of another tile marks a simultaneous secondary fight.
- **Dead heroes** dim immediately and show the live Source 2 respawn countdown in the bottom-right corner.

## Controls & Settings

- **Left-click any tile** — switch Deadlock spectator camera to that player.
- **Right-click any tile** — dismiss the alert on that slot for 15 seconds.
- **Settings → Alerts** — toggle alerts (`On / Off`), choose live-fight behavior (`Escalate` vs `Never Interrupt`), pick alert sound (`Off / Ping / Chime / Custom .mp3/.wav`), and set volume.
- **Settings → Hotkeys** — toggle `Global Hotkeys` (works over fullscreen Deadlock) and bind `Jump to Alert`, `Previous Camera`, `Dismiss Alert`, and `Toggle Alerts` (supports keyboard keys and `Mouse3/4/5`).
- **Settings → Graphics** — switch `Full / Balanced / Low` presets, FPS cap (default `60`), tile resolution, HDR bloom, and draw distance.
- **Settings → Dev** — open a local `.dem` replay offline (`Pause`, `1x/2x`, `Stop`), toggle `Phone Mirror (LAN)`, or show the FPS counter in the header.
