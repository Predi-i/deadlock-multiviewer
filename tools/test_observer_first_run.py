"""Exercise the same missing-game recovery called by the normal executable."""
import os
from pathlib import Path
from unittest import TestCase, main
from unittest.mock import Mock, patch
from tempfile import TemporaryDirectory
import observer_first_run as boot

class PortableFirstRun(TestCase):
    def exercise(self, codes, pick=lambda:None):
        popen=Mock()
        original=dict(os.environ)
        calls=[]
        codes=iter(codes)
        def run(**kw):
            self.assertTrue(kw["recover_missing_game"])
            kw["popen"]("engine",env={"PATH":"preserved","DEADLOCK_VPK":"old","SAMPLE":"unchanged"})
            calls.append(popen.call_args.kwargs["env"])
            return next(codes)
        v=boot.launch_with_recovery(run,popen,"engine","sessions",None,pick)
        self.assertEqual(original,dict(os.environ))
        return v,calls

    def test_existing_install_no_prompt_no_second_process(self):
        v,calls=self.exercise([0],lambda:self.fail("ordinary start must not prompt"))
        self.assertEqual((v,len(calls)),(0,1))
        self.assertEqual(calls[0]["DEADLOCK_VPK"],"old")

    def test_missing_and_cancel_no_retry(self):
        v,calls=self.exercise([43])
        self.assertEqual((v,len(calls)),(43,1))

    def test_unrelated_driver_failure_not_misclassified(self):
        v,calls=self.exercise([75],lambda:self.fail("not missing data"))
        self.assertEqual((v,len(calls)),(75,1))

    def test_missing_then_selected_path_changes_only_the_next_child(self):
        pick=Mock(return_value="X:/some library/Deadlock")
        v,calls=self.exercise([43,0],pick)
        pick.assert_called_once()
        self.assertEqual(v,0)
        self.assertEqual(len(calls),2)
        self.assertEqual(calls[1]["DEADLOCK_DIR"],"X:/some library/Deadlock")
        self.assertNotIn("DEADLOCK_VPK",calls[1])
        self.assertEqual(calls[1]["PATH"],"preserved")
        self.assertEqual(calls[1]["SAMPLE"],"unchanged")
        self.assertNotIn("DEADLOCK_DIR",calls[0])

    def test_second_failure_ends_without_loop(self):
        with patch("tkinter.messagebox.showerror") as err:
            v,calls=self.exercise([43,43],lambda:"X:/Deadlock")
        self.assertEqual((v,len(calls)),(43,2))
        err.assert_called_once()

    def test_selection_requires_both_named_game_files(self):
        with TemporaryDirectory() as td:
            root=Path(td)
            self.assertFalse(boot.valid_game_root(root))
            g=root/"game/citadel";(g/"maps").mkdir(parents=True)
            (g/"pak01_dir.vpk").touch()
            self.assertFalse(boot.valid_game_root(root))
            (g/"maps/dl_midtown.vpk").touch()
            self.assertTrue(boot.valid_game_root(root))

if __name__=="__main__":main()
