import unittest, tempfile, os, sqlite3
from sync_model import *
from tls_lab import Lab

NOW=1796889600000
def opening(gid=None,clock="reported_utc",anchor=NOW-100000):
    return {"generation_id":gid or uid(),"anchor_utc_ms":anchor,"clock_basis":clock,"boot_key":"boot","session_key":"session"}
def span(a=0,b=10000,coverage="observed",subject="pkg:com.example.study",reason=None):
    return {"start":a,"end":b,"coverage":coverage,"subject":subject,"reason":reason}
def batch(gid,seq=1,spans=None):
    return {"generation_id":gid,"sequence":seq,"batch_id":uid(),"spans":spans or [span()]}
def close(gid,end=10000,reason="normal"):
    return {"generation_id":gid,"reason":reason,"final_offset_ms":end}

class SyncTests(unittest.TestCase):
    def setUp(self):
        self.c=Core();self.p=uid();self.epoch,self.rev=self.c.enroll(self.p,NOW)
        self.s=Spool(self.p,self.epoch,self.rev)
        self.o=opening();self.g=self.o["generation_id"]
    def send(self,ack=True):
        op=self.s.head();result=self.c.ingest(self.p,op,NOW)
        if ack:self.s.ack(result)
        return result
    def start(self):
        self.s.add("open",self.o);self.send()
    def data(self):
        self.start();self.s.add("batch",batch(self.g));return self.send()
    def test_01_happy_path(self):
        self.start();self.s.add("batch",batch(self.g));self.send()
        self.s.add("close",close(self.g));self.send()
        self.assertEqual(len(self.c.coverage(self.p)),1);self.assertEqual(self.s.count(),0)
    def test_02_send_not_prune(self):
        self.s.add("open",self.o);self.send(False);self.assertEqual(self.s.count(),1)
    def test_03_lost_ack_duplicate(self):
        self.start();self.s.add("batch",batch(self.g));a=self.send(False);b=self.send()
        self.assertEqual(a,b);self.assertEqual(len(self.c.coverage(self.p)),1)
    def test_04_conflicting_retry(self):
        self.s.add("open",self.o);self.send(False)
        bad=self.s.head();bad["body"]["anchor_utc_ms"]+=5
        with self.assertRaises(Rejected):self.c.ingest(self.p,bad,NOW)
    def test_05_out_of_order(self):
        self.s.add("open",self.o);b=self.s.add("batch",batch(self.g))
        with self.assertRaisesRegex(Rejected,"expected sequence:1"):self.c.ingest(self.p,b,NOW)
        self.send();self.send()
    def test_06_wrong_peer(self):
        op=self.s.add("open",self.o)
        with self.assertRaises(Rejected):self.c.ingest(uid(),op,NOW)
    def test_07_other_enrolled_peer(self):
        p=uid();self.c.enroll(p,NOW)
        op=self.s.add("open",self.o)
        with self.assertRaises(Rejected):self.c.ingest(p,op,NOW)
    def test_08_scope(self):
        p=uid();e,r=self.c.enroll(p,NOW,False);s=Spool(p,e,r)
        with self.assertRaises(Rejected):self.c.ingest(p,s.add("open",opening()),NOW)
    def test_09_bad_ack(self):
        self.s.add("open",self.o);a=self.send(False);a["digest"]="bad"
        with self.assertRaises(Rejected):self.s.ack(a)
        self.assertEqual(self.s.count(),1)
    def test_10_ack_wrong_epoch(self):
        self.s.add("open",self.o);a=self.send(False);a["epoch"]=uid()
        with self.assertRaises(Rejected):self.s.ack(a)
    def test_11_duplicate_ack(self):
        self.s.add("open",self.o);a=self.send();self.assertFalse(self.s.ack(a))
    def test_12_ack_out_of_order(self):
        self.s.add("open",self.o);b=self.s.add("batch",batch(self.g))
        with self.assertRaises(Rejected):self.s.ack(dict(peer=self.p,epoch=self.epoch,revision=self.rev,seq=2,op_id=b["op_id"],digest=digest(b),result="committed"))
    def test_13_multiple_spans_atomic(self):
        self.start();a=batch(self.g,spans=[span(),span(11000,20000)])
        self.s.add("batch",a)
        with self.assertRaises(Rejected):self.send()
        self.assertEqual(len(self.c.coverage(self.p)),0)
        self.assertEqual(self.c.grant(self.p)["cursor"],1)
    def test_14_explicit_gap(self):
        self.start();self.s.add("batch",batch(self.g,spans=[span(),span(10000,30000,"unknown",None,"missing"),span(30000,40000)]));self.send()
        self.assertEqual([x["coverage"] for x in self.c.coverage(self.p)],["observed","unknown","observed"])
    def test_15_private_no_subject(self):
        self.start();self.s.add("batch",batch(self.g,spans=[span(coverage="redacted",reason="privacy")]))
        with self.assertRaises(Rejected):self.send()
    def test_16_privacy_gap(self):
        self.start();self.s.add("batch",batch(self.g,spans=[span(coverage="redacted",subject=None,reason="privacy")]));self.send()
        self.assertIsNone(self.c.coverage(self.p)[0]["subject_key"])
    def test_17_revoke(self):
        self.start();op=self.s.add("batch",batch(self.g));self.c.revoke(self.p)
        with self.assertRaises(Rejected):self.c.ingest(self.p,op,NOW)
    def test_18_purge_no_resurrection(self):
        self.start();old=self.s.add("batch",batch(self.g));self.send()
        self.c.revoke(self.p,purge=True);self.assertFalse(self.c.coverage(self.p))
        e,r=self.c.enroll(self.p,NOW)
        with self.assertRaises(Rejected):self.c.ingest(self.p,old,NOW)
        self.assertFalse(self.c.coverage(self.p))
    def test_19_reenroll_new_epoch(self):
        self.c.revoke(self.p);e,r=self.c.enroll(self.p,NOW);self.assertNotEqual(e,self.epoch);self.assertGreater(r,self.rev)
    def test_20_open_before_close(self):
        self.start();self.s.add("open",opening())
        with self.assertRaises(sqlite3.IntegrityError):self.send()
    def test_21_restart_order(self):
        self.data();self.s.add("close",close(self.g,reason="restart"));self.send();self.s.add("open",opening());self.send()
        self.assertEqual(self.c.grant(self.p)["cursor"],4)
    def test_22_closed_generation(self):
        self.data();self.s.add("close",close(self.g));self.send();self.s.add("batch",batch(self.g,2,[span(10000,20000)]))
        with self.assertRaises(Rejected):self.send()
    def test_23_wrong_generation_peer(self):
        self.start();p=uid();e,r=self.c.enroll(p,NOW);s=Spool(p,e,r)
        with self.assertRaises(Rejected):self.c.ingest(p,s.add("batch",batch(self.g)),NOW)
    def test_24_wrong_batch_seq(self):
        self.start();self.s.add("batch",batch(self.g,3))
        with self.assertRaises(Rejected):self.send()
    def test_25_bad_close_tail(self):
        self.data();self.s.add("close",close(self.g,20000))
        with self.assertRaises(Rejected):self.send()
    def test_26_future_data(self):
        self.start();self.s.add("batch",batch(self.g,spans=[span(0,1000000)]))
        with self.assertRaises(Rejected):self.send()
    def test_27_old_open(self):
        self.s.add("open",opening(anchor=NOW-MAX_HISTORY_MS-1))
        with self.assertRaises(Rejected):self.send()
    def test_28_oversize(self):
        with self.assertRaises(Rejected):self.s.add("open",{"x":"x"*MAX_FRAME})
    def test_29_bounded_spool(self):
        s=Spool(self.p,self.epoch,self.rev,max_ops=1);s.add("open",self.o)
        with self.assertRaises(Rejected):s.add("batch",batch(self.g))
        self.assertEqual(s.count(),1);self.assertEqual(s.state()["next_seq"],2)
    def test_30_durable_reconnect(self):
        with tempfile.TemporaryDirectory() as d:
            cp=os.path.join(d,"core");sp=os.path.join(d,"phone")
            c=Core(cp);p=uid();e,r=c.enroll(p,NOW);s=Spool(p,e,r,sp);o=opening();s.add("open",o);a=c.ingest(p,s.head(),NOW);s.ack(a);s.add("batch",batch(o["generation_id"]));a=c.ingest(p,s.head(),NOW);c.db.close();s.db.close()
            c=Core(cp);s=Spool(p,e,r,sp);self.assertEqual(c.ingest(p,s.head(),NOW),a);s.ack(a);self.assertEqual(s.count(),0);self.assertEqual(len(c.coverage(p)),1);c.db.close();s.db.close()
    def test_31_unsupported_version(self):
        op=self.s.add("open",self.o);op["version"]=99
        with self.assertRaises(Rejected):self.c.ingest(self.p,op,NOW)
    def test_32_backfill_not_live(self):
        a=self.data();self.assertEqual(a["origin"],"backfill")
    def test_33_op_id_reuse(self):
        pre=self.s.add("open",self.o);self.send();op=self.s.add("batch",batch(self.g));op["op_id"]=pre["op_id"]
        with self.assertRaises(Rejected):self.c.ingest(self.p,op,NOW)
    def test_34_clock_sample(self):
        self.assertEqual(clock_quality(1000,1110,1120,1030),{"offset_ms":100.0,"round_trip_ms":20,"network_uncertainty_ms":10.0})
    def test_35_clock_invalid(self):
        for x in [(1000,1110,1120,990),(1000,1110,1100,1050),(1000,1110,2110,1050),(1000,1110,1120,4000)]:self.assertIsNone(clock_quality(*x))

