# Deadlock Director

Open `DeadlockDirector.exe`. Keep the `assets` folder next to it. The rehearsal starts with recorded match data so you can check the display without a live match.

## Set up the booth

1. In Deadlock, spectate the match. In Director, paste the same Match ID and choose **Connect**. Wait for **Live signal** and check the connected ID and all twelve player slots against the game's top bar.
2. Keep the game client in windowed or borderless mode on the broadcast display. Add the game window as a Game Capture source in OBS. Put Director on the operator's display.
3. Open **Game setup** in Director and copy the camera bindings. Paste the copied line into the game console. Alternatively, use the included `spectator.cfg`. The file uses F1–F5, Home, F8–F12 and Insert in Deadlock. Use an observer profile if those keys already serve another purpose.
4. With the actual match open, test all twelve slots against the in-game top bar. Start with F1 for the first Amber player and F8 for the first Sapphire player. Keep the Deadlock console closed during cuts.
5. After verifying the match and bindings, select **Enable cuts**. Selecting a tile changes the preview. **Cut to preview** requests the game camera switch, which you can confirm on the OBS monitor. Windows brings the game to the foreground to issue the shortcut.

## While on air

- **F1–F12** or **Left/Right** select a preview when Director has focus. **Enter** cuts when enabled. **Tab** toggles the large preview and **Space** pauses or resumes.
- The grid starts in **Full rate**, with all twelve previews updated on each frame. **Balanced** and **Economy** spread updates across frames to leave more GPU time for the game or OBS. **Single view** loads the detailed Midtown scene and renders one high-resolution preview.
- The fight indicator highlights proximity or a health drop. **− / +** adjust the HP threshold. Tracers show reported gunfire. The player caption shows firing or the name of the last reported ability briefly.
- When a player dies, their camera stays at the death location for up to five seconds, then looks at the team's respawn room. The camera follows the player again as soon as the replay reports them alive.
- If Director displays **Signal lost**, use Deadlock's spectator controls directly. Select **Connect** to rejoin and verify the source before re-enabling cuts.

## Rehearse on the tournament network

Confirm that the match's SourceTV relay resolves, that the selected player matches the larger broadcast image, and that your graphics card leaves enough headroom with OBS actively recording. Compare several identical events against the observer screen to measure the preview lead. The live data service and game relay determine when the preview arrives.

Director renders Midtown's visible geometry, original material textures and authored baked lighting. The grid batches the map with a simplified shading pass. Single view uses the detailed material set. Hero previews use the original skeletons and available movement clips. The shoulder camera tries alternate positions in tight spaces and switches to eye height if neither shoulder has space. The Deadlock client provides the broadcast picture, including the full ability effects.
