from analytics import *
from dataclasses import replace
from math import isclose
import random, sys
from pathlib import Path
M=MINUTE
D=24*60*M
def sl(a,b,alignment="aligned",category="study.lecture",project="bio",engagement="interactive_evidence",confidence="high",**kw):
    return Slice(a*M,b*M,category,project,engagement,alignment,confidence,**kw)
def pl(target=120,windows=((0,120),),breaks=(),outcomes=(Outcome("major",4,1),Outcome("small",1,0)),**kw):
    return Plan(0,D,tuple((a*M,b*M) for a,b in windows),tuple((a*M,b*M) for a,b in breaks),target*M,outcomes,**kw)
def eq(a,b):
    if isinstance(a,float) or isinstance(b,float):assert isclose(a,b,abs_tol=1e-8),(a,b)
    else:assert a==b,(a,b)
def check(name,f):f();print("PASS",name)
def fails(f):
    try:f()
    except ValueError:return
    raise AssertionError("expected rejection")
def main():
    standard=[sl(0,90),sl(90,110,"unplanned","development.coding","lifeos"),sl(110,120,"off_plan_candidate","entertainment.short_form",None)]
    p=pl()
    def exact():
        r=evaluate(p,standard)
        eq(r["status"],"complete");eq(r["score"],77.5);eq(r["elapsed"]["known_alignment"],.75)
        eq(r["elapsed"]["aligned_ms"],90*M);eq(r["outcomes"]["lower"],.8)
    check("01 exact example weighted score 77.5",exact)
    missing=[sl(0,90),sl(90,100,"unplanned","development.coding","lifeos")]
    def missing_data():
        r=evaluate(p,missing)
        eq(r["status"],"range");assert r["score"] is None
        eq(r["elapsed"]["coverage"],100/120);eq(r["score_range"][0],77.5);eq(r["score_range"][1],85+5/6)
    check("02 missing evidence creates range, not fabricated precise score",missing_data)
    def insufficient():
        r=evaluate(p,[sl(0,60)]);eq(r["status"],"insufficient_evidence");assert r["score"] is None
    check("03 low coverage withholds a score",insufficient)
    def none():
        r=evaluate(p,[]);eq(r["status"],"insufficient_evidence")
        eq(r["elapsed"]["unknown_ms"],120*M);eq(r["elapsed"]["coverage"],0);assert r["score"] is None
    check("04 no tracking data is uncertainty, not zero performance",none)
    def incomplete_day():
        r=evaluate(p,standard,now=60*M,finalized=False);eq(r["status"],"in_progress");assert r["score"] is None
        eq(r["elapsed"]["scope_ms"],60*M);eq(r["elapsed"]["coverage"],1);eq(r["aligned_target_progress"],.5)
    check("05 live day excludes future scope and is not scored",incomplete_day)
    check("06 no plan yields analytics without score",lambda:eq(unplanned_day(standard,0,D)["status"],"no_plan"))
    def rest():
        r=evaluate(replace(p,rest_day=True),[]);eq(r["status"],"rest_day");assert r["score"] is None
    check("07 rest day not a zero or broken streak",rest)
    def breaks():
        pp=pl(target=90,windows=((0,120),),breaks=((30,60),))
        rows=[sl(0,30),sl(30,60,"break","rest.break",None),sl(60,120)]
        r=evaluate(pp,rows);eq(r["elapsed"]["scope_ms"],90*M);eq(r["elapsed"]["aligned_ms"],90*M);eq(r["elapsed"]["coverage"],1)
        eq(r["focus"]["longest_bout_ms"],60*M);eq(r["focus"]["aligned_bouts"],2)
    check("08 planned breaks excluded from numerator and denominator",breaks)
    def capped():
        pp=pl(target=60,windows=((0,120),),outcomes=(Outcome("x",1,1),))
        r=evaluate(pp,[sl(0,120)]);eq(r["score"],100);eq(r["components"]["attainment"]["high"],1)
        r2=evaluate(pp,[sl(0,180)]);eq(r2["score"],100);eq(r2["raw"]["evidence_qualified_ms"],180*M)
    check("09 target attainment cannot exceed 100 or reward overtime",capped)
    def task_weights():
        o=outcomes_summary([Outcome("a",3,1),Outcome("b",2,.5),Outcome("c",1,0)])
        eq(o["lower"],4/6);eq(o["completed_tasks"],1)
    check("10 weighted milestones, not just task count",task_weights)
    def missing_status():
        pp=replace(p,outcomes=(Outcome("a",4,1),Outcome("b",1,None)))
        r=evaluate(pp,standard);eq(r["status"],"range");eq(r["outcomes"]["coverage"],.8);eq(r["outcomes"]["lower"],.8);eq(r["outcomes"]["upper"],1)
        assert r["score"] is None
    check("11 unavailable task status is not treated as incomplete",missing_status)
    def low_task_cov():
        pp=replace(p,outcomes=(Outcome("a",1,1),Outcome("b",4,None)))
        r=evaluate(pp,standard);eq(r["status"],"insufficient_evidence")
    check("12 missing outcome evidence does not silently redistribute weights",low_task_cov)
    def no_outcomes():
        r=evaluate(replace(p,outcomes=()),standard);eq(r["status"],"not_scored");eq(r["reason"],"no_planned_outcomes")
    check("13 missing configured task component cannot be silently omitted",no_outcomes)
    def outcomes_only():
        r=evaluate(pl(target=0,windows=(),weights={"outcomes":100}),[])
        eq(r["score"],80)
    check("14 explicitly configured outcome-only plan works without tracking",outcomes_only)
    def no_scope():
        r=evaluate(pl(windows=()),standard);eq(r["status"],"not_scored");eq(r["reason"],"no_evaluation_scope")
    check("15 flexible day without evaluation window does not use 24h denominator",no_scope)
    check("16 unattainable scheduled goal flagged as inconsistent plan",lambda:eq(evaluate(pl(target=200),standard)["reason"],"missing_or_inconsistent_time_target"))
    check("17 duplicate outcome IDs rejected",lambda:fails(lambda:outcomes_summary([Outcome("x",1,1),Outcome("x",1,1)])))
    check("18 invalid weights rejected",lambda:fails(lambda:evaluate(replace(p,weights={"outcomes":90}),standard)))
    check("19 overlapping canonical person intervals rejected",lambda:fails(lambda:evaluate(p,[sl(0,80),sl(70,120)])))
    def passive():
        pp=pl(target=60,windows=((0,60),))
        r=evaluate(pp,[sl(0,20,engagement="passive_supported"),sl(20,40),sl(40,60,engagement="idle_unverified")])
        eq(r["elapsed"]["aligned_passive_ms"],20*M);eq(r["elapsed"]["aligned_interactive_ms"],20*M);eq(r["elapsed"]["unknown_ms"],20*M)
    check("20 passive exposure distinct from interactive and unverified time",passive)
    def low_conf():
        pp=pl(target=60,windows=((0,60),))
        r=evaluate(pp,[sl(0,60,"off_plan_candidate","digital.browser",None,confidence="low")])
        eq(r["elapsed"]["off_plan_ms"],0);eq(r["elapsed"]["unknown_ms"],60*M)
    check("21 low-confidence distraction not scored as off-plan",low_conf)
    def mixed():
        pp=pl(target=60,windows=((0,60),))
        r=evaluate(pp,[sl(0,60,"conflict","mixed",None,confidence="unknown")])
        eq(r["elapsed"]["unknown_reasons_ms"]["conflict"],60*M)
    check("22 conflicting cross-device data is not scored as distraction",mixed)
    def manual_test():
        ms=[Manual(60*M,120*M,"study.reading","bio","aligned"),Manual(30*M,80*M,"study.reading","bio","aligned")]
        pp=replace(p,include_confirmed_self_report=True)
        r=evaluate(pp,[sl(0,60)],manual=ms)
        eq(r["elapsed"]["aligned_ms"],120*M);eq(r["elapsed"]["aligned_self_reported_ms"],60*M);eq(r["elapsed"]["aligned_interactive_ms"],60*M)
    check("23 opt-in offline study credited once, provenance preserved",manual_test)
    def manual_off():
        r=evaluate(p,[sl(0,60)],manual=[Manual(60*M,120*M,"study.reading","bio","aligned")])
        eq(r["elapsed"]["aligned_self_reported_ms"],0);eq(r["elapsed"]["unknown_ms"],60*M)
    check("24 manual records do not enter score without policy opt-in",manual_off)
    def manual_conflict():
        pp=replace(p,include_confirmed_self_report=True)
        r=evaluate(pp,[sl(0,60,"off_plan_candidate","entertainment.short_form",None)],manual=[Manual(0,120*M,"study.reading","bio","aligned")])
        eq(r["elapsed"]["off_plan_ms"],60*M);eq(r["elapsed"]["aligned_self_reported_ms"],60*M)
        r2=evaluate(pp,[sl(0,120,"conflict","mixed",None,confidence="unknown")],manual=[Manual(0,120*M,"study.reading","bio","aligned")])
        eq(r2["elapsed"]["unknown_ms"],120*M)
    check("25 manual entry cannot silently overwrite known conflict or off-plan evidence",manual_conflict)
    def manual_disagree():
        r=evaluate(replace(p,include_confirmed_self_report=True),[],manual=[Manual(0,120*M,"study.reading","bio","aligned"),Manual(0,120*M,"development.coding","lifeos","unplanned")])
        eq(r["elapsed"]["unknown_reasons_ms"]["manual_conflict"],120*M)
    check("26 conflicting manual entries remain unknown",manual_disagree)
    def devices():
        r=evaluate(p,standard,device_usage={"PC":[(0,45*M)],"Phone":[(40*M,55*M)]})
        eq(r["raw"]["device_usage_ms"],{"PC":45*M,"Phone":15*M});eq(r["raw"]["observed_device_union_ms"],55*M)
        assert evaluate(p,standard)["raw"]["observed_device_union_ms"] is None
    check("27 device-use totals unioned, absent device telemetry not zero",devices)
    def session():
        rows=[sl(0,30),sl(30,45,category="study.research"),sl(45,50,"off_plan_candidate","entertainment.short_form",None),sl(50,55,"unplanned","development.coding","lifeos"),sl(55,120)]
        r=evaluate(p,rows)
        eq(r["focus"]["aligned_bouts"],2);eq(r["focus"]["longest_bout_ms"],65*M);eq(r["focus"]["off_plan_episodes"],1)
        eq(r["focus"]["observed_recovery_ms"],[5*M])
    check("28 supporting task switches preserve focus bout and recovery measured",session)
    def recovery_unknown():
        rows=[sl(0,30),sl(30,35,"off_plan_candidate","entertainment.short_form",None),sl(40,120)]
        r=evaluate(p,rows);eq(r["focus"]["censored_recoveries"],1);eq(r["focus"]["observed_recovery_ms"],[])
    check("29 recovery through missing data is censored",recovery_unknown)
    def boundary():
        rows=[sl(0,60),sl(60,120,hard_boundary=True)]
        r=evaluate(p,rows);eq(r["focus"]["aligned_bouts"],2);eq(r["focus"]["longest_bout_ms"],60*M)
    check("30 hard generation boundary not bridged",boundary)
    def progress():
        segments=[Playback(0,20*M,0,40*M,2),Playback(20*M,21*M,40*M,100*M,1,state="seek"),
                  Playback(21*M,31*M,20*M,40*M,2),Playback(31*M,41*M,40*M,60*M,2)]
        r=lecture_progress(60*M,segments,"not_confirmed")
        eq(r["unique_content_ms"],60*M);eq(r["verified_playback_wall_ms"],40*M);eq(r["content_coverage"],1)
        eq(r["completion_status"],"not_confirmed");eq(r["ignored_segments"],1)
    check("31 unique lecture coverage excludes seeks/replays and separate completion",progress)
    def bad_progress():
        r=lecture_progress(60*M,[Playback(0,M,0,30*M,1),Playback(M,2*M,0,M,1,verified=False),Playback(2*M,3*M,M,2*M,1,state="buffer")])
        eq(r["unique_content_ms"],0);eq(r["ignored_segments"],3);assert r["completion_status"] is None
    check("32 invalid leaps, buffer and unverified playback not credited",bad_progress)
    def dst():
        a,b=day_bounds("2026-12-10");eq(b-a,D)
        # Use known DST transition dates for a predictable 23/25h case.
        c,d=day_bounds("2026-03-08","America/New_York");eq(d-c,23*60*M)
        c,d=day_bounds("2026-11-01","America/New_York");eq(d-c,25*60*M)
    check("33 civil-day UTC bounds handle DST",dst)
    def midnight():
        a,b=day_bounds("2026-12-10")
        r=raw_metrics([Slice(b-M,b+M,"study.lecture","bio","interactive_evidence","aligned","high")],a,b)
        eq(r["evidence_qualified_ms"],M)
    check("34 midnight clipping does not count next-day minutes",midnight)
    def randomized():
        rng=random.Random(67)
        for i in range(150):
            rows=[];known=aligned=0
            for n in range(12):
                s=rng.choice(["aligned","unplanned","off_plan_candidate","unknown","conflict"])
                if s in KNOWN:known+=10
                if s=="aligned":aligned+=10
                rows.append(sl(n*10,(n+1)*10,s,category="mixed" if s=="conflict" else "study.lecture",confidence="unknown" if s=="conflict" else "high"))
            r=evaluate(p,rows);m=r["elapsed"]
            eq(m["aligned_ms"],aligned*M);eq(m["scope_ms"]-m["unknown_ms"],known*M)
            eq(m["aligned_ms"]+m["unplanned_ms"]+m["off_plan_ms"]+m["unknown_ms"],120*M)
            lo,hi=r["score_range"];assert 0<=lo<=hi+1e-9<=100+1e-8
    check("35 randomized 150 day partitions conserve time and bounded scores",randomized)
    def weekly_test():
        a=evaluate(p,standard);b=evaluate(p,missing);r=evaluate(replace(p,rest_day=True),[])
        w=weekly([a,b,r]);eq(w["status_counts"],{"complete":1,"range":1,"rest_day":1})
        eq(w["totals"]["scope_ms"],240*M);eq(w["coverage"],220/240);assert not w["daily_scores_averaged"]
    check("36 weekly aggregate uses sums, excludes rest from evaluation scope",weekly_test)
    def phase5_example():
        sys.path.insert(0,str(Path(__file__).parent/"phase5_fixture"))
        from context_engine import Span as S, Plan as ContextPlan, fuse, sanitize_browser
        def z(dev,kind,a,b,state,subject=None,coverage="observed",data=None):
            return S(dev,kind,a*M,b*M,state,subject,coverage,data)
        def av(dev,a,b):return [z(dev,"power",a,b,"awake"),z(dev,"desktop_session",a,b,"unlocked")]
        def browser(a,b,url,ctx=None):
            d=sanitize_browser(url,approved_context=ctx);d.pop("coverage")
            return z("PC","browser",a,b,"focused_tab",data={**d,"browser_app":"app:chrome","window_focused":True,"match_status":"matched"})
        src=[z("PC","power",0,60,"awake"),z("PC","desktop_session",0,50,"unlocked"),z("PC","desktop_session",50,55,"locked"),z("PC","desktop_session",55,60,"unlocked"),
             z("PC","foreground",0,20,"focused","app:student-tracker"),z("PC","lecture_playback",0,20,"playing","lecture:test",data={"surface_app":"app:student-tracker","authenticated_integration":True,"course":"biochemistry","visible":True,"progress_observed":True}),
             z("PC","presence",0,20,"no_input"),z("PC","foreground",20,45,"focused","app:chrome"),z("PC","presence",20,45,"input_seen",coverage="estimated"),
             browser(20,30,"https://www.youtube.com/watch?v=BIO_TEST_01"),browser(30,37,"https://github.com/demo/urt-practice-tool"),
             browser(37,42,"https://youtube.com/shorts/a"),browser(42,45,"https://chatgpt.com/c/example","chatgpt.study.biochemistry"),
             z("PC","foreground",45,50,"focused","app:pdf"),z("PC","presence",45,50,"no_input"),z("PC","foreground",55,60,"focused","app:vscode"),z("PC","presence",55,60,"input_seen",coverage="estimated"),
             *av("PHONE",33,38),z("PHONE","android_app",33,38,"foreground","android:sample.game"),z("PHONE","presence",33,38,"input_seen",coverage="estimated")]
        cp=ContextPlan(allowed_categories=("study",),allowed_projects=("biochemistry",),blocked_categories=("entertainment.short_form",))
        trace=fuse(src,0,60*M,plan=cp)
        canonical=[Slice(a,b,d.category,d.project,d.engagement,d.alignment,d.confidence) for a,b,d,_ in trace]
        r=evaluate(pl(target=60,windows=((0,60),)),canonical)
        m=r["elapsed"];eq(m["aligned_ms"],33*M);eq(m["unplanned_ms"],8*M);eq(m["off_plan_ms"],4*M);eq(m["unknown_ms"],15*M)
        eq(r["status"],"insufficient_evidence");eq(m["coverage"],.75)
        print("Phase 5 one-hour fixture: 33 aligned, 8 unplanned, 4 off-plan, 15 unknown/conflict; coverage 75%, score withheld")
    check("37 consumes unchanged Phase 5 classifier output",phase5_example)
    def merged_windows():
        pp=pl(target=90,windows=((0,90),(60,120)),breaks=((30,50),(40,60)))
        r=evaluate(pp,[sl(0,120)])
        eq(r["elapsed"]["scope_ms"],90*M);eq(r["elapsed"]["aligned_ms"],90*M)
    check("38 overlapping windows and breaks union without double counting",merged_windows)
    def bounds_refined():
        r=evaluate(p,missing)
        for actual in (sl(100,120),sl(100,120,"unplanned","development.coding","lifeos")):
            q=evaluate(p,missing+[actual])
            assert r["score_range"][0]<=q["score"]<=r["score_range"][1]
    check("39 resolved evidence yields a score inside prior uncertainty bounds",bounds_refined)
    def invalid_lecture():
        r=lecture_progress(60*M,[Playback(0,2*M,-M,M,1),Playback(2*M,4*M,59*M,61*M,1)])
        eq(r["unique_content_ms"],0);eq(r["verified_playback_wall_ms"],0)
    check("40 out-of-bounds content cannot inflate playback wall time",invalid_lecture)
    def optional_private_report():
        pp=replace(p,include_confirmed_self_report=True)
        rs=[sl(0,120,"not_attributed","private",None,engagement="private",confidence="unknown")]
        r=evaluate(pp,rs,manual=[Manual(0,120*M,"study.reading","bio","aligned")])
        eq(r["elapsed"]["aligned_self_reported_ms"],120*M)
        eq(r["raw"]["evidence_qualified_ms"],0)
    check("41 approved independent manual record does not recreate private telemetry",optional_private_report)
    # Compare illustrative complete, missing, insufficient scenarios.
    print("SYNTHETIC SCORE EXAMPLES")
    for name,pp,rows in [("complete evidence",p,standard),("partial evidence",p,missing),("insufficient evidence",p,[sl(0,60)]),
                         ("planned rest",replace(p,rest_day=True),[])]:
        r=evaluate(pp,rows)
        print(name,"|",r["status"],"|", r["score"],"|",r["score_range"])
    print("All 41 checks passed. Synthetic reference only; no actual personal data or Windows engine.")
if __name__=="__main__":main()
