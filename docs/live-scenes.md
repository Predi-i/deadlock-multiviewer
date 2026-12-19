# Live Scenes trial

Use a private spectator session. One observer controls the game and graphics.
The normal executable keeps its existing behavior. The opt-in launcher starts
Observer Live.exe with DM_LIVE_SCENES_LOG pointing to a fresh local JSONL
file, opens a movable status strip and leaves the game's controls alone.

## Run one match

1. Close other viewer copies so only one process owns the local bridge.
   Join a live match in Deadlock spectator mode with the existing Panorama
   bridge active. Use a borderless or windowed game. Select a living player.
2. Launch Live Scenes, enter the same match ID in the viewer and press Enter.
   Leave the viewer running. A recent spectator clock and a single unambiguous
   hero are required. The initial buffer can take several SourceTV fragments.
3. Check the match ID against the client, the team, hero and clock. Click
   **Confirm match** only if they agree. The bridge does not attest the ID.
   Confirm again after a source change. Pause Scenes ends the confirmation.
4. Switch once to a living opponent in the game and check the new camera
   on the strip. Return to the game and run a normal match. Manual selection
   is authoritative. Never select a hero solely because an alert appeared.
   A double click in the live grid remains a real manual game command.
5. The strip can be dragged by the text. Do not minimize the viewer.
   If a game hides the strip, use a windowed game or the optional phone.
   Keep the desktop, QR and forecast off the broadcast. Verify the capture
   source separately before any production session.

HOLD shows the current camera. WAIT is a tentative forecast, GET READY is a
scheduled preparation and HOLD T1 keeps an objective shot. Only the gold
SWITCH is an actionable suggestion. Its window is at most two seconds, even
if the earlier notice allowed more time. The number refers to a viewer tile,
not a keyboard key. There is no global shortcut or automatic cut.

## Optional phone

Use a trusted private network shared with the computer. Choose the phone
button and the correct local IPv4 address, then enable the QR and scan it.
This explicitly starts an HTTP listener on that interface until stopped or
the launcher exits. The temporary link is private and unencrypted. Keep it
off stream. It serves the status line only, with no command endpoint, video,
match ID or log access. Leave the phone page visible. Closing the QR window
stops the listener. Use Hide QR to keep it running. No firewall changes are
made. If the LAN blocks the connection, use the PC strip.

For a local deployment put tools/live_scenes.py next to Observer Live.exe
and its assets directory. Use Python with Tk. Segno 1.6.6 in phone_lib or
on the Python path is optional for QR. Run the launcher with pythonw on
Windows. No network service is started by the companion in strip-only mode.

## Verification and limits

The decoder seals observations at 64 Hz. The live planner requires the
actual spectator clock and eight samples of history. Confirmed prefixes of
79, 67, 55 or 39 quarter-second intervals are scored with an eight-tick
reserve. A three-second projection reuses the same cutoff and scores a
complete 67, 55 or 39 interval horizon, respectively. The shortest original
prefix permits only the current decision. No extrapolation across packet
gaps. Lane pressure uses serializer-identified Guardians. The same pacing
and offer budget apply as in the local trial. Missing data, stale clocks
and camera changes clear current recommendations. No new bridge commands.

Live Sessions contains one private log per launch, capped at 100,000 rows.
It tracks current and proposed slots, sample time, verified lead, interruptions
and remaining offer time. A heartbeat is written approximately every 200 ms
when unchanged. The companion rejects stale records after 600 ms and
expires a switch sooner if its remaining time runs out. The log describes
the game observer, not OBS Program, and cannot establish audience benefit.
Note game times of bad suggestions or missed moments. Preserve the log for
comparison. Closing the viewer stops the strip and any optional listener.

Run cargo test --bins from native. Set DM_MIX_COLLISION to the Midtown
collision file and run cargo test --bins recorded_source_tv_decodes_in_bursts
-- --ignored --nocapture. The recorded relay test simulates spectator clocks
and checks pacing inputs, confirmation and reconnection. Run
python -B tools/test_live_scenes.py from the repository root for the strip
and loopback HTTP tests. None of these substitutes for a connected rehearsal.
