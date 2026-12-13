# A11 sound-request evidence

This is an inventory of game data and observed requests, not an audio mixer or a measurement of heard sound. Rebuild the local report with `python -B review-a11/reconcile.py <parity-A-run-directory>`. The frozen evidence manifest is SHA-256 `ba81b42268f302364a513b3ad3d114783bd939de0f91231eb4d6fd4ee1a90ab2`. It pins the source inputs, two bounded analyzers and the retained reports; no wave payloads, player text or account identifiers are saved.

| ID | Meaning | Messages in 16 pinned sources |
| --- | --- | ---: |
| 340 | Start a sound event for participant slots | 644,667 |
| 341 | Stop a sound event by GUID | 944 |
| 342 | Stop a sound event by hash and source index | 0 |
| 343 | Set packed sound event parameters by GUID | 0 |
| 344 | Set packed sound library fields by stack hash | 0 |
| 358 | MusicQueue | 26 |

The bundled broadcast contains a positive same-slot join: participant slot 11, start at tick 112378 (packet ordinal 446, message ordinal 16), stop at tick 112469 (537, 38). Both share the exact GUID and source recording. The start's event hash is `2238098d` and source index is 0, not an actor. Positive indices in other requests do not identify a speaker's full entity lifetime. Broader corpus totals (937 GUID stop joins, seven unmatched) do not validate audience. A missing audience gives no authority to send the request to another slot.

All 956 broadcast starts have an initial packed-parameter field; none supplies a later change. The missing source for that control is an actual #343 with the same GUID and audience, or #344 with the exact stack hash and typed packed fields. The pinned extractor lacks a typed #358. Build 6913 Tracking declares `MusicQueue` tag 1; the older raw corpus also has outer tag 2. This audit assigns no timing, sound asset or interpretation to those 26 records.

Mounted metadata matches the three pinned directory trees: Citadel 160 sound banks and 95,656 wave entries; Core 10 and 81; Midtown none. Two records in 18,022 enabled Citadel graph definitions declare `C_OP_RenderSound`: the Hidden King plate drip and the New Year fireworks burst, with four and eight exact installed wave variants respectively. Their matching raw creates were absent from the saved graph incidence. Geist's observed bomb warning is a separate negative: the visual graph contains no sound operator; its separate authored sound-bank event lists one exact telegraph wave. The tested event-token hashes did not match any broadcast start; neither graph metadata nor an adjacent server request establishes the name of the recorded hash or a client-only dispatch. No playback, licensed redistribution, voice timing, PCM decoding, or mix is claimed.
