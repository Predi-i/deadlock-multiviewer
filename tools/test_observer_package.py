from pathlib import Path
import tempfile
import json
import unittest
from unittest.mock import patch
import observer_portable as launcher
from build_observer_package import record

class PackageTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        for n in launcher.REQUIRED + ("runtime/assets/deep/fixture.glb",):
            p = self.root / n
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_bytes(b"012345")
        self.table = record(self.root)
        self.save()
    def save(self):
        (self.root / launcher.MANIFEST).write_text(json.dumps({"schema":1,"files":self.table}))
    def test_self_check_never_launches_game(self):
        report = self.root / "report.json"
        with patch("live_scenes.launch", side_effect=AssertionError):
            self.assertEqual(0, launcher.package_main(self.root, ["--self-check", str(report)]))
        self.assertTrue(json.loads(report.read_text())["ok"])
        self.assertFalse(json.loads(report.read_text())["game_started"])
        with self.assertRaises(FileExistsError):
            launcher.package_main(self.root, ["--self-check", str(report)])
    def test_missing_engine(self):
        (self.root/launcher.ENGINE).unlink()
        self.assertIn("missing: "+launcher.ENGINE, launcher.verify(self.root)["errors"])
    def test_changed_lod_with_same_size(self):
        (self.root/"runtime/assets/deep/fixture.glb").write_bytes(b"654321")
        self.assertTrue(launcher.verify(self.root)["ok"])
        self.assertFalse(launcher.verify(self.root, full=True)["ok"])
    def test_missing_index_entry(self):
        del self.table[launcher.ENGINE]
        self.save()
        self.assertFalse(launcher.verify(self.root)["ok"])
    def test_escape_rejected(self):
        self.table["../elsewhere"] = {"bytes":1, "sha256":"0"}
        self.save()
        self.assertFalse(launcher.verify(self.root, full=True)["ok"])
    def test_passes_engine_dir_and_log_if_valid(self):
        with patch("live_scenes.launch", return_value=0) as run:
            self.assertEqual(0, launcher.package_main(self.root, []))
        run.assert_called_once()
        kw = run.call_args.kwargs
        self.assertEqual(self.root/"runtime",kw["engine_dir"])
        self.assertEqual(self.root/"Live Sessions",kw["session_dir"])
        self.assertIs(kw["session_closed"],launcher.write_session_report)
        self.assertTrue(kw["recover_missing_game"])
    def test_real_launcher_initializes_paths_and_reports_child_failure(self):
        import live_scenes
        from unittest.mock import Mock
        fake_process = Mock(side_effect=OSError("test child unavailable"))
        with patch("tkinter.Tk") as win, patch("tkinter.messagebox.showerror") as error:
            code = live_scenes.launch(engine_dir=self.root/"runtime", session_dir=self.root/"Logs", popen=fake_process)
        self.assertEqual(2, code)
        self.assertTrue((self.root/"Logs").is_dir())
        args, kwargs = fake_process.call_args
        self.assertEqual(str(self.root/launcher.ENGINE), args[0][0])
        self.assertEqual(self.root/"runtime", kwargs["cwd"])
        self.assertEqual(self.root/"Logs", Path(kwargs["env"]["DM_LIVE_SCENES_LOG"]).parent)
        self.assertFalse(Path(kwargs["env"]["DM_LIVE_SCENES_LOG"]).exists())
        win.return_value.destroy.assert_called_once()
        error.assert_called_once()
    def test_session_report_no_game_and_no_overwrite(self):
        log = self.root/"session.jsonl"
        log.write_text("", encoding="utf-8")
        out = self.root/"session.summary.txt"
        self.assertEqual(0, launcher.package_main(self.root, ["--session-report", str(log), str(out)]))
        self.assertIn("OBS", out.read_text(encoding="utf-8-sig"))
        with self.assertRaises(FileExistsError):
            launcher.write_session_report(log, out)

    @unittest.skipUnless(launcher.sys.platform == "win32", "Windows session mutex")
    def test_only_one_copy_owns_the_session_and_releases(self):
        import uuid
        name = r"Local\DMV-test-" + uuid.uuid4().hex
        with launcher.Instance(name) as a:
            with launcher.Instance(name) as b:
                self.assertTrue(a)
                self.assertFalse(b)
        with launcher.Instance(name) as c:
            self.assertTrue(c)
    def test_child_abnormal_exit_is_visible_without_claiming_a_missing_journal(self):
        import live_scenes
        from unittest.mock import Mock
        log=self.root/"missing.jsonl"
        report,show=Mock(),Mock()
        self.assertEqual(0,live_scenes.finish_session(0,log,report,show))
        report.assert_not_called(); self.assertIn("Live Sessions",show.call_args[0][1]);show.reset_mock()
        self.assertEqual(7,live_scenes.finish_session(7,log,report,show))
        self.assertNotIn(str(log),show.call_args[0][1])
        log.write_text("test")
        live_scenes.finish_session(7,log,report,show)
        report.assert_called_once_with(log)
        self.assertIn(str(log),show.call_args[0][1])
    def test_session_path_checks_write_but_leaves_the_name_for_the_native_create_new(self):
        import live_scenes
        directory=self.root/"Live Sessions"
        f=live_scenes.session_path(directory)
        self.assertEqual(list(directory.iterdir()),[])
        self.assertFalse(f.exists())
        self.assertEqual(f.suffix, ".jsonl")
        with f.open("x") as stream:stream.write("a")
        g=live_scenes.session_path(directory)
        self.assertNotEqual(f,g)
        self.assertEqual(f.read_text(),"a")
        with self.assertRaises(OSError):live_scenes.session_path(f)
    def test_summary_failure_preserves_raw_log_and_is_reported_once(self):
        import live_scenes
        from unittest.mock import Mock
        log=self.root/"match.jsonl";log.write_bytes(b"canary")
        fail,show=Mock(side_effect=OSError("disk full")),Mock()
        self.assertEqual(0,live_scenes.finish_session(0,log,fail,show))
        self.assertEqual(show.call_count,1);self.assertIn(str(log),show.call_args[0][1])
        self.assertEqual(log.read_bytes(),b"canary")
        show.reset_mock()
        self.assertEqual(7,live_scenes.finish_session(7,log,fail,show))
        self.assertEqual(show.call_count,1);self.assertIn("7",show.call_args[0][1])
    def test_normal_map_refresh_does_not_brick_start_but_full_check_discloses_it(self):
        n = "runtime/assets/cache/dl_midtown/collision.bin"
        (self.root/n).write_bytes(b"ordinary simulated next-version cache")
        self.assertTrue(launcher.verify(self.root)["ok"])
        self.assertEqual([n], launcher.verify(self.root, full=True)["changed_map_cache"])
        (self.root/n).write_bytes(b"")
        quick=launcher.verify(self.root)
        self.assertTrue(quick["ok"])
        self.assertEqual(quick["changed_map_cache"],[n])
        self.assertFalse(launcher.verify(self.root,full=True)["ok"])
        (self.root/n).unlink()
        self.assertTrue(launcher.verify(self.root)["ok"])
        self.assertFalse(launcher.verify(self.root,full=True)["ok"])
        (self.root/n).mkdir()
        self.assertFalse(launcher.verify(self.root)["ok"])
    def test_missing_source_asset_still_rejected(self):
        (self.root/"runtime/assets/hero-names.json").unlink()
        self.assertFalse(launcher.verify(self.root)["ok"])
    def test_missing_cache_manifest_row_is_not_a_known_regenerable_file(self):
        n="runtime/assets/cache/dl_midtown/collision.bin"
        del self.table[n];self.save()
        self.assertFalse(launcher.verify(self.root)["ok"])
if __name__ == "__main__":
    unittest.main()

