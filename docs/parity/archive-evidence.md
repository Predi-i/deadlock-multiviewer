# A05 authored asset inventory: 6912 → 6913

The unchanged historical report was compared by canonical uncompiled resource key against the installed 6913/11337474 mounts. The build references are Tracking `74d348a4` and `f01138fa`. The independently checked local proof manifest has SHA-256 `f4521801ad86ba75b6eb64ec72d1c31d533a0e82b0a6afa2d7c7f36e99582b34`.

| Mount | Exact particle definitions | Compiled VData keys and corresponding tracked text |
| --- | ---: | ---: |
| Citadel | 18,022 | 95 |
| Core | 57 | 18 |
| Midtown | 0 | 0 |

All 18,079 keys and IDs reconcile without an addition, removal, ambiguous ID or particle-path shadow. All 14,116 enabled child edges resolve; in these snapshots they connect Citadel definitions to Citadel definitions. The historical per-root counts for all 237 operator classes reproduce both against all mounted roots and against the 834 historically observed roots. Those roots have 1,454,216 recorded starts; Core-only roots were not among them. Core and Citadel Tracking archive listings match their mounted CRC/length records for these resource families, and the 113 VData text paths did not change across the two pinned builds. This uses directory trees and entry metadata, not full-file byte identity for every asset.

Controls cover add, remove, rename-as-add/remove and hash collision, with malformed directory and duplicate input controls. For a fresh Core/Midtown audit, set `DM_A05_MOUNTED_AUX` to a new scratch output and run `cargo test --offline --locked --bins mounted_auxiliary_graph_inventory -- --ignored --nocapture` from `native` in an authorized test slot. Retain the prior Citadel inventory or regenerate it separately. The pinned comparison script in the proof directory joins both manifests to the old report and Tracking stamps.

This certifies the inventory only. The particle runtime's ID lookup is still primarily Citadel. The audited Core files can be opened by canonical path but have no recorded Core-only runtime-root or rendered proof. Midtown is the named mount for this audit, not a fallback for unidentified replay maps.
