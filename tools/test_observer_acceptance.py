"""Independent deterministic tests; no connections, game, OBS or writable fixtures."""
import csv
import io
import json
import unittest
from unittest import mock

import observer_acceptance as qa


def raw(ms, state="hold", q=None, *, mid=7, p=1, **extra):
    row=dict(confirmed=True,ms=ms,state=state,match=mid,pov=p,target=q,remaining=(2 if state=="switch" else None),verified=10)
    row.update(extra)
    return json.dumps(row)


def log(*records):
    return qa.session(records)


class Journal(unittest.TestCase):
    def test_heartbeats_do_not_reissue(self):
        r=log(raw(0,"possible",9),raw(200,"prepare",9),raw(400,"switch",9),raw(600,"switch",9))
        self.assertEqual(r["counts"]["warning_starts"],1)
        self.assertEqual(r["counts"]["switch_starts"],1)
        self.assertEqual(r["advance_before_action_s"]["median"],.4)
        self.assertEqual(r["counts"]["game_pov_changes"],0)

    def test_differing_targets_do_not_grant_advance(self):
        r=log(raw(0,"prepare",8),raw(300,"switch",9))
        self.assertEqual(r["advance_before_action_s"]["median"],0)

    def test_exact_freshness_boundary(self):
        for gap,want in [(599,.599),(600,0),(601,0)]:
            r=log(raw(0,"prepare",9),raw(gap,"switch",9))
            self.assertEqual(r["advance_before_action_s"]["median"],want)

    def test_closed_offer_is_not_acceptance(self):
        r=log(raw(0,"switch",9,remaining=.05),raw(100,p=9))
        self.assertEqual(r["counts"]["game_pov_changes"],1)
        self.assertNotIn("game_pov_changed_to_last_offered",r["counts"])

    def test_open_offer_pov_change_is_only_coincidence(self):
        r=log(raw(0,"switch",9),raw(100,p=9))
        self.assertEqual(r["counts"]["game_pov_changed_to_last_offered"],1)
        self.assertIn("OBS Program / audience view",r["unmeasured"])

    def test_uncertain_boundaries_do_not_count(self):
        for middle in ["garbage",raw(100,"check",p=9),raw(100,"offline",p=9),raw(100,p=9,verified=None)]:
            r=log(raw(0,p=1), middle,raw(200,p=2))
            self.assertEqual(r["counts"].get("game_pov_changes",0),0)
        self.assertEqual(log(raw(0,p=1),raw(100,mid=8,p=2))["counts"].get("game_pov_changes",0),0)

    def test_invalid_claims(self):
        for row in [raw(0,"switch",1),raw(0,"switch",9,p=None),raw(0,"switch",13),
                    raw(0,"switch",9,remaining=0),raw(0,"switch",9,remaining=3),
                    raw(0,"switch",9,confirmed=False),raw(0,"possible",9,mid=0)]:
            r=log(row);self.assertEqual(r["counts"]["invalid_active_rows"],1)

    def test_monotonic_and_raw_not_verified(self):
        r=log(raw(200,"prepare",9,seq=1,elapsedMs=0,rawLeadSec=-2),
              raw(0,"switch",9,seq=2,elapsedMs=300,rawLeadSec=8))
        self.assertEqual(r["advance_before_action_s"]["median"],.3)
        self.assertEqual(r["raw_source_minus_hud_s"]["median"],3)
        self.assertEqual(r["verified_prefix_s_sample_weighted"]["median"],10)
        self.assertEqual(r["source_clock_negative_rows"],1)

    def test_unconfirmed_legacy_rows_do_not_count_as_recommendations(self):
        item=json.loads(raw(0,"switch",9))
        del item["confirmed"]
        r=log(json.dumps(item))
        self.assertEqual(r["counts"]["unverifiable_legacy_rows"],1)
        self.assertEqual(r["counts"].get("switch_starts",0),0)
        self.assertIn("не подтверждает",qa.plain_session(r))
        self.assertIn("сигнал был",qa.plain_session(log(raw(0),raw(250))))
        self.assertIn("не команды",qa.plain_session(log(raw(0,"switch",9))))

    def test_seq_gap_and_backwards_break_episode(self):
        r=log(raw(0,"prepare",9,seq=1),raw(100,"switch",9,seq=4),raw(80,p=9))
        self.assertEqual(r["nonconsecutive_sequences"],1)
        self.assertEqual(r["counts"]["time_reversal"],1)
        self.assertEqual(r["advance_before_action_s"]["median"],0)
        self.assertEqual(r["counts"].get("game_pov_changes",0),0)

    def test_offline_log_no_positive_evidence(self):
        r=log(raw(0,"offline",mid=None,p=None,verified=None))
        self.assertEqual(r["waiting_rows"],{"offline":1})
        self.assertEqual(r["advance_before_action_s"]["n"],0)
        self.assertIsNone(r["game_pov_changes_per_10min"])


