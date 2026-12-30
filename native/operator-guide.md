# Deadlock Multiviewer — Quick Guide

## Setup

1. Launch **Deadlock Multiviewer** (first launch builds the Midtown map cache automatically in ~1–2 minutes).
2. Click **Setup Bridge** in the top bar (or **Settings → General → Install**) to install `Deadlock-Mod`.
3. Add `-condebug` to Deadlock's Steam launch options so Multiviewer attaches automatically (or paste a Match ID in the top bar and press `Enter`).
4. Start Deadlock and spectate any live match — works best on a second monitor, where it alerts you right before off-camera fights break out.
5. Optionally bind global hotkeys in **Settings → Hotkeys** (unbound by default; click `×` on the header pill to dismiss it).

> Close Multiviewer before updating Deadlock in Steam.

## Tile States

- **Cyan (`LIVE`)** — camera currently shown in Deadlock.
- **Amber → Gold (`CUE`)** — recommended off-camera fight. Plays your alert sound once when it hits gold and clears automatically when you switch.
- **Small amber dot** — secondary fight happening at the same time.
- **Dark monochrome** — dead hero with respawn countdown.

## Controls

- **Left-click a tile** — switch Deadlock camera to that player without stealing focus from Borderless Windowed Deadlock (single or double click in **Settings → General**).
- **Right-click a tile** — dismiss alerts on that slot for 15 seconds.
- **Enter** — retry an interrupted feed.
- **Settings** — General (1-click `Deadlock Mod` install/repair/update/remove, `Click to Switch`, `Always on Top`, `-condebug` status, `App Updates`), Alerts (`Alert Types`, `Escalate` / `Never Interrupt`, alert sounds & volume slider), Hotkeys (global keyboard / `Mouse3–5`), Graphics (`Full / Balanced / Low`, FPS cap, resolution, bloom, particles, draw distance), and Dev (offline `.dem` replay, FPS counter, session logs).
