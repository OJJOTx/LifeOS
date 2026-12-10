import unittest, tempfile, time, random, copy, os
from pathlib import Path
from PIL import Image
from desktop_model import *
from render_wallpaper import render, atomic_png, demo_snapshot, dur
NOW=demo_snapshot()["as_of_ms"]

class ProjectChecks(unittest.TestCase):
    def setUp(self):self.s=demo_snapshot()
    def test_01_default_generic_alias(self):
        v=project(self.s);self.assertEqual(v["tasks"][0]["label"],"Planned task 1");self.assertEqual(v["score"]["state"],"hidden")
    def test_02_approved_alias(self):
        self.assertEqual(project(self.s,True)["tasks"][0]["label"],"Lecture 04")
    def test_03_unapproved_alias(self):
        self.s["wallpaper_tasks"][0]["alias_approved"]=False;self.assertEqual(project(self.s,True)["tasks"][0]["label"],"Planned task 1")
    def test_04_unsafe_alias(self):
        for label in ("https://example.com/path","C:\\secret","person@example.org","name\u202e","x"*65):
            self.s["wallpaper_tasks"][0]["public_alias"]=label;self.assertEqual(project(self.s,True)["tasks"][0]["label"],"Planned task 1")
    def test_05_raw_fields_not_projected(self):
        self.s["raw_history"]="private";v=project(self.s,True);self.assertNotIn("private",str(v).lower());self.assertNotIn("active_goal",v)
    def test_06_privacy_neutral(self):
        self.s["privacy"]["paused"]=True;self.assertEqual(project(self.s,True,True),{"mode":"privacy","reason":"Tracking paused"})
    def test_07_projection_required(self):
        self.s["privacy"]["projection"]="dashboard"
        with self.assertRaises(Rejected):project(self.s)
    def test_08_no_phone_false_applied(self):
        self.assertEqual(project(self.s)["phone"],"unavailable")
    def test_09_phone_live_fresh(self):
        self.s["health"]["android"]="available";self.s["focus"]["phone_confirmed_fresh"]=True;self.assertEqual(project(self.s)["phone"],"applied")
    def test_10_phone_available_but_stale(self):
        self.s["health"]["android"]="available";self.assertEqual(project(self.s)["phone"],"unavailable")
    def test_11_final_score_not_live(self):
        self.s["score"]={"status":"complete","value":99};self.assertIsNone(project(self.s,False,True)["score"]["text"])
    def test_12_final_exact(self):
        self.s["score"]={"status":"complete","value":80};self.s["plan_status"]="complete";self.s["focus"]["state"]="ended";self.assertEqual(project(self.s,False,True)["score"]["text"],"80")
    def test_13_final_range(self):
        self.s["score"]={"status":"range","lower":76.2,"upper":83};self.s["plan_status"]="range";self.s["focus"]["state"]="ended";self.assertEqual(project(self.s,False,True)["score"]["text"],"76.2–83")
    def test_14_invalid_range(self):
        self.s["score"]={"status":"range","lower":90,"upper":80};self.s["plan_status"]="range"
        with self.assertRaises(Rejected):project(self.s,False,True)
    def test_15_score_insufficient(self):
        self.s["score"]={"status":"insufficient_evidence","value":96};self.assertIsNone(project(self.s,False,True)["score"]["text"])
    def test_16_no_plan(self):
        self.s["plan_status"]="no_plan";self.s["focus"]["state"]="idle";v=project(self.s)
        self.assertEqual(v["mode"],"no_plan");self.assertIsNone(v["aligned_ms"]);self.assertIsNone(v["target_ms"])
    def test_17_rest(self):
        self.s["plan_status"]="rest_day";self.s["focus"]["state"]="idle";v=project(self.s)
        self.assertEqual(v["mode"],"rest");self.assertIsNone(v["target_ms"])
    def test_18_no_missing_as_zero(self):
        self.s["study"]={"aligned_ms":None,"target_ms":None,"coverage":None};self.assertIsNone(project(self.s)["aligned_ms"]);self.assertEqual(dur(None),"—")
    def test_19_invalid_counts(self):
        self.s["outcomes"]["completed"]=10
        with self.assertRaises(Rejected):project(self.s)
    def test_20_invalid_negative_or_nan(self):
        for x in (-1,float("nan"),True):
            self.s["study"]["coverage"]=x
            with self.assertRaises(Rejected):project(self.s)
    def test_21_task_cap(self):
        self.s["wallpaper_tasks"]*=4;self.assertEqual(len(project(self.s)["tasks"]),3)
    def test_22_unknown_health(self):
        self.s["health"].pop("android");self.assertEqual(project(self.s)["health"]["android"],"unknown")

