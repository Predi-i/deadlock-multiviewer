# DLNS #68 · observer research checkpoint

**Source** [Full broadcast](https://www.youtube.com/watch?v=ScIu38-FlC8) · 2026-12-09 · 26,604.5 s · 854×480/30 · video only. Two casters, a separate operator handling Deadlock cameras and OBS graphics. The owner observed 20–25 s lead in tournament play. Measure live lead per session. A VOD cannot verify it.

| Series | Match | Fitted VOD zero (s) | Deaths | Killer or victim POV | Unknown | Distant | Review |
|---|---:|---:|---:|---:|---:|---:|---:|
| Kastalia / Buff Enjoyers | 151515556 | 2728 | 65 | 23 | 9 | 4 | 0 |
| Buff Enjoyers / Leviathan 1 | 151543724 | 6764.25 | 49 | 18 | 9 | 6 | 4 |
| Buff Enjoyers / Leviathan 2 | 151564134 | 9846.5 | 67 | 20 | 9 | 10 | 2 |
| NTMR / YFP | 151593353 | 14280.75 | 60 | 13 | 19 | 6 | 1 |
| YFP / Cloud9 1 | 151622057 | 18338 | 54 | 19 | 10 | 5 | 0 |
| Cloud9 / YFP 2 | 151652821 | 22457.25 | 53 | 13 | 8 | 6 | 1 |

**Evidence.** 106,418 quarter-second samples across the full recording. Only 49,564 fall inside the six fitted game windows. HUD elsewhere includes possible replays. 42,683 in-window samples had a usable selection (86.1%). Color and name agreed on 31,318 of 31,556 overlapping picks. Name templates learn from color on alternate 20 s blocks, so agreement is not accuracy. Exclude conflicts, isolated spikes and missing HUD. Lobby slots differ from top-bar order. Align within team by death timer overlap, resolve four weak or absent mappings using supplied rosters or elimination. All 348 victim life transitions bracket their demo tick at 16-tick sampling. Timer correlation 0.917–0.983 measures fit, not frame accuracy. Allow timing uncertainty, especially near cuts.

**Selection is not visibility.** Require the same player in the last two complete bins before death. 61 killer, 45 victim, 178 other, 64 unknown. Of 178 others, 109 were within 1,600 world units of the victim, six lack a living POV distance. Of 106 direct selections, 85 were continuous for ≥2 s and 57 for ≥5 s. 37 were >3,000 units from both, all retained the same slot on 30 Hz recheck (≥12/15 preceding samples). Rechecked 64 unknowns separately, six had a 30 Hz candidate. Keep the 4 Hz denominator fixed.

**Review filter.** Of 37, 25 retained that slot for ≥2 s at 4 Hz and ≥81/90 samples from −2 to +1 s at 30 Hz, with both participants >3,000 units away at all eight pre-death demo samples. Eight also had no living opponent within 1,600 over those samples, no damage received in the extractor's recent window and no other death within ±3 s. Research thresholds only. No line of sight, OBS scene, objective importance, operator error or preventability inferred. Two of eight share a killer, selected POV and a 3.84 s gap. [Review this pair](https://www.youtube.com/watch?v=ScIu38-FlC8&t=7669s) as one cue. [Contrast with simultaneous action](https://www.youtube.com/watch?v=ScIu38-FlC8&t=10628s).

**Next experiment.** Freeze 12 positions. Compare existing cues to one recommendation per episode. Preserve ongoing local action. Separate confirmed current game POV from recommendation and OBS program. Score time with action in frame and unnecessary cuts. Replay identical openings with swapped outcomes to test whether the opening POV leaks the winner. Team soul deficit occurred in 114 kills, 47 of these killers led their victim individually and 53 had more living allies around the victim (1,600 units including participants). Compute context at decision time in production. Never use pre-death data as if available to the audience earlier. No per-hero overrides or default changes.

**Research inputs.** [ATEM tally](https://documents.blackmagicdesign.com/UserManuals/ATEM_SDI_Manual.pdf#page=92) separates program and preview. [LCK observer](https://www.invenglobal.com/datalab/articles/12061/interview-meet-jonnastrong-the-main-observer-of-the-lck-an-observer-is-like-a-cameraman-plus-director) describes fights during replays. [F1 Track Pulse](https://aws.amazon.com/blogs/media/f1-revs-up-race-day-broadcasts-with-real-time-data-storytelling/) groups developing stories. [FPS production interviews](https://faculty.washington.edu/zkwen/articles/li22understanding.pdf) discuss competing observations. [PGL account](https://www.syfy.com/syfy-wire/nerdy-jobs-digital-camera-crews-capture-esports-biggest-moments) describes the spoiler risk of always taking the winner. These inform hypotheses, not a validated DLNS layout.

## Reproduce

Use Python with NumPy and SciPy, Node, FFmpeg and the project extractor. In a scratch directory put the exact recording as `shift.mp4`, six decompressed `<id>.dem` replays, and [metadata](https://api.deadlock-api.com/docs) from `GET /v1/matches/{id}/metadata` as `<id>.metadata.json`. Check the replay magic before use. Analyze a fresh directory per source. Keep per-frame outputs local.

```powershell
$ids = 151515556,151543724,151564134,151593353,151622057,151652821
# Set $root to that scratch directory. Run from repository root.
foreach ($id in $ids) {
    & .\extractor\target\release\deadlock-multiviewer-extractor.exe "$root\$id.dem" "$root\$id.frames" 16
}
node tools/dlns-deaths.mjs $root @ids
python tools/dlns_watch.py "$root\shift.mp4" "$root\sample" --seconds 26604.5
python tools/dlns_watch.py "$root\shift.mp4" "$root\names" --names --seconds 26604.5
python tools/dlns_join.py $root "$root\results"
python tools/dlns_check.py $root "$root\results"
```

Join `deaths.csv` to `check30.csv` on match and tick. Sample slots are one-based lobby slots, zero means unknown. Color and name columns are one-based top-bar positions. Game time excludes pauses. Video times use the aligned tick clock. TTK is a metadata field, not a verified first strike. Negative values are unavailable. Detector, fit thresholds and roster exceptions are specific to this production.
