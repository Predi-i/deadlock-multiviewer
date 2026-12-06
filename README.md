# Deadlock Multiviewer

Deadlock Multiviewer is a Windows spectator display with twelve independent third-person camera previews. Hidden King and Archmother each have six cameras. The grids fill the window and switch to three columns per team on wide displays. Each feed shows its hero's name in the lower-left corner.

With Steam signed in, enter an active Deadlock Match ID and press Enter. Multiviewer gets the broadcast address through the Steam Game Coordinator, then reads SourceTV directly from Valve. The Bevy renderer shares one reconstructed Midtown scene across the previews and uses locally prepared map and hero assets.

- [Operator guide](native/operator-guide.md)
- [Project documentation](docs/README.md)
- [Build and release](docs/build-and-release.md)

The checkout includes export tools and asset lookup tables. Build outputs, game archives, generated game assets and recorded telemetry are local inputs and outputs. Asset preparation uses [Source 2 Viewer](https://s2v.app) ([ValveResourceFormat](https://github.com/ValveResourceFormat/ValveResourceFormat)).
