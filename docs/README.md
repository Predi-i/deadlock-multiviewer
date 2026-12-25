# Project documentation

| Guide | Contents |
| --- | --- |
| [Interest Radar & Dark Cockpit UI](interest-radar.md) | Event/Story Radar math, 18-match DLNS benchmark, Calm 0% vs Balanced modes, and Dark Cockpit Spotlight UX |
| [Architecture and operator flow](architecture.md) | Components, source selection, match timing, live match lookup and camera layout |
| [Expanding the replay renderer](rendering-expansion.md) | Target module boundaries, content catalog, fidelity limits and incremental migration |
| [Replaying ability effects](ability-effects.md) | SourceTV particle signals, reference abilities, scaling, attachment and twelve-camera budgets |
| [Reconstructing hero animation](hero-animation.md) | Authored hero graphs, captured pose recipes, and the playback roadmap |
| [Match capture and telemetry](telemetry.md) | SourceTV fragments, entity state, field names, events, observed coverage, timing measurements and rehearsal format |
| [Game asset extraction](game-assets.md) | Midtown, bake data, hero models and clips, camera collision, ziplines and historical browser viewer |
| [Rendering](rendering.md) | Camera math, animation, GPU material batching, lightmap sharing, effects and quality modes |
| [Build, packaging and release](build-and-release.md) | Dependencies, source layout, executable and asset inputs, CLI flags and packaged acceptance checks |
| [Verification and performance](verification.md) | Verified match and benchmarks, test conditions, tradeoffs and open visual and production checks |
| [Investigation notes](investigations.md) | In-game camera and VPK experiment, earlier reconstruction approaches and reasons for the current design |

Start with the [operator guide](../native/operator-guide.md) if you are setting up an already built booth package. Match IDs in the technical documentation refer to the public observations that were recorded during development.
