# Deadlock Multiviewer — Operator Guide

## First-Time Setup

1. Run **Deadlock Multiviewer**. On the first launch it builds the Midtown map cache from your Deadlock install (takes 1–2 minutes, happens once per map patch).
2. Click **Setup Bridge** in the top bar. This installs `Deadlock-Mod` so Multiviewer stays synced with your in-game camera and match clock. If Deadlock is already open, restart it once.
3. Add `-condebug` to Deadlock's Steam launch options so Multiviewer attaches to whichever match you spectate automatically. *(You can also paste a Match ID into the top bar and press `Enter`.)*
4. Put Multiviewer on your second monitor, open Deadlock, and spectate any live match in Watch to try it out.

> Close Multiviewer before updating Deadlock in Steam so Steam doesn't hit locked VPK files.

## Switching Cameras

Each tile has a **`1–12`** badge matching Deadlock's top bar left to right, so your normal in-game spectator keys work as expected. You can also switch from Multiviewer:

- **Click a tile** — switches Deadlock to that player without pulling focus from Borderless Windowed Deadlock *(choose single or double click in **Settings → General**)*.
- **Global hotkeys** — bind **Jump to Alert**, **Previous Camera**, **Dismiss Alert**, or **Toggle Alerts** in **Settings → Hotkeys** (unbound by default; click `×` on the header reminder to hide it). Mouse side buttons (`Mouse4`/`Mouse5`) or `F1–F4` work best since global keys still pass through to Deadlock.
- **Right-click a tile** — mutes alerts on that player for 15 seconds if you don't want to cut there.

## Reading the Grid

- **Blue (`LIVE`)** — the player currently on your Deadlock screen.
- **Yellow → Gold highlight** — an off-camera fight or kill is about to happen. Plays the alert sound once when it turns gold and clears as soon as you switch.
- **Small yellow dot** — a second fight happening at the same time.
- **Greyed out** — dead player with a respawn timer.

If a live stream drops or stalls, press **Enter** (or click **Retry**) to reconnect.

## Settings Worth Knowing

- **General** — install/update/remove `Deadlock-Mod`, single vs. double click, Always on Top, `-condebug` status, and app updates.
- **Alerts** — toggle what triggers alerts (`Fights`, `Urn`, `Patron`; `Mid Boss` is off by default), pick **Escalate** vs. **Never Interrupt** during live fights, and choose a built-in or custom `.mp3`/`.wav` sound.
- **Graphics** — defaults to `Full` at 60 FPS. Switch to `Balanced` or `Low` (or turn off Particles/Bloom) if you want more GPU headroom for Deadlock + OBS.
- **Dev** — open a local `.dem` replay to practice offline, enable **Phone Mirror (LAN)** to tap cameras from a phone on the same Wi-Fi, show the FPS counter, or open session logs.
