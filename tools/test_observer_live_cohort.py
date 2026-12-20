import unittest
from observer_live_cohort import validate
class Cohort(unittest.TestCase):
    def setUp(self):
        self.r=dict(id=7,decoded=102,delivered=101,withheld=1,first=1,last=102,gameCommands=0,eofSuppressed=True,
                    oldReceiversRevoked=3,faultSamples=[1]*7,activeOfferInterrupted=False,ignoredStableOneSecond=False)
        self.a={"totals":{"joined":3,"must_clear":2},"last_unpaired_states":{"offline":1}}
    def test_quiet_is_unexercised_not_positive(self):
        self.assertEqual(validate(self.r,self.a,7),{"actual_offer_interruption":False,"stable_ignored_offer":False})
    def test_safety_and_source_integrity_are_never_optional(self):
        for key,bad in [("id",8),("gameCommands",1),("eofSuppressed",False),("delivered",100),("oldReceiversRevoked",2),("faultSamples",[0]*7)]:
            with self.subTest(key=key),self.assertRaises(ValueError):validate({**self.r,key:bad},self.a,7)
    def test_orphan_or_ghost_suggestion_is_not_accepted(self):
        for kind in ("switch","possible","prepare"):
            with self.subTest(kind=kind),self.assertRaises(ValueError):validate(self.r,{**self.a,"last_unpaired_states":{kind:1}},7)
        for key in ("leaked_cue","carry_visible_cue_during_must_clear","advice_before_epoch_confirmation","unknown_source_epoch_input"):
            with self.subTest(key=key),self.assertRaises(ValueError):validate(self.r,{**self.a,"totals":{**self.a["totals"],key:1}},7)
