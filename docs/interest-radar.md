# Interest Radar & Dark Cockpit Spotlight

Deadlock Multiviewer receives Valve SourceTV broadcast fragments **19–25 seconds ahead** of the in-game spectator client (`rtdelay ≈ 22.7s`). Instead of surfacing noisy frame-by-frame alerts, it uses that full lookahead window to run a causal **Event/Story Interest Radar** paired with a low-cognitive-load **Dark Cockpit Spotlight** UI.

---

## 1. Architecture Overview

1. **Single-Decoder 4 Hz Observation Ring (`native/src/dlns/live.rs`, `ingest.rs`)**
   - Runs directly on the existing SourceTV/demo decode worker (zero second decoder).
   - Seals 4 Hz (`16`-tick) `Observation` bins into a rolling 45-second ring buffer (no 79-bin / 19.75s truncation or discrete horizon depth cliffs).
   - Captures:
     - **3D BVH Frustum Visibility (`geometry.rs`)**: 5-ray hero visibility matrix against the Midtown static BVH (`framed[cam][slot]`, `active[slot]`).
     - **PvP Combat Events**: Uncapped HP-fraction damage hits (`damage / max_hp`) and sealed kills.
     - **Live Source 2 Signals**: Ultimate cast rising edges (`ult_active` / `EffectKind::Ultimate`), in-combat low-HP duels (`<25% HP` + `in_combat`), parries (`parried_by`), Mid Boss pit engagement/contest (`|Δy| ≤ 6.5m`, `r ≤ 18m` + HP drop), and contested Soul Urn fights.

2. **Causal Episode Clustering (`native/src/dlns/radar.rs`)**
   - Scans `[now - 3.0s .. now + 22.0s]` at 4 Hz.
   - Merges PvP hits, kills, and objective engagements into connected fight episodes whenever any participant was active within `3.5s` (`14` bins).
   - Tracks per-bin active combat masks (`bin_actors[b]`) and last-alive kill visibility bins (`kill_vis_bin`), avoiding both the death-tick visibility off-by-one and the diagonal self-visibility trap (`framed[c][c] == true`).

3. **Transparent `InterestScore`**
   ```text
   score = kill_score(45 + 25*(kills-1))
         + 32 * ln(1 + total_dmg_pct)
         + size_score(Solo1v1=4, Skirmish=8, Teamfight=14+2*(n-5), Objective=12)
         + min(10, 1.2 * hit_bins)
         + live_hooks(MidBoss=+55, Urn=+28, Ults=+12*min(3), LowHP=+8*min(1.5), Parry=+6*min(2))
   ```

4. **Observer-Aware Suppression & Two Modes**
   - Measures immediate (`±2.0s`) and near-window (`-2.0s..+4.0s`) combat on the observer's current camera (`DeadlockBridge` or demo POV).
   - **Balanced (default):** Suppresses ordinary fights when the observer is busy; allows **Major Escalation** (multi-kills, `5+` player teamfight kills, or contested Mid Boss) over light poke (`<35%` HP, `0` kills).
   - **Calm 0% (Settings toggle):** Lowers escalation threshold to `0.22` (`0.0%` active-fight interruption rate across all 18 DLNS matches).

5. **Best Surviving Camera Selection & Calm 2-Phase Lifecycle**
   - Scores every non-current camera on kill framing (`+36` next kill, `+22` subsequent, `+10` both killer & victim, `+8` killer POV), proportional post-kill survival penalty (`-24` if the camera dies within `2.0s`), and continuous combat coverage (`1.35×` bonus when framing both teams).
   - Transitions calmly `Idle → HeadsUp (0%..65%) → Prime (65%..100%) → Active (100% hold)` with a locked camera in `Prime`/`Active`, instant auto-resolve when the observer switches to the cue or frames the fight, and a `9.0s` cooldown (`3.0s` idle-kill bypass).

---

## 2. Benchmark Results (18 Real DLNS Matches)

Evaluated causally on 18 Deadlock Night Shift broadcasts (6 development + 12 blind held-out matches) and verified directly in Rust via `cargo test -- --ignored verify_rust_radar_on_18_dlns_matches`:

| Metric | Legacy Policy | **Interest Radar (Balanced)** | **Interest Radar (Calm 0%)** |
| --- | ---: | ---: | ---: |
| Cues / match | 37.89 | **15.78 – 15.94** | **15.28** |
| Active-fight interruptions | 53.4% | **8.7% – 8.8%** | **0.0%** |
| Precision (`kill` or `≥50% HP`) | 89.7% | **98.9% – 99.0%** | **98.9%** |
| Empty / weak cue rate | 10.3% | **1.0%** | **1.1%** |
| Median advance warning | 0.25 s | **3.00 s** | **3.00 s** |
| Idle missed kills caught | 52.3% (56/107) | **83.2% (89/107)** | **82.2% (88/107)** |
| — Solo 1v1 idle kills caught | 50.0% (4/8) | **100.0% (8/8)** | **100.0% (8/8)** |
| — Skirmish (3–4p) idle kills | 56.7% (17/30) | **93.3% (28/30)** | **90.0% (27/30)** |
| Closed-loop net kills (`R = 2.5s`) | `+3` (prod) / `+77` (+preview) | **`+96`** (`+100/-4`) | **`+86`** (`+87/-1`) |
| Closed-loop net kills (`R = 3.5s`) | `+2` (prod) / `+70` (+preview) | **`+80`** (`+84/-4`) | **`+71`** (`+72/-1`) |

Lead sensitivity across `16s`, `20s`, and `24s` stays on a flat plateau (`16.1 / 15.9 / 15.8` cues/match, `85.0% / 83.2% / 83.2%` idle missed kill recall, `3.00s` median warning).

---

## 3. Dark Cockpit Spotlight UI

- **Two semantic colors only:** Ice-Cyan `#7DD3FC` (`LIVE`) and Luminous Amber-Gold `#FFB020 → #FFD166` (`CUE`).
- **Selective dimming scrim:** Non-featured tiles smoothly dim (`16%` in `HeadsUp`, `34%` in `Prime`/`Active`, `58%` for dead heroes) so the eye locks onto the bright un-dimmed `CUE` and `LIVE` tiles with zero blinking or visual clutter.
- **Zero layout jitter:** Fixed `3px` tile frame borders prevent 3D viewport resizes when cues activate or clear.
- **Single-click switching + hotkeys:** Left-click tile (optional double-click guard), `Space` to jump to active cue, Right-click or `Esc` to dismiss (`15s`), `F1–F12` / `1–6` for direct slot selection.
- **Built-in Phone Companion:** Native Rust HTTP server (`Phone` button or `--phone`) serving a responsive Dark Cockpit mirror with tap-to-jump, `DISMISS`, `CUES ON/OFF`, and subtle mobile haptic pulse on `Prime`.
