import json
from tempfile import TemporaryDirectory
import unittest
from pathlib import Path
from unittest.mock import patch
from observer_bench_guard import conflict, check_metrics, runset, sealed_stage, digest, full_coverage, FIXTURES


class Guard(unittest.TestCase):
    def test_refuses_game_encoder_build_and_unrelated_steam_game(self):
        for name, path in (("Deadlock.exe", ""), ("OBS64.EXE",""), ("rustc.exe",""),
                           ("other.exe", r"X:\SteamApps\common\AnotherGame\other.exe"),
                           ("Observer Live.exe",""), ("deadlock_multiviewer-deadbeef.exe","")):
            with self.subTest(name=name):
                self.assertIsNotNone(conflict([(15,name,path)]))
                self.assertIsNone(conflict([(15,name,path)],own=15))

    def test_no_reading_as_zero_and_no_oversubscription(self):
        never = ((4,{"engine":{1:5}},1,False), (7,{"engine":{1:5}},1,True),
                 (16,{},1,False), (16,{"engine":{33:80}},1,False))
        for args in never:
            with self.subTest(args=args), self.assertRaises(RuntimeError):
                check_metrics(*args)
        check_metrics(9,{"engine":{1:97,33:5}},1,False)

    def test_seal_refuses_partial_refresh_wrong_demo_or_old_stamp_even_if_same_length(self):
        with TemporaryDirectory() as d:
            root = Path(d)
            assets = root/"assets"
            stamp_path = "cache/dl_midtown/fingerprint.json"
            stamp = assets/stamp_path
            stamp.parent.mkdir(parents=True)
            stamp.write_bytes(b"old")
            dem = root/"fixture.dem"
            dem.write_bytes(b"d1")
            def seal(suffix):
                manifest = root/f"assets-manifest{suffix}.ndjson"
                manifest.write_text(json.dumps([stamp_path,digest(stamp),3])+"\n")
                info = dict(manifest_sha256=digest(manifest), full_hash_readback=True,
                            replay_bytes=2, replay_sha256=digest(dem), assets_count=1,bytes=3)
                (root/f"receipt{suffix}.json").write_text(json.dumps(info))
                return info
            original = seal("")
            self.assertEqual(sealed_stage(assets,dem)["manifest_sha256"],original["manifest_sha256"])
            stamp.write_bytes(b"new")
            with self.assertRaises(RuntimeError): sealed_stage(assets,dem)
            (root/"assets-manifest.fresh.ndjson").touch()
            with self.assertRaises(RuntimeError): sealed_stage(assets,dem)
            fresh = seal(".fresh")
            self.assertEqual(sealed_stage(assets,dem)["manifest_sha256"],fresh["manifest_sha256"])
            self.assertNotEqual(original["manifest_sha256"],fresh["manifest_sha256"])
            dem.write_bytes(b"d2")
            with self.assertRaises(RuntimeError): sealed_stage(assets,dem)

    def test_whole_match_and_performance_variants_are_only_explicit(self):
        for cap in (30,60):
            for cadence in ("full","balanced","low"):
                argv,env,duration=runset(Path("viewer.exe"),Path("144508467.dem"),Path("a"),Path("out"),"full-match",cap,cadence)
                self.assertIn("--profile-full-replay",argv)
                self.assertEqual(argv[argv.index("--fps-cap")+1],str(cap))
                self.assertEqual(argv[argv.index("--cadence")+1],cadence)
                self.assertFalse({"--dlns-window","--seconds","--live","--match","--watch","--focus"} & set(argv))
                self.assertNotIn("DM_DEMO_WINDOW",env)
                self.assertGreater(duration,146155/64)
        with self.assertRaises(ValueError):
            runset(Path("v"),Path("d"),Path("a"),Path("o"),"dense",500)

    def test_both_pinned_full_recordings_need_complete_unique_ticks_no_slowdown_three_thirds(self):
        for name,f in FIXTURES.items():
            first,last=f[2:]; num=last-first+1
            base=dict(complete=True,decoderEof=True,firstInputTick=first,lastInputTick=last,
                finalTickShown=last,inputSnapshots=num,latchedSnapshots=num,sourceGaps=0,
                firstToLastAfterStart=[0]*((last-first)//3840),wallPace={"tracksRealTime":True})
            thirds=[dict(frames=3000,mapReadyFrames=3000,all12RigsReadyFrames=3000,rosterValidFrames=3000,encodedPerSlot=[3000]*12)]*3
            self.assertTrue(full_coverage(base,thirds,f))
            self.assertFalse(full_coverage({**base,"latchedSnapshots":num-1},thirds,f))
            self.assertFalse(full_coverage({**base,"sourceGaps":1},thirds,f))
            self.assertFalse(full_coverage({**base,"wallPace":{"tracksRealTime":False}},thirds,f))
            self.assertFalse(full_coverage(base,thirds[:2],f))
            self.assertGreater(runset(Path("viewer.exe"),Path(name),Path("a"),Path("out"),"full-match")[2],last/64)
        with self.assertRaises(ValueError):
            runset(Path("viewer.exe"),Path("any.dem"),Path("a"),Path("out"),"full-match")

    def test_fixed_replay_flags_and_no_inherited_watch(self):
        for kind in ("warmup","focus","dense","soak"):
            with patch.dict("os.environ",{"DM_LIVE":"on","DM_CAPTURE":"on","DM_FPS":"1000"},clear=True):
                argv, env, seconds = runset(Path("viewer.exe"), Path("a.dem"), Path("a"), Path("out"),kind)
            self.assertIn("--replay-file",argv)
            self.assertIn("--benchmark",argv)
            self.assertEqual(argv[argv.index("--fps-cap")+1],"30")
            self.assertEqual(argv[argv.index("--cadence")+1],"full")
            self.assertFalse({"--watch","--live","--screenshot","--relay"} & set(argv))
            self.assertFalse({"DM_CAPTURE","DM_LIVE","DM_FPS"} & env.keys())
            self.assertEqual("--dlns-log" in argv,kind!="focus")
            self.assertLessEqual(seconds,180)