class LeaseTests(unittest.TestCase):
    def setUp(self):
        self.p,self.e,self.s=uid(),uid(),uid();self.l=LeaseGate(self.p,self.e,1)
    def cmd(self,mono=1000,**kw):
        c={"id":uid(),"session":self.s,"peer":self.p,"epoch":self.e,"grant":1,"revision":1,"action":"apply","remaining_ms":120000,"nonce":self.l.poll(mono)}
        c.update(kw);return c
    def test_36_fresh(self):
        c=self.cmd();self.assertEqual(self.l.apply(c,2000),"applied");self.assertEqual(self.l.lease["until"],121000)
    def test_37_delayed_cannot_extend(self):
        c=self.cmd(remaining_ms=1000);self.assertEqual(self.l.apply(c,2500),"expired")
    def test_38_stale_poll(self):
        c=self.cmd()
        with self.assertRaises(Rejected):self.l.apply(c,19000)
    def test_39_nonce_replay(self):
        c=self.cmd();self.l.apply(c,2000)
        with self.assertRaises(Rejected):self.l.apply(c,2001)
    def test_40_new_nonce_duplicate_no_extension(self):
        c=self.cmd();self.l.apply(c,2000);end=self.l.lease["until"];c["nonce"]=self.l.poll(3000);c["remaining_ms"]=110000
        self.assertEqual(self.l.apply(c,4000),"applied");self.assertEqual(self.l.lease["until"],end)
    def test_41_lease_expires_offline(self):
        self.l.apply(self.cmd(),1000);self.assertFalse(self.l.active(121000))
        self.assertEqual(self.l.apply(self.cmd(122000),123000),"stale")
    def test_42_manual_stop(self):
        self.l.apply(self.cmd(),1000);self.l.stop()
        self.assertEqual(self.l.apply(self.cmd(2000),2000),"stale")
        self.assertFalse(self.l.active(2000))
    def test_43_pending_stop(self):
        c=self.cmd();self.l.stop()
        with self.assertRaises(Rejected):self.l.apply(c,1100)
        self.assertEqual(self.l.apply(self.cmd(2000),2100),"stale")
    def test_44_revoke(self):
        c=self.cmd();self.l.revoke()
        with self.assertRaises(Rejected):self.l.apply(c,1000)
    def test_45_wrong_grant(self):
        c=self.cmd(grant=2)
        with self.assertRaises(Rejected):self.l.apply(c,1000)
    def test_46_wrong_peer(self):
        c=self.cmd(peer=uid())
        with self.assertRaises(Rejected):self.l.apply(c,1000)
    def test_47_release_before_apply(self):
        self.l.apply(self.cmd(action="release",revision=2),1000)
        self.assertEqual(self.l.apply(self.cmd(2000),2000),"stale")
    def test_48_release_other(self):
        self.l.apply(self.cmd(),1000)
        self.l.apply(self.cmd(2000,session=uid(),action="release"),2000)
        self.assertTrue(self.l.active(2000))
    def test_49_excess_ttl(self):
        with self.assertRaises(Rejected):self.l.apply(self.cmd(remaining_ms=MAX_LEASE_MS+1),1000)
    def test_50_reboot_blocks(self):
        self.l.apply(self.cmd(),1000);self.l.reboot()
        self.assertFalse(self.l.active(1));self.assertEqual(self.l.apply(self.cmd(5),5),"stale")
    def test_51_conflict(self):
        self.l.apply(self.cmd(),1000);self.assertEqual(self.l.apply(self.cmd(2000,session=uid()),2000),"conflict")
    def test_52_new_explicit_arm(self):
        self.l.apply(self.cmd(),1000);self.l.stop();self.l.arm()
        self.assertEqual(self.l.apply(self.cmd(2000,session=uid(),revision=2),2000),"applied")

class TLSLabTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):cls.lab=Lab()
    @classmethod
    def tearDownClass(cls):cls.lab.close()
    def test_53_mutual_tls(self):
        r=self.lab.request(self.lab.phone);self.assertEqual(r.get("reply"),"OK");self.assertEqual(r["client_version"],"TLSv1.3")
    def test_54_without_client_cert(self):
        self.assertNotEqual(self.lab.request().get("reply"),"OK")
    def test_55_wrong_client_ca(self):
        self.assertNotEqual(self.lab.request(self.lab.foreign).get("reply"),"OK")
    def test_56_wrong_server_ca(self):
        self.assertNotEqual(self.lab.request(self.lab.phone,trust=self.lab.other).get("reply"),"OK")
    def test_57_hostname_mismatch(self):
        self.assertNotEqual(self.lab.request(self.lab.phone,hostname="wrong.test").get("reply"),"OK")
    def test_58_trusted_but_unenrolled(self):
        self.assertEqual(self.lab.request(self.lab.unenrolled).get("reply"),"DENIED")
    def test_59_revoked_certificate(self):
        self.lab.allowed.clear()
        try:self.assertEqual(self.lab.request(self.lab.phone).get("reply"),"DENIED")
        finally:self.lab.allowed.add(self.lab.phone[2])