class Rehearsal(unittest.TestCase):
    def test_synthetic_ground_truth_good_bad_missing(self):
        rows=[raw(0,"switch",9,elapsedMs=0,confirmed=True,rawLeadSec=8,headSec=12,hudSec=4,cursorTick=1,headTick=2),
              raw(0,"switch",9,elapsedMs=250,confirmed=False,rawLeadSec=12,headSec=0,hudSec=0),
              raw(0,"offline",elapsedMs=750)]
        inputs=[json.dumps(dict(elapsedMs=i*250,phase=p,expectClear=bool(i),action=a)) for i,(p,a) in
                 enumerate([("steady","accept next sample"), ("outage","hold"),("outage","hold")])]
        r=qa.rehearsal(rows,inputs)
        c=r["totals"]
        self.assertEqual((c["joined"],c["steps"],c["unknown_no_same_time_row"]),(2,3,1))
        self.assertEqual((c["must_clear"],c["leaked_cue"],c["lead_mismatch"],c["unconfirmed_or_bad_pov"]),(1,1,1,1))
        self.assertEqual(c["carry_visible_cue_during_must_clear"],1)
        self.assertEqual((r["rows_without_input"],r["last_unpaired_states"]),(1,{"offline":1}))

    def test_camera_only_fault_does_not_invent_new_source_but_ambiguous_gap_still_invalidates(self):
        rows=[raw(0,"hold",elapsedMs=0,confirmed=True),raw(0,"offline",elapsedMs=1),
              raw(0,"switch",9,elapsedMs=125,confirmed=True)]
        def input(t,phase="steady",**fields):
            return json.dumps(dict(elapsedMs=t,phase=phase,**fields))
        before=input(0,sourceEpoch=0,confirm=True)
        camera=input(1,"freecam during active switch",action="interrupt active switch",
                     sentHero=None,sentFrames=0,expectClear=True)
        after=input(125,sourceEpoch=0)
        t=qa.rehearsal(rows,[before,camera,after])["totals"]
        self.assertEqual(t["legacy_camera_only_input_no_source_change"],1)
        self.assertEqual(t.get("advice_before_epoch_confirmation",0),0)
        self.assertEqual(qa.rehearsal(rows,[before,input(1),after])["totals"]["advice_before_epoch_confirmation"],1)
        self.assertEqual(qa.rehearsal(rows,[before,camera,input(125,sourceEpoch=1)])["totals"]["advice_before_epoch_confirmation"],1)

    def test_no_positional_join(self):
        with self.assertRaises(ValueError):qa.rehearsal([raw(1,elapsedMs=0),raw(2,elapsedMs=0)],[])


class History(unittest.TestCase):
    def test_distinct_bins_and_pairs(self):
        hits=[[1,0,6,1,1],[2,6,0,1,1],[17,0,6,1,1],[33,6,0,1,1],[49,0,2,1,1],
              [65,0,2,1,1],[81,0,2,1,1],[129,0,6,0,1]]
        self.assertEqual(list(qa.exchange_markers(hits,12)),[(0,(0,6))])

    def test_spacing_and_boundary(self):
        hits=[[1+16*i,1,8,1,1] for i in [0,1,2,20,21,22,40,41,42]]
        self.assertEqual(list(qa.exchange_markers(hits,45)),[(0,(1,8)),(40,(1,8))])

    def test_metadata_no_future_economy_and_correct_pause(self):
        p=mock.Mock();p.name="1.metadata.json"
        roster=[{"team":i//6,"stats":[{"time_stamp_s":2,"net_worth":100},{"time_stamp_s":10,"net_worth":200 if i<6 else 100}],
                 "death_details":[{"game_time_s":11,"death_duration_s":3}] if i==0 else []} for i in range(12)]
        p.read_bytes.return_value=json.dumps(dict(match_info=dict(match_id=1,duration_s=20,match_pauses=[
            {"game_time_s":6,"pause_duration_s":5}],players=roster))).encode()
        group=qa.context_from_metadata(p,1,100)
        self.assertEqual(group(0),("unknown","equal"))
        self.assertEqual(group(12),("balanced","equal"))
        self.assertEqual(group(40),("unknown","unknown"))
        self.assertEqual(group(52),("balanced","equal"))
        self.assertEqual(group(68),("uneven","unequal"))
        with self.assertRaises(ValueError):qa.context_from_metadata(p,12,100)

    def test_response_must_wait_for_gold_but_may_not_reach_expiry(self):
        n=48;orig=[1]*n;f=[[4095,[4095]*12,0,False,1] for _ in range(n)]
        rows=[(1+16*k,1,9 if k<12 else 0,9 if 12<=k<20 else 0,0) for k in range(n)]
        src=(dict(mid=1,frames=f,lane_hits=[]),rows,orig,[True]*n,{},[],[],set())
        for delay,warning,expect in [(4,False,1),(6,False,1),(8,False,0),(10,False,0),(12,False,0),(12,True,1)]:
            c,_,_=qa.rate_one(src,rows,delay,warning)
            self.assertEqual(c["model_takes"],expect)
            self.assertEqual(c["added_transition_times"],2*expect)
        # One missing gold sample between issue and take invalidates the response.
        bad=rows.copy();bad[15]=(1+16*15,1,0,0,0)
        self.assertEqual(qa.rate_one(src,bad,6,False)[0]["model_takes"],0)

    def test_tail_and_broken_map_not_assumed(self):
        path=mock.Mock(); path.name="1.paired";path.stem="1"
        f=[[4095,[4095]*12,0,False,1] for _ in range(13)]
        data=dict(mid=1,edition=65,frames=f,hits=[],kills=[])
        path.with_suffix.return_value.read_bytes.return_value=json.dumps(data).encode()
        entries="tick,program,prepare,offer,preview\n"+"".join(
            f"{1+16*i},1,0,{9 if i>4 else 0},0\n" for i in range(len(f)))
        path.open.side_effect=lambda **kw:io.StringIO(entries)
        m,_=qa.archive_one(path);self.assertEqual(m["counts"]["skip_unknown_pause_or_tail"],1)
        path.open.side_effect=lambda **kw:io.StringIO(entries.replace("17,1,0","17,2,0"))
        with self.assertRaises(ValueError):qa.archive_one(path)


if __name__=="__main__":unittest.main()
