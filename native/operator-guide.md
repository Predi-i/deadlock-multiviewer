# Deadlock Multiviewer

Sign in to Steam on the same Windows account with Deadlock installed. Open `DeadlockMultiviewer.exe` with the `assets` folder beside it.

Close Multiviewer before updating or switching your Deadlock installation. If Steam already updated Deadlock while Multiviewer was open, restart Multiviewer before loading another match or replay. Particle files use one mounted set per process; reopening a match does not reload the installed files.

1. Click **Match ID** or press Tab to focus the field.
2. Type or paste the numeric ID of an active Deadlock match, or paste its Valve SourceTV link.
3. Press Enter to search. The status below the field reports the result.

The window opens maximized. The twelve cameras fill in as the broadcast provides the roster. Hidden King is on the left and Archmother is on the right. To open another match, replace the ID and press Enter. To retry a stalled broadcast, focus the field and press Enter with the same ID.

After Steam supplies a SourceTV address, retries for the selected match reuse that address. You can paste a replacement SourceTV link for the same match if you receive one. A Steam timeout occurs during address lookup. A Valve SourceTV error with an HTTP status occurs after address lookup. HTTP 404 on `/sync` means the relay has no usable stream at that address at the time of the request. A lobby's public visibility setting controls discoverability.

When Deadlock launches with `-condebug`, Multiviewer can reuse the SourceTV address the game logged for the entered match ID. To follow the current Watch match automatically, launch `DeadlockMultiviewer.exe --follow-watch` and open a match in Deadlock's Watch menu with your usual Steam account. To open another stream manually, paste its Valve SourceTV link into Multiviewer or launch with `--broadcast-url "<url>"`. These paths require an available SourceTV stream.

For the camera cue, run the Multiviewer Panorama bridge in the Deadlock spectator client and watch the same live match in both apps. The blue **LIVE** badge is the current Deadlock camera. A single amber bar counts down to the recommended switch; when the frame turns red, double-click that tile to switch. The cue goes away once the window passes or the camera is confirmed live. Without matching live clocks, there is no countdown. Local rehearsal does not simulate a live cue.

See [Build and release](../docs/build-and-release.md) for diagnostic replay and benchmark options.