class PairingTests(unittest.TestCase):
    def setUp(self):
        self.g=PairingGate();self.i,self.t=self.g.create(1000);self.fp="a"*64
    def claim(self,**kw):
        a=dict(inv=self.i,token=self.t,csr_fp=self.fp,scopes=["usage:write","snapshot:read"],now=2000);a.update(kw)
        return self.g.claim(**a)
    def test_60_pending_requires_approval(self):
        with self.assertRaises(Rejected):self.g.approve(self.i,self.fp,["usage:write"],2000)
        self.assertTrue(self.claim())
        self.assertEqual(self.g.approve(self.i,self.fp,["usage:write"],3000),["usage:write"])
    def test_61_one_use(self):
        self.claim();self.assertFalse(self.claim());self.g.approve(self.i,self.fp,["usage:write"],3000)
        with self.assertRaises(Rejected):self.g.approve(self.i,self.fp,["usage:write"],4000)
    def test_62_expiry(self):
        self.assertFalse(self.claim(now=121000))
    def test_63_approval_expiry(self):
        self.claim()
        with self.assertRaises(Rejected):self.g.approve(self.i,self.fp,["usage:write"],121000)
    def test_64_wrong_token_attempt_limit(self):
        for _ in range(5):self.assertFalse(self.claim(token="0"*64))
        self.assertFalse(self.claim())
    def test_65_cancel(self):
        self.g.cancel(self.i);self.assertFalse(self.claim())
    def test_66_no_scope_escalation(self):
        self.claim()
        with self.assertRaises(Rejected):self.g.approve(self.i,self.fp,["focus:receive"],3000)
    def test_67_key_binding(self):
        self.claim()
        with self.assertRaises(Rejected):self.g.approve(self.i,"b"*64,["usage:write"],3000)
if __name__=="__main__":unittest.main(verbosity=2)
