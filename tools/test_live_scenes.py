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
        self.assertEqual(live.latest(self.path,self.now), ("switch","Переключи   #9 Ivy",600))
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

    def test_address_scope(self):
        for addr in ("0.0.0.0", "127.0.0.1", "8.8.8.8", "169.254.1.1", "172.32.0.1"):
            self.assertFalse(live.private_lan(addr))
        for addr in ("10.0.2.1","172.16.0.1","192.168.1.3"):
            self.assertTrue(live.private_lan(addr))

    def test_messages(self):
        for state, line, expected in [
            ("possible", "WAIT   #4 Haze   ~3s", "Готовься"),
            ("prepare", "GET READY   #4 Haze   4s", "Готовься"),
            ("prepare", "HOLD T1   #4 Haze   6s", "Держи T1"),
            ("hold", "HOLD   #1 Bebop", "Сейчас"),
            ("check", "Check 100012345   #1 Bebop   then confirm", "Сверь матч на ПК"),
        ]:
            self.send(state=state, text=line)
            mode, text, ttl = live.latest(self.path,self.now)
            self.assertEqual(mode,state)
            self.assertTrue(text.startswith(expected))
            self.assertNotIn("100012345", text)
            self.assertGreater(ttl,0)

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
            self.assertEqual(text,"Переключи   #9 Ivy")
            self.assertGreater(ttl,0)
        self.send(ms=self.now-1500)
        with client.open(Request(index+"cue",headers=auth),timeout=2) as r:
            self.assertEqual(json.load(r)[2],0)


if __name__ == "__main__":
    unittest.main()
