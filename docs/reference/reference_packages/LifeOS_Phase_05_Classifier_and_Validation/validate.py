"""Synthetic checks: no actual personal data, browser install or Windows APIs."""
from context_engine import *
from copy import deepcopy
from collections import Counter
import time, sqlite3, uuid, random
M=60000; PC="fixture-pc"; PHONE="fixture-phone"
def row(kind,a,b,state=None,subject=None,coverage="observed",data=None,device=PC,stream="default",generation="default"):
    return Span(device,kind,a,b,state,subject,coverage,data,stream,generation)
def avail(a,b,device=PC):
    return [row("power",a,b,"awake",device=device),row("desktop_session",a,b,"unlocked",device=device)]
def input_seen(a,b,device=PC):
    return row("presence",a,b,"input_seen",coverage="estimated",device=device)
def no_input(a,b,known=True,device=PC):
    return row("presence",a,b,"no_input",data={"input_anchor_known":known},device=device)
def fg(a,b,app="app:chrome",device=PC,**kw):
    return row("foreground" if device==PC else "android_app",a,b,"focused" if device==PC else "foreground",app,device=device,**kw)
def tab(a,b,url,app="app:chrome",**kw):
    sanitized=sanitize_browser(url,private=kw.pop("private",False),approved_context=kw.pop("approved_context",None))
    cov=sanitized.pop("coverage")
    if cov in GAP: return row("browser",a,b,coverage=cov,stream=app)
    extra=kw.pop("extra",{})
    return row("browser",a,b,"focused_tab",coverage=cov,data={**sanitized,"browser_app":app,"window_focused":True,
               "match_status":"matched",**extra},stream=kw.pop("stream",app),**kw)
def lecture(a,b,state="playing",surface="app:student-tracker",course="biochemistry",**extra):
    return row("lecture_playback",a,b,state,"lecture:bio1",data={"surface_app":surface,"authenticated_integration":True,
        "course":course,"visible":True,"progress_observed":True,**extra})
def classify(rows,end=5*M,plan=None,overrides=(),start=0):
    out=fuse(rows,start,end,plan=plan,overrides=overrides)
    assert sum(b-a for a,b,_,_ in out)==end-start
    assert all(b==out[i+1][0] for i,(_,b,_,_) in enumerate(out[:-1]))
    return out
def cd(rows,device=PC): return classify_device(rows,device)
def one(url,**kwargs): return cd(avail(0,M)+[fg(0,M),input_seen(0,M),tab(0,M,url,**kwargs)])
def eq(value,expected): assert value==expected, (value,expected)
def ok(name,fn):
    fn(); print("PASS",name)

