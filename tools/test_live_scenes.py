"""Clock, privacy and interruption checks for the local live companion."""
import json
from pathlib import Path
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
        row = dict(ms=self.now, match=100012345, state="switch", target=9, pov=1,
                   verified=17.1, remaining=1.6, text="SWITCH   #9 Ivy")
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
