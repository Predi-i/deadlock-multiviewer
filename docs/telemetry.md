# Telemetry & Live Capture

Deadlock Multiviewer decodes Valve's SourceTV HTTP broadcast (`sync`, `/{signup}/start`, `/{fragment}/full`, `/{fragment}/delta`) once per match using the vendored `haste` parser.

## Decoded Signals

| Signal | Source 2 Fields / Messages | Usage |
| --- | --- | --- |
| Roster & seats | `CCitadelPlayerController`: `m_unLobbyPlayerSlot`, `m_PlayerDataGlobal.m_nHeroID`, `m_iTeamNum`, `m_iszPlayerName`, `m_hHeroPawn` | Hidden King (`1–6`) vs Archmother (`7–12`); splits 3v3 Street Brawl into `1–3` and `7–9`, and reorders tiles to match Deadlock's TopBar when `Deadlock-Mod` is connected |
| Position & aim | `CBodyComponent` cell + offset (anchored to `CWorld`), `m_angClientCamera` / `m_angEyeAngles` | 3D actor placement, camera rigs, and 5-ray BVH visibility checks |
| Health & death | `m_PlayerDataGlobal.m_iHealth`, `m_iHealthMax`, `m_flRespawnTime`, `m_lifeState` | Dead monochrome grading, live respawn countdowns, low-HP turnaround scoring |
| Hero poses | `m_SerializePoseRecipeAG2Slots` + `m_SerializePoseRecipeAG2Dynamic` | Native AnimGraph 2 v3 pose evaluation |
| Combat events | Damage (`300`), Hero Killed (`319`), Ability Notify (`338`), Melee Hit (`355`), Important Ability (`365`), Fire Bullets (`450`), Remove Bullet (`466`) | Interest Radar scoring, parry detection, tracers, and combat visuals |
| Particles & projectiles | `ParticleManager` messages + projectile / world entities | Native `.vpcf_c` particle simulation, projectiles, soul orbs, Urn, Rejuvenator, Mid Boss, Walkers, Patron |

## Live Capture & Lead-Time Tools

Both scripts expect a built release binary and Node.js 20+:

```powershell
# Capture raw SourceTV fragments + decoded combat/shots NDJSON
New-Item -ItemType Directory -Force captures | Out-Null
node tools/capture-live.mjs <match-id-or-url> captures/<dir> 12

# Re-decode combat events from an existing capture directory
node tools/capture-live.mjs --decode-combat captures/<dir>

# Trace live deaths and heavy HP drops with UTC timestamps to measure broadcast lead
node tools/live-timing.mjs <match-id>
```

> **Steam GC note:** If Deadlock is already open on the same PC, the game client intercepts Steam Game Coordinator replies for AppID `1422450`. Launch Deadlock with `-condebug` so Multiviewer resolves active Watch matches directly from `console.log` without using Steam GC.
