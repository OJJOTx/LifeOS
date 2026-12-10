import os
import tempfile
import unittest
from automation import Engine, Receiver, SnapshotRing, Rejected

def ev(id, t="focus.start", source="user", time=100, origin="live", **data):
    return {"id":id,"type":t,"source":source,"time":time,"origin":origin,"data":data}

class Checks(unittest.TestCase):
    def setUp(self):
        self.e=Engine()
        self.r=Receiver()
    def start(self, duration=1500, lecture_id="L", now=100):
        self.e.consent()
        return self.e.ingest("user",ev("s",time=now,session="S",duration=duration,lecture_id=lecture_id),now)
    def stop(self, now=110):
        return self.e.ingest("user",ev("stop","focus.stop",time=now,session="S"),now)
    def dispatch(self, now=100, ack=True):
        cmd=self.e.pending(now)
        if cmd is not None:
            result=self.r.apply(cmd,now)
            if ack:
                self.e.ack(cmd["id"],result,now)
            return cmd,result
        return None
    def off(self, id="off", now=110, **override):
        data=dict(session="S",confidence="high",private=False,conflict=False,quiet=False,sustained_seconds=35)
        data.update(override)
        return self.e.ingest("context",ev(id,"context.off_plan","context",now,**data),now)

    def test_01_default_off(self):
        self.assertEqual(self.e.ingest("user",ev("s",session="S"),100),"disabled")
        self.assertEqual(self.e.rows(),[])
    def test_02_start_opt_in(self):
        self.assertEqual(self.start(),"started")
        self.assertEqual(self.dispatch()[1],"applied")
    def test_03_idempotent_event(self):
        self.start()
        same=ev("s",session="S",duration=1500,lecture_id="L")
        self.assertEqual(self.e.ingest("user",same,100),"started")
        self.assertEqual(len(self.e.rows()),1)
    def test_04_conflicting_event(self):
        self.start()
        with self.assertRaises(Rejected):
            self.e.ingest("user",ev("s",session="other"),100)
    def test_05_source_binding(self):
        with self.assertRaises(Rejected):
            self.e.ingest("student",ev("x",session="S"),100)
    def test_06_scope(self):
        with self.assertRaises(Rejected):
            self.e.ingest("student",ev("x","focus.start","student",session="S"),100)
    def test_07_replay(self):
        self.e.consent()
        for origin in ["replay","backfill","reclass"]:
            self.assertEqual(self.e.ingest("user",ev(origin,origin=origin,session="S"),100),"historical")
        self.assertFalse(self.e.rows())
    def test_08_stale(self):
        self.e.consent()
        self.assertEqual(self.e.ingest("user",ev("x",time=50,session="S"),100),"historical")
    def test_09_future_clock(self):
        with self.assertRaises(Rejected):
            self.e.ingest("user",ev("x",time=150,session="S"),100)
    def test_10_play_not_restriction(self):
        self.e.consent()
        self.assertEqual(self.e.ingest("student",ev("play","lecture.playing","student",session="S"),100),"observed")
        self.assertFalse(self.e.rows())
    def test_11_pause_not_end(self):
        self.start()
        self.e.ingest("student",ev("pause","lecture.paused","student",session="S"),100)
        self.assertEqual(self.e.state()["focus_session"],"S")
    def test_12_verified_linked_end(self):
        self.start()
        self.dispatch()
        self.assertEqual(self.e.ingest("student",ev("end","lecture.ended","student",session="S",lecture_id="L",verified=True),100),"stopped")
        self.assertEqual(self.dispatch()[1],"released")
    def test_13_unlinked_end_ignored(self):
        self.start()
        self.e.ingest("student",ev("end","lecture.ended","student",session="S",lecture_id="other",verified=True),100)
        self.assertEqual(self.e.state()["focus_session"],"S")
    def test_14_manual_stop_cancels_offline_start(self):
        self.start()
        self.stop()
        self.assertEqual(self.e.rows()[0]["status"],"cancelled")
        self.assertEqual(self.dispatch(110)[1],"released")
        self.assertIsNone(self.dispatch(111))
    def test_15_stop_beats_reordered_start(self):
        self.start()
        start=self.e.pending(100)
        self.stop()
        release=self.e.pending(110)
        self.r.apply(release,110)
        self.assertEqual(self.r.apply(start,111),"manual_stop")
        self.assertIsNone(self.r.state()["session_id"])
    def test_16_expired_pending_start(self):
        self.start()
        self.assertIsNone(self.e.pending(220))
        self.assertEqual(self.e.rows()[0]["status"],"expired")
    def test_17_receiver_rejects_expired(self):
        self.start()
        self.assertEqual(self.r.apply(self.e.pending(100),220),"expired")
    def test_18_retry_same_key(self):
        self.start()
        a=self.dispatch(100,False)[0]
        self.assertIsNone(self.e.pending(101))
        b=self.dispatch(102)[0]
        self.assertEqual(a["id"],b["id"])
        self.assertEqual(self.r.state()["applies"],1)
    def test_19_duplicate_does_not_extend_lease(self):
        self.start()
        c=self.dispatch(100,False)[0]
        before=self.r.state()["lease_until"]
        self.r.apply(c,110)
        self.assertEqual(self.r.state()["lease_until"],before)
    def test_20_lease_expires_offline(self):
        self.start()
        self.dispatch()
        self.r.tick(220)
        self.assertIsNone(self.r.state()["session_id"])
    def test_21_manual_stop_renewal_denied(self):
        self.start()
        self.dispatch()
        self.r.manual_stop()
        self.e.renew(130,"r")
        self.assertEqual(self.dispatch(130)[1],"manual_stop")
        self.assertIsNone(self.e.state()["focus_session"])
    def test_22_renew_before_expiry(self):
        self.start()
        self.dispatch()
        self.e.renew(150,"r")
        self.assertEqual(self.dispatch(150)[1],"applied")
        self.assertEqual(self.r.state()["lease_until"],270)
    def test_23_expired_lease_not_restarted(self):
        self.start()
        self.dispatch()
        self.e.renew(230,"r")
        self.assertEqual(self.dispatch(230)[1],"manual_stop")
    def test_24_revoke_releases(self):
        self.start()
        self.dispatch()
        self.e.ingest("user",ev("revoke","automation.revoke",time=110),110)
        self.assertEqual(self.dispatch(110)[1],"released")
        self.assertIsNone(self.e.renew(111,"r"))
    def test_25_consent_no_restart(self):
        self.start()
        self.stop()
        self.e.consent()
        self.assertEqual(self.e.ingest("user",ev("new",time=111,session="S"),111),"closed session")
    def test_26_session_deadline_clamps_lease(self):
        self.start(duration=20)
        self.dispatch()
        self.assertEqual(self.r.state()["lease_until"],120)
        self.e.tick(120)
        self.assertIsNone(self.e.state()["focus_session"])
    def test_27_low_confidence(self):
        self.start()
        self.assertEqual(self.off(confidence="low"),"insufficient evidence or quiet")
    def test_28_private_conflict_quiet_unknown(self):
        self.start()
        for f in ["private","conflict","quiet"]:
            for v in [True,None]:
                self.assertEqual(self.off(f+str(v),**{f:v}),"insufficient evidence or quiet")
    def test_29_sustained_threshold(self):
        self.start()
        self.assertEqual(self.off(sustained_seconds=29),"not sustained")
    def test_30_notification_cooldown(self):
        self.start(duration=2400)
        self.assertEqual(self.off(),"notified")
        self.assertEqual(self.off("off2",120),"cooldown or cap")
        self.assertEqual(self.off("off3",710),"notified")
        self.assertEqual(self.off("off4",1310),"notified")
        self.assertEqual(self.off("off5",1910),"cooldown or cap")
    def test_31_notification_dedupe(self):
        self.start()
        self.dispatch()
        self.off()
        c=self.dispatch(110,False)[0]
        self.r.apply(c,112)
        self.assertEqual(self.r.state()["notices"],1)
    def test_32_notifications_cancel_on_end(self):
        self.start()
        self.dispatch()
        self.off()
        self.stop(111)
        self.assertEqual(self.e.rows()[1]["status"],"cancelled")
    def test_33_bounded_retry_uncertain(self):
        self.start()
        for t in (100,102,106):
            self.assertIsNotNone(self.e.pending(t))
        self.assertIsNone(self.e.pending(114))
        self.assertEqual(self.e.rows()[0]["status"],"uncertain")
    def test_34_receiver_conflicting_payload(self):
        self.start()
        c=self.dispatch()[0]
        with self.assertRaises(Rejected):
            self.r.apply(dict(c,session_id="fake"),101)
    def test_35_release_not_other_session(self):
        self.start()
        self.dispatch()
        self.stop()
        c=self.e.pending(110)
        c["session_id"]="other"
        self.r.apply(c,110)
        self.assertEqual(self.r.state()["session_id"],"S")
    def test_36_durable_commit_and_reconnect(self):
        with tempfile.TemporaryDirectory() as d:
            self.e=Engine(os.path.join(d,"e.db")); self.r=Receiver(os.path.join(d,"r.db"))
            self.start(); c=self.dispatch(100,False)[0]
            self.e.db.close(); self.r.db.close()
            self.e=Engine(os.path.join(d,"e.db")); self.r=Receiver(os.path.join(d,"r.db"))
            self.assertEqual(self.dispatch(102)[0]["id"],c["id"])
            self.assertEqual(self.r.state()["applies"],1)
            self.e.db.close(); self.r.db.close()
    def test_37_failed_transaction_not_receipted(self):
        self.e.consent()
        with self.assertRaises(Rejected):
            self.e.ingest("user",ev("x",session="S",duration=0),100)
        self.assertFalse(self.e.rows())
        self.assertEqual(self.e.ingest("user",ev("x",session="S",duration=20),100),"started")
    def test_38_snapshot_lag(self):
        b=SnapshotRing(2)
        for i in range(4): b.publish({"n":i})
        self.assertEqual(b.since(0),{"mode":"resync","sequence":4,"snapshot":{"n":3}})
        self.assertEqual(b.since(3)["events"],[(4,{"n":3})])
    def test_39_late_ack_does_not_undo_stop(self):
        self.start()
        c=self.e.pending(100)
        self.stop()
        self.e.ack(c["id"],"applied",111)
        self.assertEqual(self.e.rows()[0]["status"],"cancelled")
    def test_40_session_mismatch(self):
        self.start()
        self.assertEqual(self.off(session="other"),"no matching session")
    def test_41_stale_revision(self):
        self.start(); c=self.e.pending(100); self.stop(); self.r.apply(self.e.pending(110),110)
        stale=dict(c,id="stale",session_id="new")
        self.assertEqual(self.r.apply(stale,111),"stale")

    def test_42_context_clear_cancels_pending_notice(self):
        self.start(); self.dispatch(); self.off()
        self.e.ingest("context",ev("clear","context.cleared","context",111,session="S"),111)
        self.assertEqual(self.e.rows()[1]["status"],"cancelled")
        self.assertIsNone(self.dispatch(112))
    def test_43_new_unknown_cancels_notice(self):
        self.start(); self.dispatch(); self.off()
        self.off("unknown",111,confidence="unknown")
        self.assertEqual(self.e.rows()[1]["status"],"cancelled")
    def test_44_live_manual_stop_not_blocked_by_stale_clock(self):
        self.start(); self.dispatch()
        self.assertEqual(self.e.ingest("user",ev("oldstop","focus.stop",time=10,session="S"),111),"stopped")
    def test_45_replayed_stop_not_executed(self):
        self.start(); self.dispatch()
        self.assertEqual(self.e.ingest("user",ev("replay","focus.stop",time=110,session="S",origin="replay"),111),"historical")
        self.assertEqual(self.e.state()["focus_session"],"S")

if __name__=="__main__":
    unittest.main(verbosity=2)
