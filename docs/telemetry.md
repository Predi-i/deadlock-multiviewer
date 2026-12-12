# Match capture and telemetry

Multiviewer resolves a live Match ID through the locally installed Steam client. [The coordinator client](../native/src/ingest/steam.rs) requests the SourceTV address from Valve. [The live reader](../native/src/ingest/live.rs) opens that relay and decodes packets locally with Haste. A reachable SourceTV relay and a decoder that supports the transmitted game build are required.

## What was extracted

| Signal | Wire fields and interpretation | Use |
| --- | --- | --- |
| Lobby slot, hero and team | Controller `m_unLobbyPlayerSlot`, `m_PlayerDataGlobal.m_nHeroID`, `m_iTeamNum` | Twelve numbered seats. Active player teams are 2 and 3. Spectators and hero ID zero are filtered. |
| Identity and pawn link | `m_iszPlayerName` and `m_hHeroPawn` | Use the controller-to-pawn handle to associate a player with position, health and shot events. The observed handle format uses the low 14 bits as the entity index. Discard invalid handles and account for entity deletion and reassignment. |
| World position | Entity `CBodyComponent` scene-node cells and offsets; `CWorld` at index 0 | The native decoder uses `cell * 512 + offset - centerCell * 512`. It accepts a symmetric nonzero center with zero offsets on world creation. Observed centers: 32 in 90433228; 64 in 115804130 and the bundled broadcast. Without a valid anchor it defaults to 64, retaining the decode checked against shot origins in 147950421. Absolute packet vectors are not rebased. |
| Orientation | Pawn `m_angClientCamera` and `m_angEyeAngles` | Native input prefers client pitch/yaw and falls back to eye pitch/yaw. Stored vectors can include roll. Preview uses the first two components for its own view and heading. |
| HP and max HP | Controller `m_PlayerDataGlobal.m_iHealth` and `m_iHealthMax`, with pawn `m_iHealth` and `m_iMaxHealth` | Alive/down inference and diagnostic match telemetry. |
| Life, level and economy context | Raw pawn/controller data, including `m_lifeState`, `m_PlayerDataGlobal.m_iLevel` and `m_iGoldNetWorth` | Available in saved data where transmitted. The legacy replay exporter reads level and net worth. The native preview frame uses HP, shape and orientation plus rendering effects. |
| Gunfire and ability-as-bullet | Message 450, `GE_FireBullets` | Tick, shooter entity, source position and firing angles, optional original aim angles, shot ID/number, seed, spread, pellet override, weapon subclass, muzzle, ability index and gun/ability flags where present. The native preview uses an orientation and position for lightweight effects. |
| Important ability | Message 365 | Tick, player and caster handles and optional ability name. The preview locates the caster in entity state and draws a generic ability cue. |
| Hero pose recipe | Pawn animation controller's active AnimGraph 2 topology slot, dynamic byte vector, version and graph resource IDs | The offline [animation audit](hero-animation.md#observed-network-pose-recipes) extracts these payloads for validation against spectator poses. |
| Other combat events | The table below | Capture and later analysis. The native preview currently consumes shots and important ability events directly. |

The native decoder publishes up to one populated state snapshot per tick, with a cadence of about 64 snapshots/s in the recorded sample. It accumulates effect records between snapshots. Roster coverage depends on the controller, pawn, entity baseline and timing. A stream can start with partial state. Dead and respawning players can have stale or changing pawn state. Observed camera angles describe orientation. Exact observer offsets, shake, animation state, weapon view models, post-processing, projectile trajectories and full Source 2 ability effects require other data or the official client.

## Capture scripts

Build the native release executable and sign in to Steam. Then run from the repository root with Node.js 24 and an active match ID.

```powershell
New-Item -ItemType Directory -Force captures | Out-Null
node tools/capture-live.mjs <match-id> captures/<new-directory> 12
```

[The capture script](../tools/capture-live.mjs) accepts a match ID or Valve SourceTV URL and 1–120 requested delta fragments. It expects a fresh destination under an existing parent. With a match ID it resolves the address with the native `--resolve-broadcast` command. It fetches relay `/sync`, then `/{signup_fragment}/start`, `/{fragment}/full` and consecutive `/{fragment}/delta` binaries. It retries pending deltas and leaves the original bytes intact. It then writes the decoded event files and a manifest with the relay metadata, start time, per-fragment range, packet counts, tick bounds and any capture error.

| Local file | Content |
| --- | --- |
| `start.bin`, `full.bin`, `delta-*.bin` | Signup, full and incremental SourceTV data |
| `CCitadelPlayerController.ndjson`, `CCitadelPlayerPawn.ndjson`, `CCitadelTeam.ndjson`, optional rules capture | Historical captures only. Entity delta rows with `tick`, entity index, delta type and table-specific serialized fields |
| `shots.ndjson` | Message 450 records. Includes non-player sources, so filter by active pawn links when counting player shots. |
| `combat.ndjson` | Decoded event records by demo tick |
| `manifest.json` | Coverage and packet inventory |
| `player-poses.ndjson` | Normalized Multiviewer diagnostic replay input prepared from entity state. It is separate from the capture script. |

