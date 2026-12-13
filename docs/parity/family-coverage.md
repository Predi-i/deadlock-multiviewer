# A09 family coverage report

The local A09 family report groups declaration evidence by class and source, authored references by primary and variant hero slot, item, ability/projectile definition and world/neutral object, and the five historical custom visual paths. Unresolved attribution and draw work stays open. It preserves the exact canonical graph keys, repeats each source's build/patch and lists first/last recorded ticks for every observed graph in that source. A graph may be shared by multiple authored definitions; its use in a recording does not mean each definition cast it.

The report reconciles 16 recordings, 1,012 declared classes and 12,862 declarations, 70 projectile-like class declarations, 168 primary plus eight variant hero slots, 173 items, 173 projectile authoring rows, 850 ability definitions, 46 neutral definitions and 44 historic world-object entries. It resolves 18,079 mounted graph keys and 834 observed direct roots with 1,454,216 starts. Observed counts are reconciled per source and per resource, not estimated from the authors' names. Distinct closures count a child only once even if multiple edges target it; direct observed starts are weighted separately. Five missing authored VPCF paths and rows with no exact case or owner evidence are explicit open entries, not zero motion.

## Reproducible anchors

The machine report links these anchors to exact class, authored-slot, object, custom route and source rows. Use the named test plus the locally saved source manifest and bounds; run mounted and native tests only when their test slot is authorized.

| Case | Source and bounds | Test / scope |
| --- | --- | --- |
| Kelvin grenade launches | 115804130, 3740–4232 | `recorded_a04_kelvin_barrel_wire_order_and_full_serials` and the named Kelvin CPU gate; two exact flight lifetimes |
| Holliday barrel | 90433228, 2191–2224 | Same exact source-order test; separate CPU geometry baseline and intermittent open issue are separate |
| Kelvin Ice Path | 115804130, 3841–6440; 35568391, 11523–13665 | `inspect_ice_path_panel_values_in_confirmed_cue_window`; raw type/shape/time, not the native shader |
| Counterspell acquisition | bundled, edge 112533–112535 within decode 112525–112540 | `bundled_status_uses_current_pawns_and_preserves_known_fields`, exact `upgrade_spellbreaker`; inventory, not animation result |
| Five missing neutral GLBs | installed 6913 VPK, controlled paused scene | `mounted_worker_repaints_paused_neutrals_in_grid_and_focus`; not a claim about all live activations |
| Patron shells and core | 118405647, 103681–107520; 141230379, 157441–161280 | `real_tier3_exact_wire_witness`; raw transitions and independent healthless core masks |
| World air vent / effigy | bundled, 111943–114246 | `broadcast_ingests_world_props_and_air_vent_particle_systems`; fan plus at least one of the tested effigy models |
| Geist link | bundled cue 114037, retained until 114246 | `recorded_link_ranges_in_grid_and_focus`; movement and rewind in both CPU views |
| Authored area phases | bundled, 111943–114246 | `recorded_area_phases_reach_shared_batches_without_duplicate_inputs`; exact CPU stages |

For Holliday, the two burn/ready graphs are tied to the barrel and the later burst is world-owned. The original authority transition is a handoff between visual producers, not a transfer between actors. The linked Geist test attests exact CPU ranges and rewind; neutral target identity is documented separately in D+001.

Local evidence is `review-a09-v2` (manifest SHA-256 `2df7de4ae8b0093a3db05abfe931fee487404b47d9216c0447194fd115c0a7e0`). Run its `reconcile-v2.py` with the established local parity A directory; it reads saved manifests/reports rather than replay bodies. The checks reject a specific duplicate owner key, mark a missing exact class open and verify that repeated-child closure weight is not doubled. None of the counts measure GPU, completion of underlying gameplay or visual parity.