class StateChecks(unittest.TestCase):
    def setUp(self):
        self.s=demo_snapshot();self.c=SnapshotController(True,True);self.c.connect("demo-core")
    def first(self):self.c.apply(self.s,1000,NOW)
    def test_23_initial_waiting(self):self.assertEqual(self.c.current(1)["mode"],"offline")
    def test_24_valid_snapshot(self):self.first();self.assertEqual(self.c.current(1000)["mode"],"focus")
    def test_25_stale_ttl(self):self.first();self.assertEqual(self.c.current(181000)["mode"],"offline")
    def test_26_old_asof_reduces_ttl(self):
        self.s["as_of_ms"]=NOW-170000;self.first();self.assertEqual(self.c.current(11000)["mode"],"offline")
    def test_27_future_snapshot_rejected(self):
        self.s["as_of_ms"]=NOW+10000
        with self.assertRaises(Rejected):self.first()
    def test_28_wrong_epoch(self):
        self.s["engine_epoch"]="old"
        with self.assertRaises(Rejected):self.first()
    def test_29_old_sequence(self):
        self.first();self.s["snapshot_seq"]-=1
        with self.assertRaises(Rejected):self.first()
    def test_30_new_epoch_reset(self):
        self.first();self.c.connect("new-core");self.s["engine_epoch"]="new-core";self.s["snapshot_seq"]=0;self.first();self.assertEqual(self.c.current(1000)["mode"],"focus")
    def test_31_disconnect_clears(self):self.first();self.c.disconnect();self.assertEqual(self.c.current(1000)["mode"],"offline")
    def test_32_lock_requires_fresh(self):
        self.first();self.c.set_locked(True);self.assertEqual(self.c.current(1000)["mode"],"privacy");self.c.set_locked(False);self.assertEqual(self.c.current(1000)["mode"],"offline")
    def test_33_privacy_toggle_requires_fresh(self):
        self.first();self.c.set_privacy(True);self.assertEqual(self.c.current(1000)["mode"],"privacy");self.c.set_privacy(False);self.assertEqual(self.c.current(1000)["mode"],"offline")
    def test_34_bad_projection_fails_closed(self):
        self.first();self.s["snapshot_seq"]+=1;self.s["privacy"]["projection"]="full"
        with self.assertRaises(Rejected):self.first()
        self.assertEqual(self.c.current(1000)["mode"],"offline")
    def test_35_backwards_mono(self):self.first();self.assertEqual(self.c.current(900)["mode"],"offline")

class RefreshChecks(unittest.TestCase):
    def setUp(self):self.g=RefreshGate();self.v=project(demo_snapshot())
    def commit(self):
        ok,h=self.g.decision(self.v,"A",1000);self.assertTrue(ok);self.g.committed(self.v,h,1000)
    def test_36_dedup(self):self.commit();self.assertFalse(self.g.decision(self.v,"A",90000)[0])
    def test_37_throttle(self):
        self.commit();self.v["completed"]=3;self.assertFalse(self.g.decision(self.v,"A",1100)[0]);self.assertTrue(self.g.decision(self.v,"A",61000)[0])
    def test_38_privacy_urgent(self):
        self.commit();self.g.suppressed=True;self.assertTrue(self.g.decision({"mode":"privacy"},"A",1100)[0])
    def test_39_offline_urgent(self):
        self.commit();self.assertTrue(self.g.decision({"mode":"offline"},"A",1001)[0])
    def test_40_fullscreen_suppression(self):
        self.commit();self.g.suppressed=True;self.v["completed"]=3;self.assertFalse(self.g.decision(self.v,"A",70000)[0])
    def test_41_layout_change(self):
        self.commit();self.assertTrue(self.g.decision(self.v,"B",1100,forced=True)[0])
    def test_42_no_commit_no_hash(self):
        a=self.g.decision(self.v,"A",1000);b=self.g.decision(self.v,"A",1000);self.assertEqual(a,b)

