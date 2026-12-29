# Deadlock Multiviewer — Quick Guide

## Setup

1. Keep Steam running with Deadlock installed.
2. Add `-condebug` to Deadlock's launch options and install `Deadlock-Mod`.
3. Run `DeadlockMultiviewer.exe` (keep the sibling `assets/` folder next to it; first launch caches Midtown in ~1–2 minutes).
4. Open any live match in Deadlock **Watch** — it connects automatically, or paste a Match ID / SourceTV URL in the header and press `Enter`.
5. Bind your hotkeys in **Settings → Hotkeys** (unbound by default; right-click the header notice to hide it).

> Close Multiviewer before updating Deadlock in Steam.

## Tile States

- **Cyan (`LIVE`)** — camera currently shown in Deadlock.
- **Amber → Gold (`CUE`)** — recommended off-camera fight. Plays your alert sound once when it hits gold and clears automatically when you switch.
- **Small amber dot** — secondary fight happening at the same time.
- **Dark monochrome** — dead hero with respawn countdown.

## Controls

- **Left-click a tile** — switch Deadlock camera to that player.
- **Right-click a tile** — dismiss alerts on that slot for 15 seconds.
- **Enter** — retry an interrupted feed.
- **Settings** — Alerts (`Escalate` / `Never Interrupt`, alert sounds), Hotkeys (global keyboard / `Mouse3–5`), Graphics (`Full / Balanced / Low`, FPS cap), and Dev (offline `.dem` replay, FPS counter).
