# Investigation notes

## Secondary game camera and HUD probe

The first experiment used Deadlock's local sandbox, Source 2 console entities and a small packed test map. The goal was to get a second rendered view from the same game client and eventually display several such views in a UI panel.

1. `ent_setname probe_bot` named a target player entity. `ent_find probe_bot` confirmed its class and entity index.
2. `ent_create point_camera targetname probe_cam` produced a `point_camera` whose target name was blank in that run. Looking up the class exposed its index. `ent_setname probe_cam <entity-index>` assigned the actual name.
3. `ent_fire probe_cam SetParent probe_bot` followed the bot's location in the sandbox. Entity debug text confirmed the named camera's coordinates changed when the bot moved. This established entity attachment, with no evidence of an independent rendered image or perfect aim tracking.
4. A console-created `func_monitor` existed but reported a missing model at precache. In `spectator_camera_probe`, the packed test map, both named entities were present. The I/O overlay showed `SetCamera` and `Enable` requests targeting the monitor. The resulting scene did not show a camera image. `mat_print_procedural_textures FuncMonitorTexture` produced no console output during the probe.
5. The map VPK loaded successfully. A Panorama world-view panel connected to that camera and a render-target texture readable by UI were not established. The probe did not determine whether another Source 2 route can provide a useful secondary view.

A private test map can validate entity I/O. Bringing the experiment to an ordinary tournament match also requires a working client renderer path there. Director currently uses neither the probe map nor a UI VPK. It gets match state from the spectator broadcast and issues standard spectator commands through the game's keyboard bindings.

## Early reconstruction and repairs

The first browser and native previews reused simplified worldnodes or the map's physics mesh. Projected brick, paving, grass and stone made that stage readable during initial development, but produced widespread repeated brick, coarse terrain and incorrect openings. Several worldnode faces were lost or distorted during aggressive geometry simplification. Camera collision geometry describes solid constraints and can differ from the visible stage. The authored visual map plus separate camera mesh resolved that architecture problem.

The first glTF passes still had color and light errors. Material assignments, vertex paint, UV layout, mirrored transforms and a missing baked lightmap needed separate treatment. The test notes include malformed base lighting, grass layers dominated by a different exported channel, overly bright foliage and unstable overlays. The production extraction remaps actual material and lightmap attributes, shares GPU atlases and keeps decals depth-biased. See [asset extraction](game-assets.md) for what the export retains and [Rendering](rendering.md) for differences from the official client.

Early animated models showed large stretched sections, especially on high-joint-count heroes such as Abrams. Trimming a palette globally and treating simulation-era cloth like ordinary animated bones caused distortions. The current preparation partitions by the joints used by each triangle set, preserves rest pose and anchors affected cloth. Keeping authored root orientation while removing external locomotion from clip translation corrected a separate heading issue. Recorded Holliday zipline playback was verified after routing travel along the extracted authored path.

Quality could only be assessed after the entire scene and twelve rigs loaded. Subsequent screenshot and benchmark paths wait for both readiness and warm-up. The documented frame rates come from the packaged viewer rather than the UI during startup.

## Why the current UI draws previews and cuts the game

The SourceTV broadcast provides enough state to frame a useful preview of all players and flag combat. Its available packets demonstrate positions, look angles and shooting. Rendering twelve official spectator clients would multiply load and would require independently available spectator sessions. A shared preview scene is lighter and can leverage the observed source lead. Keeping the ordinary spectator client for program video supplies the exact game render and lets a tournament fall back to manual cuts if feed conditions degrade.