def main():
    ok("01 domain + explicit recognized video -> study.lecture",lambda:eq(one("https://www.youtube.com/watch?v=BIO_TEST_01").category,"study.lecture"))
    ok("02 generic YouTube watch -> media, not study",lambda:eq(one("https://youtube.com/watch?v=other").category,"media.video"))
    ok("03 YouTube shorts -> entertainment format",lambda:eq(one("https://www.youtube.com/shorts/abc").category,"entertainment.short_form"))
    ok("04 GitHub repository matches approved URT project",lambda:eq(one("https://github.com/demo/urt-practice-tool/issues?secret=foo").project,"urt-tool"))
    ok("05 generic GitHub leaves project unknown",lambda:eq(one("https://github.com/other/repo").project,None))
    ok("06 generic ChatGPT not automatically productive",lambda:eq(one("https://chatgpt.com/c/opaque-conversation").category,"digital.ai_assistant"))
    ok("07 explicit local ChatGPT project label is honored",lambda:eq(one("https://chatgpt.com/c/opaque",approved_context="chatgpt.project.lifeos").project,"lifeos"))
    ok("08 classroom domain category",lambda:eq(one("https://classroom.google.com/u/0/h").category,"study.course_materials"))
    def sanitization():
        s=sanitize_browser("https://secret-user:secret-pass@github.com/demo/urt-practice-tool/issues?token=secret-token#secret-fragment")
        assert s=={"coverage":"observed","domain":"github.com","rule_version":1,"route_key":"github.project.urt"}
        eq(sanitize_browser("file:///C:/Users/person/secret.pdf"),{"coverage":"unknown","reason":"unsupported_scheme"})
        assert "secret" not in json.dumps(s)
    ok("09 credentials, raw path, queries and fragments not exported",sanitization)
    def spoof():
        assert one("https://youtube.com.evil.example/watch?v=BIO_TEST_01").category=="digital.browser"
        assert one("https://youtube.com@evil.example/watch?v=BIO_TEST_01").category=="digital.browser"
    ok("10 domain spoofing does not match a trusted site",spoof)
    def private():
        eq(sanitize_browser("https://secret.example/x",private=True),{"coverage":"redacted","reason":"privacy"})
        eq(sanitize_browser("https://a.private.example/very-private"),{"coverage":"redacted","reason":"privacy"})
        d=one("https://secret.example/x",private=True); assert d.category=="private" and d.project is None
        assert "secret" not in str(d)
    ok("11 private and excluded domains produce neutral markers only",private)
    def background():
        r=avail(0,M)+[fg(0,M,"app:vscode"),input_seen(0,M),tab(0,M,"https://youtube.com/shorts/a")]
        eq(cd(r).category,"development.coding")
    ok("12 background browser tab cannot overwrite foreground coding",background)
    def no_window():
        d=one("https://youtube.com/watch?v=BIO_TEST_01",extra={"window_focused":False})
        eq(d.category,"digital.browser")
    ok("13 active tab in unfocused window not attributed",no_window)
    def competing_profiles():
        r=avail(0,M)+[fg(0,M),input_seen(0,M),tab(0,M,"https://youtube.com/watch?v=BIO_TEST_01",stream="profile-a"),
            tab(0,M,"https://youtube.com/shorts/a",stream="profile-b")]
        d=cd(r);eq(d.category,"digital.browser");assert "browser_context_ambiguous" in d.reasons
    ok("14 ambiguous browser profiles abstain",competing_profiles)
    def stale():
        d=one("https://youtube.com/watch?v=BIO_TEST_01",extra={"rule_version":0})
        eq(d.category,"media.video")
    ok("15 stale route revision falls back to domain rule",stale)
    def media_only():
        r=avail(0,5*M)+[fg(0,5*M),no_input(0,5*M),tab(0,5*M,"https://youtube.com/watch?v=BIO_TEST_01",extra={"audible":True})]
        eq(cd(r).engagement,"idle_unverified")
    ok("16 audible alone cannot prove passive engagement",media_only)
    def passive():
        r=avail(0,5*M)+[fg(0,5*M),no_input(0,5*M),tab(0,5*M,"https://youtube.com/watch?v=BIO_TEST_01",
            extra={"media_playing":True,"progress_observed":True,"page_visible":True})]
        d=cd(r);eq((d.category,d.engagement),("study.lecture","passive_supported"))
    ok("17 mapped browser lecture with visible progress despite AFK",passive)
    def student():
        r=avail(0,5*M)+[fg(0,5*M,"app:student-tracker"),no_input(0,5*M),lecture(0,5*M)]
        d=cd(r);eq((d.category,d.engagement),("study.lecture","passive_supported"))
    ok("18 Student Tracker playback integration supports passive study",student)
    def paused():
        r=avail(0,5*M)+[fg(0,5*M,"app:student-tracker"),no_input(0,5*M),lecture(0,5*M,"paused")]
        d=cd(r);eq(d.engagement,"idle_unverified")
    ok("19 paused lecture not passive study credit",paused)
    def buffered():
        r=avail(0,5*M)+[fg(0,5*M,"app:student-tracker"),no_input(0,5*M),lecture(0,5*M,"buffering")]
        eq(cd(r).engagement,"idle_unverified")
    ok("20 buffering not passive study credit",buffered)
    def locked():
        r=[row("power",0,5*M,"awake"),row("desktop_session",0,5*M,"locked"),fg(0,5*M,"app:student-tracker"),lecture(0,5*M)]
        eq(cd(r).category,"unavailable")
    ok("21 lock takes precedence over playback",locked)
    def noavailability():
        eq(cd([fg(0,M),input_seen(0,M),tab(0,M,"https://classroom.google.com")]).engagement,"unknown")
    ok("22 missing power/session data remains unknown",noavailability)
    def wrong_surface():
        r=avail(0,M)+[fg(0,M,"app:vscode"),input_seen(0,M),lecture(0,M)]
        eq(cd(r).category,"development.coding")
        r=avail(0,M)+[fg(0,M),input_seen(0,M),tab(0,M,"https://github.com/demo/lifeos"),lecture(0,M,surface="app:chrome")]
        eq(cd(r).category,"development.resources")
    ok("23 background or unmatched lecture cannot hijack foreground classification",wrong_surface)
    def exact_resource_binding():
        r=avail(0,5*M)+[fg(0,5*M),no_input(0,5*M),tab(0,5*M,"https://youtube.com/watch?v=other",
          extra={"resource_key":"lecture:bio1"}),lecture(0,5*M,surface="app:chrome")]
        eq((cd(r).category,cd(r).engagement),("study.lecture","passive_supported"))
    ok("24 authorized shared browser lecture resource binding",exact_resource_binding)
    def reading():
        r=avail(0,5*M)+[fg(0,5*M,"app:pdf"),no_input(0,5*M)]
        d=cd(r);eq((d.category,d.engagement),("digital.document","idle_unverified"))
        out=classify(r,overrides=(Override(0,5*M,PC,"study.reading","biochemistry"),))
        assert out[0][3][PC].category=="study.reading" and out[0][2].category=="unknown"
    ok("25 manual category correction does not fabricate attention",reading)
    def no_input_initial():
        r=avail(0,M)+[fg(0,M,"app:vscode"),no_input(0,M,False)]
        eq(cd(r).engagement,"unknown")
    ok("26 short no-input at unknown initial boundary not assumed active",no_input_initial)
    def rules_conflict():
        cfg=deepcopy(CONFIG);cfg["rules"].append({"id":"conflict","priority":100,"domain":"github.com","route":"github.project.urt","category":"study.reading","confidence":"high"})
        d=match_rule(domain="github.com",route="github.project.urt",rule_version=1,config=cfg)
        assert d[0]=="unknown" and d[3]==("conflicting_rules",)
    ok("27 equal priority conflicting rules abstain",rules_conflict)
    plan=Plan(allowed_categories=("study",),allowed_projects=("biochemistry",),blocked_categories=("entertainment.short_form",))
    def focus():
        r=avail(0,M)+[fg(0,M),input_seen(0,M),tab(0,M,"https://youtube.com/shorts/a")]
        d=classify(r,M,plan)[0][2]
        eq(d.alignment,"off_plan_candidate")
        eq(classify(r,M)[0][2].alignment,"not_evaluated")
        eq(classify(r,M,Plan(mode="break"))[0][2].alignment,"break")
    ok("28 distraction candidate only under explicit focus policy, break not penalized",focus)
    def short_switch():
        r=avail(0,M)+[fg(0,M),input_seen(0,M),tab(0,20000,"https://youtube.com/shorts/a"),tab(20000,M,"https://classroom.google.com")]
        x=classify(r,M,plan)
        eq([d.alignment for _,_,d,_ in x],["unplanned","aligned"])
    ok("29 transient off-plan switch does not satisfy 30s threshold",short_switch)
    def generic_chat():
        r=avail(0,M)+[fg(0,M),input_seen(0,M),tab(0,M,"https://chatgpt.com/c/x")]
        eq(classify(r,M,plan)[0][2].alignment,"unknown")
    ok("30 unknown purpose not automatically distraction",generic_chat)
    def simultaneous():
        r=avail(0,M)+avail(0,M,PHONE)+[fg(0,M,"app:vscode"),input_seen(0,M),fg(0,M,"android:sample.game",PHONE),input_seen(0,M,PHONE)]
        x=classify(r,M,plan);d=x[0][2]
        eq((d.category,d.alignment),("mixed","conflict"));assert set(d.devices)=={PC,PHONE}
        eq(sum(b-a for a,b,d,_ in x if d.engagement in QUALIFIED),M)
    ok("31 two conflicting devices counted once with mixed attribution",simultaneous)
    def primary():
        r=avail(0,5*M)+avail(0,5*M,PHONE)+[fg(0,5*M,"app:student-tracker"),no_input(0,5*M),lecture(0,5*M),
             fg(0,5*M,"android:sample.notes",PHONE),input_seen(0,5*M,PHONE)]
        d=classify(r)[0][2];eq(d.category,"digital.document");assert "parallel_activity" in d.reasons
    ok("32 interactive primary with concurrent passive lecture, not double credit",primary)
    def same_devices():
        r=avail(0,M)+avail(0,M,PHONE)+[fg(0,M,"app:pdf"),input_seen(0,M),fg(0,M,"android:sample.notes",PHONE),input_seen(0,M,PHONE)]
        d=classify(r,M)[0][2];eq(d.category,"digital.document");assert "parallel_activity" in d.reasons and len(d.devices)==2
    ok("33 consistent simultaneous categories merged once",same_devices)
    def privacy_override():
        r=avail(0,M)+[fg(0,M),input_seen(0,M),tab(0,M,"https://secret.example/x",private=True)]
        x=classify(r,M,overrides=(Override(0,M,PC,"study.lecture"),Override(0,M,None,"study.lecture")))
        eq(x[0][3][PC].category,"private");eq(x[0][2].category,"private")
    ok("34 correction cannot reconstruct private activity",privacy_override)
    def boundary():
        r=avail(0,M)+[fg(0,M),input_seen(0,M),tab(0,15000,"https://youtube.com/shorts/a",generation="A"),tab(15000,30000,"https://youtube.com/shorts/a",generation="B"),
           tab(30000,M,"https://classroom.google.com",generation="B")]
        x=classify(r,M,plan)
        eq([d.alignment for _,_,d,_ in x],["unplanned","unplanned","aligned"])
    ok("35 generation barrier splits sustained off-plan threshold",boundary)
    def clipped():
        r=avail(0,5*M)+[fg(0,5*M,"app:pdf"),no_input(0,5*M)]
        x=classify(r,5*M,start=4*M)
        eq(x[0][3][PC].engagement,"idle_unverified")
    ok("36 query clipping preserves full preceding idle evidence",clipped)
    def weakened():
        r=avail(0,M)+[fg(0,M,coverage="estimated"),input_seen(0,M),tab(0,M,"https://youtube.com/watch?v=BIO_TEST_01")]
        eq(cd(r).confidence,"medium")
    ok("37 estimated foreground weakens certainty of exact rule",weakened)
    def clock_overlap():
        r=avail(0,M)+[fg(0,M),fg(0,M,"app:vscode",generation="B"),input_seen(0,M),tab(0,M,"https://classroom.google.com")]
        eq(cd(r).engagement,"unknown")
    ok("38 conflicting foreground epochs abstain",clock_overlap)

    def generic_media():
        r=avail(0,5*M)+[fg(0,5*M),no_input(0,5*M),tab(0,5*M,"https://youtube.com/watch?v=unknown",extra={
            "media_playing":True,"progress_observed":True,"page_visible":True})]
        p=classify(r,5*M,plan)[0][2]
        eq((p.category,p.engagement,p.alignment),("media.video","passive_supported","unknown"))
    ok("39 visible generic media still has unknown purpose (not automatically study)",generic_media)
    def family():
        r=avail(0,M)+[fg(0,M,"app:edge"),input_seen(0,M),tab(0,M,"https://classroom.google.com","app:chrome")]
        eq(cd(r).category,"digital.browser")
    ok("40 Chrome data cannot be attributed to Edge foreground",family)
    def phase4_integration():
        # Reuse the unchanged Phase 4 schema with version-2 browser payload.
        # Correlation fields are synthetic normalized/validated context, not
        # evidence of an actual operating browser integration.
        c=sqlite3.connect(":memory:");c.row_factory=sqlite3.Row
        c.executescript(Path(__file__).with_name("phase4_schema_fixture.sql").read_text())
        did=str(uuid.uuid4());anchor=1700000000000
        c.execute("insert into devices(device_id,platform,label,enrolled_utc_ms) values(?,?,?,?)",(did,"windows","fixture",anchor))
        base=avail(0,M)+[fg(0,M),input_seen(0,M),tab(0,M,"https://www.youtube.com/watch?v=BIO_TEST_01")]
        for n,x in enumerate(base):
            sid=c.execute("insert into streams(device_id,stream_key,kind) values(?,?,?) returning stream_id",(did,f"stream-{n}",x.kind)).fetchone()[0]
            gid=str(uuid.uuid4())
            c.execute("insert into generations(generation_id,stream_id,boot_key,session_key,clock_basis,anchor_utc_ms) values(?,?,?,?,?,?)",(gid,sid,"boot","session","monotonic",anchor))
            c.execute("""insert into intervals(stream_id,generation_id,start_offset_ms,end_offset_ms,start_utc_ms,end_utc_ms,
                         coverage,state_key,subject_key,payload_version,payload_json,reason) values(?,?,?,?,?,?,?,?,?,?,?,?)""",
                      (sid,gid,x.start,x.end,anchor+x.start,anchor+x.end,x.coverage,x.state,x.subject,
                       2 if x.kind=="browser" else 1,json.dumps(x.payload),"sample_window" if x.coverage=="estimated" else None))
        persisted=c.execute("""select d.device_id,s.kind,s.stream_key,i.* from intervals i join streams s using(stream_id) join devices d using(device_id)""").fetchall()
        parsed=[Span(r["device_id"],r["kind"],r["start_utc_ms"],r["end_utc_ms"],r["state_key"],r["subject_key"],
                     r["coverage"],json.loads(r["payload_json"]),r["stream_key"],r["generation_id"]) for r in persisted]
        d=fuse(parsed,anchor,anchor+M,plan=plan)[0][2]
        eq((d.category,d.alignment),("study.lecture","aligned"))
        eq(c.execute("pragma integrity_check").fetchone()[0],"ok");c.close()
    ok("41 classifier reads compatible intervals from unchanged Phase 4 SQLite schema",phase4_integration)
    def randomized_union():
        # Compare person qualified elapsed-time against exact discrete ground truth.
        rng=random.Random(41)
        for _ in range(100):
            trace=[];expected=set();horizon=120000
            for dev,app in [(PC,"app:vscode"),(PHONE,"android:sample.game")]:
                active=[rng.choice([True,False]) for _ in range(12)]
                trace+=avail(0,horizon,dev)
                for i,a in enumerate(active):
                    if a:
                        trace.extend([fg(i*10000,(i+1)*10000,app,dev),input_seen(i*10000,(i+1)*10000,dev)])
                        expected.add(i)
            x=classify(trace,horizon)
            eq(sum(b-a for a,b,d,_ in x if d.engagement in QUALIFIED),len(expected)*10000)
    ok("42 randomized 100 traces conserve person-level elapsed-time union",randomized_union)

    # Real example output from synthetic 60-minute timeline. Entire period
    # awake/unlocked except 50-55 min; no actual user's browsing data.
    ninety=60*M
    trace=[row("power",0,ninety,"awake"),row("desktop_session",0,50*M,"unlocked"),
           row("desktop_session",50*M,55*M,"locked"),row("desktop_session",55*M,ninety,"unlocked"),
           fg(0,20*M,"app:student-tracker"),lecture(0,20*M),
           no_input(0,20*M),fg(20*M,45*M),input_seen(20*M,45*M),
           tab(20*M,30*M,"https://www.youtube.com/watch?v=BIO_TEST_01"),
           tab(30*M,37*M,"https://github.com/demo/urt-practice-tool"),
           tab(37*M,42*M,"https://youtube.com/shorts/a"),
           tab(42*M,45*M,"https://chatgpt.com/c/example",approved_context="chatgpt.study.biochemistry"),
           fg(45*M,50*M,"app:pdf"),no_input(45*M,50*M),fg(55*M,60*M,"app:vscode"),input_seen(55*M,60*M),
           *avail(33*M,38*M,PHONE),fg(33*M,38*M,"android:sample.game",PHONE),input_seen(33*M,38*M,PHONE)]
    example=classify(trace,60*M,plan)
    summary=Counter()
    print("SYNTHETIC 60-MINUTE EXAMPLE (person-level elapsed-minute rows)")
    for a,b,d,per in example:
        summary[(d.category,d.alignment,d.engagement)]+=(b-a)/M
        print(f"{a/M:02.0f}-{b/M:02.0f}m | {d.category:30s} | {d.alignment:18s} | {d.engagement}")
    assert sum(summary.values())==60
    print("TOTALS")
    cats=Counter()
    for (c,_,_),n in summary.items(): cats[c]+=n
    for c,n in cats.items(): print(f"{c}: {n:g} min")
    alignments=Counter()
    for (_,alignment,_),n in summary.items(): alignments[alignment]+=n
    print("ALIGNMENT TOTALS")
    for a,n in alignments.items(): print(f"{a}: {n:g} min")
    # Synthetic timeline scaling, not a hardware or Windows benchmark.
    r=avail(0,10000*1000)+[fg(0,10000*1000),input_seen(0,10000*1000)]
    for j in range(10000):
        r.append(tab(j*1000,(j+1)*1000,"https://classroom.google.com" if j%2==0 else "https://youtube.com/shorts/a"))
    t=time.perf_counter();out=classify(r,10000*1000);elapsed=time.perf_counter()-t
    assert len(out)==10000
    print(f"PERFORMANCE: 10,000 alternating synthetic browser slices: {elapsed:.3f} s; Python/Linux reference only")
    print("All 42 checks passed. no native integration or live-browser test.")
if __name__=="__main__": main()
