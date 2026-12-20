# Desk · local replay controls

Choose **Open replay…**, select a recording and initial camera, then press **Play replay**. Select Scenes for
recent contact on other cameras. Use **Desk** or **F2** with the window focused
and no active input field. **Setup**, **F2** or **Escape** restores the toolbar.
The change lasts for this session. It preserves the camera and current policy.

| Area | Meaning |
|---|---|
| Left | Locally selected replay camera and hero. Recent hits refer to this view. |
| Centre | A camera action or a playback status. **Space to switch** names one optional camera. The number in seconds is the remaining decision window. |
| Right | A second angle with recent contact when available in Scenes. The named hero owns the camera and may be watching another pair. Otherwise this area explains manual selection. |

Double-click a tile to select it manually. A double-click has a 380 ms
inter-click limit. Press Space once to take the displayed suggestion in Desk.
Ignoring an offer leaves the selection alone. No automatic return follows.
The normal setup screen contains stats estimates and the remaining controls.

Replay offers expire at the earlier of two wall-clock seconds and 128 game
ticks from the planner sample. Availability or clock loss can cancel them
sooner. A simulated feed lead of 20 seconds is the data available to the
planner. Only the remaining decision window is available to the operator.
No global hotkey is registered. Space never commands the game or OBS.

In Scenes, **Standby** names a possible next replay angle, not a cut.
**Hold replay POV / T1** means keep the currently selected replay camera on the push;
the separate **Possible next POV** is tentative. Space is inactive until
**Space to switch** appears. Some offers are
immediate. See [Scenes replay timing](observer-standby.md).

**Possible switch** is a softer three-second forecast. Keep the current
camera and wait for gold. It can disappear, turn into a longer hold, or
give way to a different angle. Space never accepts a forecast.

## Reproducible checks

Run `cargo test --bins` from native. The two tests containing `desk_view_`
exercise F2, Escape, repeat suppression, hidden fields, invalid roster,
target identity, input focus, window focus and switching to a live source.
Use the [rehearsal notes](observer-session.md) for recording requirements.
For a fixed Mix control, start 144508467.dem at tick 19361, end 24481,
camera 10. Let the recording run without taking a suggestion. The first
three targets should be 9, 3 and 4. A manual selection changes subsequent
recommendations. These checks do not establish human response times.
