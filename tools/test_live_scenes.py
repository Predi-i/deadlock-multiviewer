"""Clock, privacy and interruption checks for the local live companion."""
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
import unittest
from urllib.error import HTTPError
from urllib.request import build_opener, ProxyHandler, Request

import live_scenes as live


class CompanionTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.path = Path(temp.name) / "trial.jsonl"
        self.now = time.time_ns() // 1_000_000

    def send(self, **kw):
        row = dict(ms=self.now, seq=17, match=100012345, state="switch", target=9, pov=1,
                   verified=17.1, confirmed=True, remaining=1.6, text="SWITCH   #9 Ivy")
        row.update(kw)
        self.path.write_bytes(json.dumps(row).encode() + b"\n")

    def test_disconnect_clock_and_expiry(self):
        self.assertEqual(live.latest(self.path), live.QUIET)
        self.send()
        self.assertEqual(live.latest(self.path,self.now), ("switch","Игра #1   Переключи на #9 Ivy",600))
        for dt in (-100, 600, 1010):
            self.assertEqual(live.latest(self.path, self.now+dt),live.QUIET)
        self.send(remaining=.25)
        self.assertEqual(live.latest(self.path,self.now+250),live.QUIET)
        for missing in ("pov","target","verified","remaining"):
            self.send(**{missing: None})
            self.assertEqual(live.latest(self.path,self.now),live.QUIET)
        self.send()
        with self.path.open("ab") as stream:
            stream.write(b'{"state":"off')
        self.assertEqual(live.latest(self.path,self.now),live.QUIET)

    def test_local_bootstrap_is_not_a_stale_signal_and_never_resurfaces(self):
        def read(seen=False):
            return live.local_strip(self.path, live.latest(self.path, self.now), seen)
        cold = (False, ("offline", "Запускается Multiviewer", "После обновления: несколько минут"))
        stale = (True, ("offline", "LIVE SCENES", live.QUIET[1]))
        self.assertEqual(read(), cold)
        self.path.write_bytes(b'{"part":')
        self.assertEqual(read(), cold)
        self.send(ms=self.now-601)
        self.assertEqual(read(), stale)  # app first saw a complete but expired record
        self.send()
        seen, display = read()
        self.assertTrue(seen)
        self.assertEqual(display, ("switch", "Игра #1", "Переключи на #9 Ivy"))
        self.send(ms=self.now-601)
        self.assertEqual(read(seen), stale)
        self.path.unlink()
        self.assertEqual(read(seen), stale)  # no second "starting" after a disconnect
        self.assertEqual(live.latest(self.path, self.now), live.QUIET)

    def test_confirmed_is_explicit_and_no_last_target_survives(self):
        for state,target,line in [
            ("hold", None, "HOLD   #1 Bebop"), ("possible", 9, "WAIT   #9 Ivy   ~2s"),
            ("prepare", 9, "GET READY   #9 Ivy   2s"), ("switch", 9, "SWITCH   #9 Ivy"),
        ]:
            for bad in ["missing", False, None, 1, "true"]:
                self.send(state=state, target=target, text=line, confirmed=True)
                self.assertEqual(live.latest(self.path, self.now)[0],state)
                row=json.loads(self.path.read_bytes())
                if bad == "missing":
                    del row["confirmed"]
                else:
                    row["confirmed"]=bad
                self.path.write_bytes(json.dumps(row).encode()+b"\n")
                quiet=live.latest(self.path,self.now)
                self.assertEqual(quiet, live.QUIET, (state,bad))
                _,display=live.local_strip(self.path,quiet,True)
                self.assertNotIn("#", " ".join(display))
        self.send()
        self.assertEqual(live.latest(self.path,self.now)[0], "switch")

    def test_desktop_current_keeps_its_role_during_quiet_and_offers(self):
        for state,target,line,expect in [
            ("hold",None,"HOLD   #1 Bebop",("Игра #1 Bebop","Слежу, подсказок нет")),
            ("switch",9,"SWITCH   #9 Ivy",("Игра #1","Переключи на #9 Ivy")),
            ("hold",None,"HOLD   #1 Bebop",("Игра #1 Bebop","Слежу, подсказок нет")),
        ]:
            self.send(state=state, target=target, text=line)
            _,display=live.local_strip(self.path, live.latest(self.path,self.now), True)
            self.assertEqual(display[1:], expect)
        self.send(state="offline",text="Open live match",target=None,pov=None,verified=None)
        _,display=live.local_strip(self.path,live.latest(self.path,self.now),True)
        self.assertEqual(display[2],"Советы доступны в сетке Live")

    def test_late_offer_is_not_a_fresh_two_second_instruction(self):
        for ms in (125,250,500):
            self.send(remaining=ms/1000)
            state,line,ttl=live.latest(self.path,self.now)
            self.assertEqual((state,ttl),("switch",ms))
            self.assertIn("≤0,5с",line)
            self.assertEqual(live.latest(self.path,self.now+ms),live.QUIET)
        self.send(remaining=1.5)
        self.assertNotIn("≤0,5с",live.latest(self.path,self.now+499)[1])
        self.assertEqual(live.latest(self.path,self.now+600),live.QUIET)

    @unittest.skipUnless(shutil.which("node"), "optional browser-script test uses local Node")
    def test_actual_phone_script_clears_while_away_then_requires_fresh_response(self):
        subprocess.run([shutil.which("node"), str(Path(__file__).with_name("test_glance_page.cjs"))],
                       input=live.PAGE, check=True, timeout=15)

    def test_one_sequence_cannot_resurrect_after_wall_clock_rollback(self):
        reader = live.JournalReader(self.path)
        self.send()
        def peek(wall, steady):
            return reader.read(self.now+wall, steady)
        self.assertEqual(peek(0,0)[0], "switch")
        self.assertEqual(peek(610,610), live.QUIET)
        self.assertEqual(peek(480,615), live.QUIET)  # same 17, clocks now disagree
        self.send(seq=18, ms=self.now+481)
        self.assertEqual(peek(481,616)[0], "switch")  # same POV/target but fresh row
        # An expiry while nobody requested /cue is equally final.
        self.assertEqual(peek(480+20,1300), live.QUIET)
        self.send(seq=17,ms=self.now+500)
        self.assertEqual(peek(500,1302), live.QUIET)
        # Another session has another journal reader; no global seq watermark.
        p=self.path.with_name("new-session.jsonl")
        p.write_bytes(self.path.read_bytes())
        self.assertEqual(live.JournalReader(p).read(self.now+500,1302)[0],"switch")

    def test_shared_reader_shortens_remaining_action_on_clock_rollback(self):
        reader = live.JournalReader(self.path)
        self.send(remaining=.25)
        self.assertEqual(reader.read(self.now+100,500)[2],150)
        self.assertEqual(reader.read(self.now+60,620)[2],30)
        self.assertEqual(reader.read(self.now+80,660), live.QUIET)
        self.path.write_bytes(b'{"part":')
        self.assertEqual(reader.read(self.now+100,680), live.QUIET)
        self.send(remaining=.25)
        self.assertEqual(reader.read(self.now+90,690), live.QUIET)

    def test_future_and_incomplete_rows_require_a_new_sequence(self):
        reader = live.JournalReader(self.path)
        self.send(ms=self.now+100)
        self.assertEqual(reader.read(self.now,0),live.QUIET)
        self.assertEqual(reader.read(self.now+105,105),live.QUIET)
        self.send(seq=18,ms=self.now+106)
        self.assertEqual(reader.read(self.now+106,106)[0],"switch")
        self.path.write_bytes(b'{"part":')
        self.assertEqual(reader.read(self.now+107,107),live.QUIET)
        self.send(seq=18,ms=self.now+106)
        self.assertEqual(reader.read(self.now+108,108),live.QUIET)
        self.send(seq=19,ms=self.now+109)
        self.assertEqual(reader.read(self.now+109,109)[0],"switch")

    def test_reopened_http_consumers_do_not_revive_expired_desktop_row(self):
        from unittest.mock import patch
        reader = live.JournalReader(self.path)
        self.send()
        self.assertEqual(reader.read(self.now,0)[0],"switch")
        self.assertEqual(reader.read(self.now+610,610),live.QUIET)
        server,url=live.start_server("127.0.0.1",self.path,reader)
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        index,token=url.split("#")
        req=Request(index+"cue",headers={"Authorization":"Bearer "+token})
        for wall,steady,expected in [(480,615,"offline"), (481,616,"switch")]:
            if expected=="switch":
                self.send(seq=18,ms=self.now+wall)
            with patch.object(live.time,"time_ns",return_value=(self.now+wall)*1_000_000), \
                 patch.object(live.time,"monotonic_ns",return_value=steady*1_000_000):
                for _ in range(2):
                    with build_opener(ProxyHandler({})).open(req,timeout=2) as reply:
                        color,msg,ttl=json.load(reply)
                    self.assertEqual(color,live.COLORS[expected])
                    self.assertEqual(ttl>0,expected=="switch")

    def test_address_scope(self):
        for addr in ("0.0.0.0", "127.0.0.1", "8.8.8.8", "169.254.1.1", "172.32.0.1"):
            self.assertFalse(live.private_lan(addr))
        for addr in ("10.0.2.1","172.16.0.1","192.168.1.3"):
            self.assertTrue(live.private_lan(addr))

    def test_camera_is_separate_from_offer_and_only_take_is_gold(self):
        for state, target, line, expected in [
            ("possible", 4, "WAIT   #4 Haze   ~3s", "Игра #1   Возможен #4 Haze · ~3с"),
            ("prepare", 4, "GET READY   #4 Haze   4s", "Игра #1   Готовь #4 Haze · 4с"),
            ("prepare", 4, "HOLD T1   #4 Haze   6s", "Игра #1: держи T1   Возможен #4 Haze · 6с"),
            ("switch", 4, "SWITCH   #4 Haze", "Игра #1   Переключи на #4 Haze"),
            ("hold", None, "HOLD   #1 Bebop", "Камера игры   #1 Bebop"),
            ("check", None, "Check 100012345   #1 Bebop   then confirm", "Сверь матч на ПК"),
        ]:
            with self.subTest(state=state, line=line):
                self.send(state=state, target=target, text=line)
                self.assertEqual(live.latest(self.path, self.now), (state, expected, 600))
                self.assertEqual(live.COLORS[state] == live.COLORS["switch"], state == "switch")
                self.assertNotIn("100012345", expected)

    def test_invalid_offer_source_and_target_are_never_shown(self):
        for changes in [
            {"text":"WAIT   #9 Ivy   ~2s"}, {"target":8}, {"pov":9}, {"pov":13},
            {"pov":True}, {"target":False}, {"target":0}, {"target":13},
            {"verified":-0.5}, {"verified":"no"}, {"verified":True}, {"verified":float("nan")},
            {"confirmed":False}, {"confirmed":1}, {"remaining":3}, {"remaining":float("nan")},
            {"remaining":True}, {"remaining":float("inf")},
            {"state":"possible","text":"WAIT   #9 Ivy   3s"},
            {"state":"prepare","text":"GET READY   #9 Ivy   ~3s"},
            {"state":"hold","text":"HOLD   #1 Bebop","target":9},
            {"state":"hold","text":"HOLD   #5 Bebop","target":None},
        ]:
            with self.subTest(changes=changes):
                self.send(**changes)
                self.assertEqual(live.latest(self.path,self.now), live.QUIET)

    def test_interrupt_and_manual_camera_change_do_not_replay_a_switch(self):
        self.send()
        self.assertEqual(live.latest(self.path,self.now)[0], "switch")
        for status in ("Camera mismatch", "Paused"):
            self.send(state="offline", text=status, verified=None, pov=None, target=None)
            self.assertEqual(live.latest(self.path,self.now), ("offline",live.MESSAGES[status],600))
        self.send(state="check", text="Check 100023456   #5   then confirm", match=100023456,
                  verified=None, pov=5, target=None)
        self.assertEqual(live.latest(self.path,self.now), ("check","Сверь матч на ПК",600))
        self.send(state="hold", text="HOLD   #5 Ivy", target=None, pov=5)
        self.assertEqual(live.latest(self.path,self.now), ("hold","Камера игры   #5 Ivy",600))

    def test_small_strip_never_drops_camera_number_or_timing_to_fit_hero_name(self):
        full = "Возможен #12 The Magnificent Si · ~19с"
        self.assertEqual(live.fit_strip(full, len, 50), full)
        compact = live.fit_strip(full, len, 24)
        self.assertTrue(compact.startswith("Возможен #12 "), compact)
        self.assertTrue(compact.endswith("… · ~19с"), compact)
        self.assertLessEqual(len(compact), 24)
        self.assertEqual(live.fit_strip("Переключи на #12 Longname", len, 16), "Переключи на #12")

    def test_phone_cannot_issue_commands_or_read_private_log(self):
        client = build_opener(ProxyHandler({}))
        server, url = live.start_server("127.0.0.1", self.path)
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        index, token = url.split("#")
        with client.open(index, timeout=2) as r:
            self.assertEqual(r.headers["Cache-Control"],"no-store")
            self.assertNotIn(token.encode(),r.read())
        for address in ("cue", "trial.jsonl", "switch", "?key="+token):
            with self.assertRaises(HTTPError) as err:
                client.open(index+address,timeout=2)
            self.assertEqual(err.exception.code,403)
            err.exception.close()
        auth = {"Authorization": "Bearer "+token}
        self.send()
        with client.open(Request(index+"cue",headers=auth),timeout=2) as r:
            color, text, ttl = json.load(r)
            self.assertEqual(color,live.COLORS["switch"])
            self.assertEqual(text,"Игра #1   Переключи на #9 Ivy")
            self.assertGreater(ttl,0)
        self.send(ms=self.now-1500)
        with client.open(Request(index+"cue",headers=auth),timeout=2) as r:
            self.assertEqual(json.load(r)[2],0)


if __name__ == "__main__":
    unittest.main()
