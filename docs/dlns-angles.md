# DLNS #68 · camera shadow test

[Input and alignment](dlns-68.md) · [broadcast](https://www.youtube.com/watch?v=ScIu38-FlC8). Local checkout with WIP, alerts.rs SHA256 0af5589c79f25ca307e3a82c447fffe83d4e79f73c0757ec3d65989b8acf73ed. Preserve the same local source for replication. No display or alert settings changed.

| Simulated intervention | Offers | Pair ≥1 s / 253 | Review / 8 | Any active pair, seconds |
|---|---:|---:|---:|---:|
| Recorded selection | — | 96 | 0 | 2079.25 |
| Old red cues | 213 | 123 | 1 | 2182 |
| Rerank those cues | 140 | 112 | 2 | 2278.75 |
| Red plus quiet gaps | 408 | 127 | 4 | 2609.25 |
| Independent search | 681 | 140 | 7 | 3467.25 |

**Decision.** Keep red timing as baseline. Test quiet opportunities as optional preview only. Extra offers gained six death windows and lost two ([first](https://www.youtube.com/watch?v=ScIu38-FlC8&t=18642s), [second](https://www.youtube.com/watch?v=ScIu38-FlC8&t=19536s)). Independent search overuses cuts. Require a second production for validation.

- Geometry uses the local 2,204,191-triangle DLC2, native hero offsets, duck, zoom and zipline flags, shoulder sweep and aim. No camera history, cable proximity correction, dynamic obstructions or spectator overrides. Five samples per body at 0.23, 0.55 and 0.76 m plus two lateral offsets. Require two clear points within a 63° vertical 16:9 frustum and centre within 25 m. Assume the active camera owner appears. These are geometric opportunities. Neither actual composition nor OBS program is known.
- Sample every 16 ticks. Death coverage requires at least four of the last 12 bins strictly before death minus 32 ticks with both participants framed. Allow gaps in contact. Require known recorded slots in all 12 bins (253/348). The eight previously flagged examples include a double 3.84 s apart. Any active pair counts known samples (42,683/49,564) with cross-team damage within half a second and simultaneous framing. Across 477 detected slot changes with gaps ≤2 s, holding the new vs previous slot for 4 s improved this measure 213 times, tied 207 and lost 57.
- Native red phases use 20 s lead and recorded selections. Take the lowest new red slot on simultaneous onsets. Simulate 1 s reaction then hold up to 4 s, releasing on death. Return to the recorded path, without feeding simulated choices back. Offers are neither actual cuts nor net switches. Independent search rewards the strongest simultaneously visible exchange per bin (0.45 plus three times damage as a fraction of recipient HP maximum, capped at one). Require four points of improvement over eight bins. No killer ID or winner bonus. Future survival and combat can still leak outcomes.
- At the same 213 triggers reranking kept 83 suggestions, changed 57 and suppressed 73. On 178 complete four-second windows, active pair time rose from 383 to 470.25 s. In the last 1.5 s outside the scoring input (190 complete tails), 158 vs 157.75 s. Optimizing imminent contact alone has little persistence. Quiet supplements require two seconds of stable selection, no current contact through the three-second forecast, no nearby tracked objective, and ≥6 points over 12 bins. Red cues preempt them.
- At approximately −0.5 s, 72/109 nearby third POVs frame at least one endpoint (68/73 at 53°/73°, 76/70 with one/three clear points). 31 frame both. Of 37 framing neither, seven overlap Walker (4), Patron (2) or Urn (1), none MidBoss. Five have slot gaps and two weak HUD, leaving 25 after all exclusions. Of those, 19 have some active pair in the preceding window. Six warrant review. Third POVs frame both at −1 s on 194/348 deaths but only 64 have one continuous two-second third view ending near −0.5 s. Avoid hard economy vetoes. Only three kills came from teams ≥50k behind.
- Objective proxies use HP decline within 20 m or Urn/carrier within 12 m, dilated ±2 s. HUD compares bottom keycap gradients against alternating 30 s blocks. Median <0.20 signals uncertainty. Neither test classifies free camera, replays or graphics.
- The previous 41 nonlethal intervals were unavailable individually. Require ≥2 s with selected player inactive or no enemy or PvP endpoint within 16 m, plus a victim >30 m away receiving ≥400 and ≥20% max HP over ±2 s. Pick the midpoint's strongest recipient and main exchange partner. Exclude deaths within ±6 s whose victim is within 16 m at midpoint. 32/44 remain (50 at 300/15%, 20 at 500/25%). One Walker, three Urn, three gap flags, zero weak HUD. 18 stable unflagged intervals have ≥2 s of pair visibility on one alternative. Recorded, old and supplemented paths capture 0, 5 and 35 seconds there. This subset selects for remote fights by design. [Example from prior report](https://www.youtube.com/watch?v=ScIu38-FlC8&t=23350s) has a gap nearby. Count windows, not unique fights.

## Reproduce

Follow the previous checkpoint with output folder `$root/rerun`. Use a fresh scratch directory `$work`, the local native WIP and dependencies, NumPy, pandas, SciPy and embreex 4.4.0.post1. Run from repository root in PowerShell.

```powershell
$mesh = (Resolve-Path native/assets/cache/dl_midtown/collision.bin).Path
node tools/dlns-hits.mjs $root @ids
python tools/dlns_probe.py $work
cargo build --release --manifest-path "$work/probe/native/Cargo.toml"
foreach ($id in $ids) {
    & "$work/probe/native/target/release/dlns-probe.exe" $id $root $work $mesh
}
python tools/dlns_views.py $root $work $mesh
python tools/dlns_hud.py $root $work
python tools/dlns_compare.py $root $work
python -m unittest discover -s tools -p 'test_dlns*.py'
```

CSV outputs in scratch use VOD seconds and one-based lobby slots (0 unknown). See events for death windows, pressure for all threshold variants, switches for recorded changes, proposals for simulations, paired for matched triggers and rolls for latency sensitivity (quarter-second counts).
