# Deadlock Multiviewer — Agent Rules

## Verification: Tests and Logic Only (No Eyeballing)

- **Strictly forbidden**: Agents must NEVER inspect screenshots or image crops "by eye" to judge, approve, or declare rendering, geometry, UV mapping, lightmaps, culling, materials, shaders, or UI free of defects.
- **No subjective visual sign-off**: Never claim "looks clean", "visually identical", or "no visible artifacts" based on looking at a rendered image.
- **Verify strictly through automated tests and deterministic logic**:
  - Geometry, mesh decoding, and LOD/simplification changes must be verified by automated tests checking exact mathematical invariants on both adversarial synthetic cases (UV0 seams, lightmap UV1 chart splits, coplanar trim-sheet UV folds, open borders) and real map VPK models:
    - Zero triangles bridging disjoint original UV/topology connected components.
    - Bounded UV0 and lightmap UV1 edge density (`|dUV| / |dPos|`) against original geometry.
    - Preserved surface area, open borders, and per-axis AABB bounds (zero holes or dropped architectural trims).
  - Culling, PVS, and indirect-draw coalescing changes must be verified by unit tests against reference frustum/range logic.
  - Performance and memory claims must come from programmatic benchmark output (`--benchmark` JSON, profiler metrics, cache sizes), not estimates.
- **Screenshots belong to the user**:
  - Only capture screenshots when explicitly requested by the user (or when a benchmark run outputs one for the user).
  - Never delete screenshots or temporary captures that the user may still be inspecting until the user explicitly confirms they are no longer needed.

## Build & Testing

- Run `cargo test --bins` in `native/` after any Rust change.
- Use plain `cargo build --release` for release builds (do not pass ad-hoc `--config` profile overrides that duplicate target artifacts).
- Do not change map cache versions, default user-facing settings, or wire formats without explicit user approval.
