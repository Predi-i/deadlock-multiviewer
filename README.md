# Deadlock Director

Deadlock Director is a Windows multiviewer for a tournament observer. It shows twelve independently positioned third-person previews, highlights fights, and lets the operator select a player for the next broadcast cut. OBS captures the official Deadlock spectator client. Director uses that client's spectator bindings to request the cut.

The Windows renderer is written in Rust with Bevy and wgpu. It reads SourceTV telemetry, shares one reconstructed Midtown scene across the previews, and uses the installed game's map and hero assets. The views approximate the original camera, animation and effects. The main broadcast retains the game's own rendering.

- [Operator guide](native/operator-guide.md) covers rehearsal, OBS setup and camera cuts.
- [Project documentation](docs/README.md) covers architecture, extracted match data, asset preparation, rendering, packaging, investigations and measured performance.
- [Build and release](docs/build-and-release.md) lists the dependencies and generated assets needed to build an executable from this source checkout.

The source checkout includes the export tools and asset lookup tables. Build outputs, game archives, generated game assets and recorded telemetry are local inputs and outputs.

Asset preparation uses [Source 2 Viewer](https://s2v.app) ([ValveResourceFormat](https://github.com/ValveResourceFormat/ValveResourceFormat)).