[The capture decoder](../tools/capture-live.mjs) maps these message IDs in its combat output.

| ID | Output type | Selected fields |
| ---: | --- | --- |
| 300 | `damage` | Victim, attacker, inflictor, ability, damage, HP, max HP, origin, pre-damage and absorbed amount |
| 319 | `heroKilled` | Victim, attacker, inflictor, team, gold, ability, respawn reason, first blood |
| 323 | `bulletHit` | Shot ID, pellet, hit and weapon entities, prediction bit |
| 338 | `abilityNotify` | Victim/attacker handles, ability ID, status impact, refresh |
| 345 | `currencyChanged` | Slot, currency type, source, delta and victim handle |
| 353 | `respawn` | Pawn handle, yaw and reason |
| 360 | `itemTrade` | Slot, ability/item ID, sale and quick-buy flags |
| 365 | `importantAbility` | Player handle, caster handle and optional ability name |

Field presence varies by event. Unknown IDs are counted and retained in the binary fragments. For older saved fragments, `node tools/capture-live.mjs --decode-combat <capture-directory>` creates the combat export when that output file is absent.

## Observed capture coverage

Public sample **147950421** was captured on 2026-12-03 UTC. Its manifest recorded 64 ticks/s, relay protocol 5, signup fragment 0 and deltas 499–510. The sync response gave tick 111943, end tick 112135, maximum tick 113479, `rtdelay` 22.718, `rcvage` 1.713 and `map: "start"`. These are relay values. The test scene was Midtown.

| Stream or message | Sample |
| --- | ---: |
| Controller | 16,423 rows, ticks 111943–113115 |
| Pawn | 6,980 rows, ticks 112135–112924 |
| Team | 2,407 rows, ticks 112135–114821 |
| Rules | No rows for the `CCitadelGameRules` query in that capture. The current tool queries `CCitadelGameRulesProxy`. |
| Message 450 | 428 fire-bullet records |
| Message 365 | 14 important-ability messages |
| Message 300 | 755 damage messages |
| Message 340 | 956 messages. The capture inventory counts these and the combat exporter currently leaves them undecoded. |

Use the intersection of valid controller and pawn tick ranges when comparing feeds. A single sparse row can omit unchanged data. Maintain state by entity index, merge non-null values, handle deletes/recreations, and join via the pawn handle at the tick of interest. Match shot IDs to hit records when both are available. Ignore the initial catch-up burst when assessing live cadence. This sample demonstrates many available signals, with some event variants and private-match conditions still untested.

## Rehearsal file format

The native reader takes one JSON object per line, sorts frames by tick, and accepts a directory containing `player-poses.ndjson` or the file itself. Here is a synthetic schema example with one slot. A complete rehearsal needs twelve valid slots.

```json
{"tick":100,"players":[{"slot":1,"heroId":6,"hero":"Sample hero","pawn":1001,"team":2,"position":[100,200,30],"eyeAngles":[5,90,0],"cameraAngles":[5,90,0],"hp":500,"maxHp":600}]}
```

The packaged sample came from a locally normalized overlap of 147950421. The capture and normalization stages are currently separate, with no checked-in command that turns the raw hosted entity rows into this format. To prepare another capture, assemble each valid controller/pawn state at successive ticks as described above, decode position with the cell formula, carry optional `hero` text and write complete snapshots in this schema. Keep `shots.ndjson` and `combat.ndjson` beside the pose file for optional effects. The reader attaches their events to the first sampled frame at or after their tick. The legacy JSON emitted by `extractor/` uses a different schema.

## Measure preview lead

Start a public match in Deadlock under **Watch → Search By Match ID**. Run `node tools/live-timing.mjs <match-id>` from the repository root. The tool runs the native `--trace-live` reader and reports UTC epoch milliseconds, tick, hero, HP changes of at least 100 and deaths. Run the trace on the Steam lookup computer and the official spectator client on another computer when the two clients share a conflicting Steam session. Record PowerShell and the game spectator view simultaneously, wait for both to play steadily, and compare the same unambiguous death or HP drop. Repeat across events and matches.

The operator observed about **20 seconds of lead** over the in-game spectator view in two public matches, including 147947940. This was a manual comparison of the terminal feed to game playback. Measure from Multiviewer to the official preview and to the encoded OBS output separately. The initial catch-up burst, network, relay, software buffer and broadcast delay affect those results. Tournament lobby reachability and production latency need verification on the event network.
