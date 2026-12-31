# Interest Radar

Deadlock Multiviewer receives Valve SourceTV fragments **19–25 seconds ahead** of the in-game spectator client (`rtdelay ≈ 22.7s`). It uses that buffer to cluster upcoming combat episodes and surface only off-camera fights worth switching to.

## Pipeline

1. **4 Hz Observation Ring (`native/src/dlns/live.rs`, `ingest.rs`)**
   - Runs directly on the SourceTV / demo decode worker (single decoder).
   - Seals 4 Hz (`16`-tick) `Observation` bins into a rolling 45-second ring buffer.
   - Captures:
     - **3D BVH visibility (`geometry.rs`)**: 5-ray hero frustum checks against Midtown collision geometry (supports 6v6 and 3v3 Street Brawl).
     - **PvP combat**: uncapped HP-fraction hits (`damage / max_hp`), 1.5s burst peaks, and sealed kills.
     - **Live Source 2 signals**: distinct-player ultimates, low-HP duels & turnarounds (`<25% HP`), PvP parries (`parried_by`) and Spellbreaker reflects (`ReflectedAbility`), contested Soul Urns, Weakened Patron attacks, contested Walkers / Phase-1 Patron, and (when enabled in Settings) contested Mid Boss pit fights and Rejuvenator drops.

2. **Causal Episode Clustering & Scoring (`native/src/dlns/radar.rs`)**
   - Scans `[now - 3.0s .. now + 22.0s]` at 4 Hz, merging connected hits/kills/parries/objectives with a `4.0s` (`16`-bin) gap.
   - Scores episodes from kills, single-player multikill streaks, `ln(1 + total_dmg)`, 1.5s burst DPS, fight size, duration, and objective/clutch hooks.
   - Assigns concise tags: `BOSS`, `PATRON`, `URN`, `1v1`, `TEAM`, `KILL`, `ULT`, `FIGHT`.
   - Category toggles in `Settings → Alerts → Alert Types` (`Fights`, `Urn`, `Patron` on by default; `Mid Boss` off by default).

3. **Observer Continuity & Anti-Ping-Pong**
   - **Mid-fight lull continuity**: checks the 22s lookahead episodes on the observer's current camera so a 3–4s reload/cover pause inside a real fight (proven prior damage + imminent continuation/kill) does not falsely flip the camera to idle.
   - **Post-switch dwell**: after accepting a cue or switching into an active fight, enforces a 6-second calm dwell (0s when manually scanning idle cameras).
   - **Bounce guard**: blocks `A → B → A` bounce-backs to a just-left fight for 15 seconds unless an emergency objective (Rejuvenator / Mid Boss / Patron) or multi-kill erupts.
   - **Two live-fight modes** (`Settings → Alerts → During Live Fights`):
     - **Escalate (Balanced)**: interrupts light poke (`<35%` HP, 0 kills) only for major fights or objectives.
     - **Never Interrupt (Calm)**: `0.0%` active-fight interruption rate.

4. **Camera Selection & Lifecycle**
   - Picks the best surviving camera using 3D BVH framing (kill framing, parry pair / defender POV, turnaround & streak killer POV, facing-attacker preference, and post-kill survival penalty).
   - Transitions `HeadsUp (0%..65%) → Prime (65%..100%, plays alert sound once) → Active (100% hold)` with monotonic progress and instant auto-resolve when the observer switches onto the fight.

## 18-Match DLNS Benchmark

Evaluated causally on 18 Deadlock Night Shift broadcasts (6 development + 12 held-out matches). This offline dataset validates the core PvP damage, kill, and 3D visibility scoring; live Source 2 hooks (parry, ultimates, Mid Boss / Rejuvenator, Patron, Urn) are covered by unit tests in `native/src/dlns/radar.rs`:

```powershell
$env:DM_DLNS_FIXTURES = "<path-to-18-match-fixtures>"
cargo test --locked --manifest-path native/Cargo.toml -- verify_rust_radar_on_18_dlns_matches --ignored --nocapture
```

| Mode | Cues / match | Interrupts | Precision | Median warning | Idle-missed kills caught | Closed-loop rapid `≤8s` | Closed-loop bounce `≤18s` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **Escalate (Balanced)** | 13.33 | 7.5% | 99.2% | 3.00 s | 78.9% (86/109) | 0.33 / match | 0.39 / match |
| **Never Interrupt (Calm)** | 12.67 | 0.0% | 99.1% | 2.75 s | 75.2% (82/109) | 0.28 / match | 0.39 / match |