class LayoutTests(unittest.TestCase):
    def test_43_laptop_resolutions(self):
        for w,h in [(1366,768),(1920,1080),(2560,1440),(3840,2160)]:
            m=Monitor(w,h,(0,0,w,h-40));g=m.layout();self.assertEqual(g["kind"],"wide");self.assertGreaterEqual(g["rect"][0],w*.25)
    def test_44_portrait(self):
        self.assertEqual(Monitor(1080,1920,(0,0,1080,1880)).layout()["kind"],"compact")
    def test_45_left_taskbar(self):
        m=Monitor(1920,1080,(80,0,1920,1080));self.assertGreaterEqual(m.layout()["rect"][0],80+(1920-80)*.25)
    def test_46_right_icon_zone(self):
        m=Monitor(1920,1080,(0,0,1920,1040),.25,"right");self.assertLessEqual(m.layout()["rect"][2],1440)
    def test_47_layout_random_bounds(self):
        r=random.Random(9)
        for _ in range(150):
            w,h=r.randint(640,3840),r.randint(480,2160);m=Monitor(w,h,(0,0,w,h-40),r.random()*.35,r.choice(["left","right","none"]));g=m.layout()
            x,y,u,v=g["rect"];l,t,rr,b=g["safe"];self.assertTrue(x>=l-1e-6 and y>=t-1e-6 and u<=rr+1e-6 and v<=b+1e-6)
    def test_48_bad_geometry(self):
        for m in (Monitor(10,20,(0,0,10,20)),Monitor(1920,1080,(0,0,1921,1080))):
            with self.assertRaises(Rejected):m.layout()
    def test_49_size_render_deterministic(self):
        v=project(demo_snapshot(),True,True);m=Monitor(1366,768,(0,0,1366,728));a=render(v,m);b=render(v,m)
        self.assertEqual(a.size,(1366,768));self.assertEqual(a.tobytes(),b.tobytes())
    def test_50_neutral_renders_same_no_private(self):
        s=demo_snapshot();s["privacy"]["paused"]=True;a=project(s,True,True);s["wallpaper_tasks"][0]["public_alias"]="Changed";b=project(s,True,True)
        m=Monitor(1366,768,(0,0,1366,728));self.assertEqual(render(a,m).tobytes(),render(b,m).tobytes())
    def test_51_atomic_file(self):
        with tempfile.TemporaryDirectory() as d:
            p=Path(d)/"frame.png";m=Monitor(1366,768,(0,0,1366,728));atomic_png(render(project(demo_snapshot()),m),p)
            with Image.open(p) as im:self.assertEqual(im.size,(1366,768));im.verify()
            self.assertEqual(list(Path(d).iterdir()),[p])
    def test_52_small_render(self):
        m=Monitor(640,480,(0,0,640,440));self.assertEqual(render(project(demo_snapshot()),m).size,(640,480))

class OwnershipTests(unittest.TestCase):
    def setUp(self):self.a=MockWallpaperAdapter({"A":"a.jpg","B":"b.jpg"});self.o=WallpaperOwnership(self.a)
    def test_53_opt_in_required(self):self.assertEqual(self.o.apply("A","new.png"),"disabled")
    def test_54_apply_restore(self):
        self.o.enable(["A"]);self.assertEqual(self.o.apply("A","new.png"),"applied");self.assertEqual(self.o.disable()["A"],"restored");self.assertEqual(self.a.get("A"),"a.jpg")
    def test_55_external_change(self):
        self.o.enable(["A"]);self.o.apply("A","new.png");self.a.set("A","manual.jpg");self.assertEqual(self.o.apply("A","next.png"),"external-change");self.assertEqual(self.o.disable()["A"],"left-unchanged");self.assertEqual(self.a.get("A"),"manual.jpg")
    def test_56_no_other_monitor(self):
        self.o.enable(["A"]);self.o.apply("A","new.png");self.assertEqual(self.a.get("B"),"b.jpg");self.assertEqual(self.o.apply("B","new.png"),"disabled")
    def test_57_failed_apply(self):
        self.o.enable(["A"]);self.a.fail.add("A");self.assertEqual(self.o.apply("A","new.png"),"failed");self.assertEqual(self.a.get("A"),"a.jpg")
    def test_58_incompatible_mode(self):
        with self.assertRaises(Rejected):self.o.enable(["A"],compatible=False)
    def test_59_restore_failed(self):
        self.o.enable(["A"]);self.o.apply("A","new.png");self.a.fail.add("A");self.assertEqual(self.o.disable()["A"],"restore-failed")
    def test_60_external_before_first_apply(self):
        self.o.enable(["A"]);self.a.set("A","manual.jpg");self.assertEqual(self.o.apply("A","new.png"),"external-change")
class ExtraChecks(unittest.TestCase):
    def test_61_asof_label(self):
        self.assertEqual(project(demo_snapshot())["as_of_label"],"10:00")
    def test_62_heartbeat_no_visual_churn(self):
        s=demo_snapshot();g=RefreshGate();v=project(s);ok,h=g.decision(v,"A",1000);g.committed(v,h,1000);s["as_of_ms"]+=120000
        self.assertFalse(g.decision(project(s),"A",121000)[0])
    def test_63_no_plan_no_tasks(self):
        s=demo_snapshot();s["plan_status"]="no_plan";s["focus"]["state"]="idle";v=project(s,True,True);self.assertEqual(v["tasks"],[]);self.assertIsNone(v["planned"])
    def test_64_no_score_relabeling(self):
        s=demo_snapshot();s["score"]={"status":"complete","value":90};self.assertEqual(project(s,False,True)["score"]["state"],"in_progress")
    def test_65_theme_control(self):
        v=project(demo_snapshot());m=Monitor(640,480,(0,0,640,440));self.assertNotEqual(render(v,m,"paper").tobytes(),render(v,m,"midnight").tobytes())
    def test_66_tiny_layout_rejected(self):
        with self.assertRaises(Rejected):Monitor(320,240,(0,0,320,220),.5).layout()
if __name__=="__main__":unittest.main(verbosity=2)
