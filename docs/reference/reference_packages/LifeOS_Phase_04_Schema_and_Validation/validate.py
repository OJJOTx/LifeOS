"""Synthetic reference tests for LifeOS Phase 4, NOT the production Rust engine.
Run python validate.py. Creates only a temporary synthetic SQLite database.
"""
from pathlib import Path
from tempfile import TemporaryDirectory
import sqlite3, json, hashlib, uuid, time, statistics, datetime, subprocess, sys
from zoneinfo import ZoneInfo

HERE = Path(__file__).resolve().parent
SQL = (HERE / "001_initial.sql").read_text()
BASE = 1796889600000  # synthetic UTC epoch; no user data
def uid(name): return str(uuid.uuid5(uuid.NAMESPACE_URL, "lifeos-test/"+str(name)))
def canon(x): return json.dumps(x, sort_keys=True, ensure_ascii=False, separators=(",", ":"), allow_nan=False)
def open_db(path):
    c=sqlite3.connect(path,isolation_level=None)
    c.row_factory=sqlite3.Row
    c.execute("PRAGMA foreign_keys=ON")
    assert c.execute("PRAGMA journal_mode=WAL").fetchone()[0]=="wal"
    c.execute("PRAGMA synchronous=FULL")
    c.execute("PRAGMA busy_timeout=3000")
    c.executescript(SQL)
    return c

def device(c,name,platform="windows"):
    d=uid(name)
    c.execute("INSERT INTO devices(device_id,platform,label,enrolled_utc_ms) VALUES (?,?,?,?)",(d,platform,name,BASE))
    return d

def stream(c,d,key,kind):
    return c.execute("INSERT INTO streams(device_id,stream_key,kind) VALUES (?,?,?) RETURNING stream_id",(d,key,kind)).fetchone()[0]
def gen(c,s,name,anchor=BASE,clock="monotonic"):
    g=uid(name)
    c.execute("""INSERT INTO generations(generation_id,stream_id,boot_key,session_key,clock_basis,anchor_utc_ms)
                 VALUES (?,?,?,?,?,?)""",(g,s,"fixture-boot","fixture-session",clock,anchor))
    return g
def close(c,g,reason="normal"):
    c.execute("""UPDATE generations SET closed_offset_ms=max(covered_until_offset_ms,
      coalesce((select max(offset_ms) from event_markers m where m.generation_id=generations.generation_id),0)),
      close_reason=? WHERE generation_id=? AND closed_offset_ms IS NULL""",(reason,g))

def span(a,b,state="focused",subject="app:editor",*,coverage="observed",reason=None,payload=None):
    return {"start_offset_ms":a,"end_offset_ms":b,"coverage":coverage,
            "state_key":state,"subject_key":subject,"payload_version":1,
            "payload":{} if payload is None else payload,"reason":reason}
def gap(a,b,reason="missing",coverage="unknown"): return span(a,b,None,None,coverage=coverage,reason=reason)
def batch(g,seq,spans=(),markers=(),tag=""):
    return {"generation_id":g,"sequence":seq,"batch_id":uid(f"{g}:{seq}:{tag}"),
            "schema_version":1,"spans":list(spans),"markers":list(markers)}

# Minimal illustrative schema-specific allowlists. More semantic validation in Rust.
FIELDS = {"foreground":{"title"}, "presence":set(), "power":set(),
          "desktop_session":set(),"browser":{"domain","path","audible"},
          "lecture_playback":{"playback_rate"},"android_app":set(),"manual_activity":set()}
STATES = {"foreground":{"focused"},"presence":{"input_seen","no_input"},"power":{"awake","suspended"},
          "desktop_session":{"unlocked","locked","disconnected"},"browser":{"focused_tab"},
          "lecture_playback":{"playing","paused","buffering"},"android_app":{"foreground"},
          "manual_activity":{"recorded"}}
class Reject(ValueError): pass
def valid_span(kind,f):
    if set(f)!={"start_offset_ms","end_offset_ms","coverage","state_key","subject_key","payload_version","payload","reason"}:
        raise Reject("wrong span fields")
    a,b=f["start_offset_ms"],f["end_offset_ms"]
    if type(a) is not int or type(b) is not int or a<0 or b<=a: raise Reject("invalid bounds")
    if f["payload_version"]!=1 or not isinstance(f["payload"],dict): raise Reject("unsupported payload")
    if set(f["payload"])-FIELDS[kind]: raise Reject("unknown/sensitive payload keys")
    if f["coverage"] not in ("observed","estimated","unknown","redacted","unavailable"): raise Reject("coverage")
    if f["coverage"] in ("unknown","redacted","unavailable"):
        if f["state_key"] is not None or f["subject_key"] is not None or f["payload"] or not f["reason"]:
            raise Reject("gap must not contain subject or payload")
    elif f["state_key"] not in STATES[kind]:
        raise Reject("invalid state")
    if f["coverage"]=="estimated" and not f["reason"]: raise Reject("estimated without reason")
    if len(canon(f["payload"]).encode())>8192: raise Reject("payload too large")

def ingest(c,b):
    """Ordered idempotent batch, receipt and cursor committed atomically.
    Assumes authenticated authorized producer and PRE-redacted data. No network or auth here.
    """
    if b["schema_version"]!=1 or type(b["sequence"]) is not int or b["sequence"]<1:
        raise Reject("version/sequence")
    if len(b["spans"])+len(b["markers"])>512: raise Reject("large batch")
    g,seq,bid=b["generation_id"],b["sequence"],b["batch_id"]
    digest=hashlib.sha256(canon(b).encode()).digest()
    c.execute("BEGIN IMMEDIATE")
    try:
        row=c.execute("""SELECT g.*,s.kind,s.enabled,d.enabled AS device_enabled FROM generations g
         JOIN streams s USING(stream_id) JOIN devices d USING(device_id) WHERE generation_id=?""",(g,)).fetchone()
        if not row or not row["enabled"] or not row["device_enabled"]: raise Reject("not allowed")
        rec=c.execute("SELECT batch_id,payload_digest FROM ingest_receipts WHERE generation_id=? AND sequence=?",(g,seq)).fetchone()
        if rec:
            if rec["batch_id"]!=bid or rec["payload_digest"]!=digest: raise Reject("sequence conflict")
            c.execute("COMMIT")
            return "duplicate"
        if seq<=row["last_sequence"]: raise Reject("stale sequence; cursor already committed, receipt pruned")
        if seq!=row["last_sequence"]+1: raise Reject("out of order")
        if row["closed_offset_ms"] is not None: raise Reject("closed generation")
        kind,s,anchor=row["kind"],row["stream_id"],row["anchor_utc_ms"]
        cursor=row["covered_until_offset_ms"]
        for f in b["spans"]:
            valid_span(kind,f)
            a,z=f["start_offset_ms"],f["end_offset_ms"]
            if a!=cursor: raise Reject("noncontiguous append; explicit gap required")
            state=(f["coverage"],f["state_key"],f["subject_key"],f["payload_version"],canon(f["payload"]),f["reason"])
            prev=c.execute("""SELECT * FROM intervals WHERE generation_id=? AND end_offset_ms=?
                ORDER BY start_offset_ms DESC LIMIT 1""",(g,cursor)).fetchone()
            if prev and tuple(prev[k] for k in ("coverage","state_key","subject_key","payload_version","payload_json","reason"))==state:
                c.execute("UPDATE intervals SET end_offset_ms=?,end_utc_ms=? WHERE interval_id=?",(z,anchor+z,prev["interval_id"]))
            else:
                c.execute("""INSERT INTO intervals(stream_id,generation_id,start_offset_ms,end_offset_ms,start_utc_ms,end_utc_ms,
                 coverage,state_key,subject_key,payload_version,payload_json,reason) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)""",
                 (s,g,a,z,anchor+a,anchor+z,*state))
            cursor=z
        for m in b["markers"]:
            # Marker schema illustrative, narrow source semantics; no arbitrary metadata.
            if kind!="lecture_playback" or m["type"] not in {"lecture.started","lecture.paused","lecture.seek","lecture.completed","lecture.progress"}:
                raise Reject("unknown marker")
            if not isinstance(m["payload"],dict) or set(m["payload"])-{"lecture_id","position_ms"}: raise Reject("marker fields")
            if type(m["offset_ms"]) is not int or not 0<=m["offset_ms"]<=cursor:
                raise Reject("marker outside known stream coverage")
            c.execute("""INSERT INTO event_markers(event_id,generation_id,stream_id,offset_ms,utc_ms,event_type,payload_json)
                     VALUES(?,?,?,?,?,?,?)""",(m["id"],g,s,m["offset_ms"],anchor+m["offset_ms"],m["type"],canon(m["payload"])))
        c.execute("INSERT INTO ingest_receipts VALUES (?,?,?,?,?)",(g,seq,bid,digest,BASE+seq))
        c.execute("COMMIT")
        return "committed"
    except BaseException:
        c.execute("ROLLBACK")
        raise

def must_fail(fn,expected=(Reject,sqlite3.IntegrityError)):
    try: fn()
    except expected: return
    raise AssertionError("expected rejection")
def intervals(c,g):
    return [tuple(r) for r in c.execute("SELECT start_offset_ms,end_offset_ms,coverage,subject_key FROM intervals WHERE generation_id=? ORDER BY start_offset_ms",(g,))]
def union(xs):
    out=[]
    for a,b in sorted(xs):
        if b<=a: continue
        if out and a<=out[-1][1]: out[-1]=(out[-1][0],max(b,out[-1][1]))
        else: out.append((a,b))
    return out
def intersection(a,b):
    a,b=union(a),union(b); i=j=0; result=[]
    while i<len(a) and j<len(b):
        lo,hi=max(a[i][0],b[j][0]),min(a[i][1],b[j][1])
        if hi>lo: result.append((lo,hi))
        if a[i][1]<b[j][1]: i+=1
        else: j+=1
    return result
def subtract(a,b):
    out=union(a)
    for lo,hi in union(b):
        nxt=[]
        for x,y in out:
            if hi<=x or lo>=y: nxt.append((x,y))
            else:
                if x<lo: nxt.append((x,lo))
                if hi<y: nxt.append((hi,y))
        out=nxt
    return out
def total(x): return sum(b-a for a,b in union(x))
def check(name,fn):
    fn()
    print("PASS",name)

def functional(c):
    pc=device(c,"synthetic-pc"); phone=device(c,"synthetic-phone","android")
    s=stream(c,pc,"window","foreground"); g=gen(c,s,"window-A")
    one=batch(g,1,[span(0,10000)])
    check("01 schema version and foreign keys",lambda: (
        None if c.execute("PRAGMA user_version").fetchone()[0]==1
        and c.execute("PRAGMA foreign_keys").fetchone()[0]==1 else (_ for _ in ()).throw(AssertionError())))
    def test_merge():
        assert ingest(c,one)=="committed"
        for n in range(2,61):
            assert ingest(c,batch(g,n,[span((n-1)*10000,n*10000)]))=="committed"
        assert intervals(c,g)==[(0,600000,"observed","app:editor")]
    check("02 60 ten-second checkpoints compress to one interval",test_merge)
    def duplicates():
        assert ingest(c,one)=="duplicate"
        assert intervals(c,g)==[(0,600000,"observed","app:editor")]
        assert c.execute("select count(*) from ingest_receipts where generation_id=?",(g,)).fetchone()[0]==60
        must_fail(lambda: ingest(c,batch(g,1,[span(0,10000,subject="app:other")])))
    check("03 replay returns duplicate; changed payload rejected",duplicates)
    check("04 out-of-order sequence rejected",lambda:must_fail(lambda:ingest(c,batch(g,62,[span(600000,610000)]))))
    check("05 noncontiguous append rejected",lambda:must_fail(lambda:ingest(c,batch(g,61,[span(601000,610000)]))))
    def hardgap():
        assert ingest(c,batch(g,61,[gap(600000,605000,"privacy","redacted"),span(605000,620000)]))=="committed"
        assert intervals(c,g)==[(0,600000,"observed","app:editor"),(600000,605000,"redacted",None),(605000,620000,"observed","app:editor")]
        must_fail(lambda:ingest(c,batch(g,62,[span(620000,630000,coverage="redacted",reason="privacy")])))
    check("06 privacy gap retained; payload prohibited",hardgap)
    def rollback():
        must_fail(lambda:ingest(c,batch(g,62,[span(620000,630000),span(631000,640000)])))
        assert intervals(c,g)[-1][1]==620000
        assert c.execute("SELECT last_sequence FROM generations WHERE generation_id=?",(g,)).fetchone()[0]==61
        assert ingest(c,batch(g,62,[span(620000,630000)]))=="committed"
    check("07 failed multi-span batch rolls back evidence and cursor",rollback)
    def direct_guards():
        anchor=BASE
        must_fail(lambda:c.execute("""INSERT INTO intervals(stream_id,generation_id,start_offset_ms,end_offset_ms,
          start_utc_ms,end_utc_ms,coverage,state_key) VALUES(?,?,?,?,?,?,?,?)""",(s,g,620000,640000,anchor+620000,anchor+640000,"observed","focused")))
        must_fail(lambda:c.execute("""INSERT INTO intervals(stream_id,generation_id,start_offset_ms,end_offset_ms,
          start_utc_ms,end_utc_ms,coverage,state_key) VALUES(?,?,?,?,?,?,?,?)""",(s,g,630000,640000,anchor+630001,anchor+640001,"observed","focused")))
        must_fail(lambda:c.execute("UPDATE intervals SET end_offset_ms=500000,end_utc_ms=? WHERE generation_id=? AND start_offset_ms=0",(anchor+500000,g)))
        must_fail(lambda:c.execute("UPDATE generations SET anchor_utc_ms=anchor_utc_ms+1 WHERE generation_id=?",(g,)))
        must_fail(lambda:c.execute("""INSERT INTO intervals(stream_id,generation_id,start_offset_ms,end_offset_ms,
          start_utc_ms,end_utc_ms,coverage,state_key,subject_key,reason) VALUES(?,?,?,?,?,?,?,?,?,?)""",
          (s,g,630000,640000,anchor+630000,anchor+640000,"redacted",None,"app:private","privacy")))
    check("08 SQL rejects overlap, UTC mismatch, historical shrink and anchor rewrite",direct_guards)
    def generation_break():
        close(c,g,"clock_jump")
        assert ingest(c,one)=="duplicate"
        must_fail(lambda:ingest(c,batch(g,63,[span(630000,640000)])))
        h=gen(c,s,"window-B",BASE+620000)
        ingest(c,batch(h,1,[span(0,20000)]))
        assert intervals(c,h)==[(0,20000,"observed","app:editor")]
        observed=[(r[0],r[1]) for r in c.execute("SELECT start_utc_ms,end_utc_ms FROM intervals WHERE stream_id=? AND coverage='observed'",(s,))]
        assert total(observed)==635000  # privacy gap excluded, clock overlap counted once
        must_fail(lambda:gen(c,s,"another-open"))
        return h
    holder=[]
    check("09 clock jump creates a separate generation, overlapping wall time unioned",lambda:holder.append(generation_break()))
    h=holder[0]
    def retention():
        c.execute("DELETE FROM ingest_receipts WHERE generation_id=? AND sequence=1",(h,))
        c.execute("DELETE FROM intervals WHERE generation_id=?",(h,))
        must_fail(lambda:ingest(c,batch(h,1,[span(0,20000)])))
        assert ingest(c,batch(h,2,[span(20000,30000)]))=="committed"
        assert intervals(c,h)==[(20000,30000,"observed","app:editor")]
    check("10 retention preserves durable high-water and prevents historical reinsert",retention)
    l=stream(c,pc,"lectures","lecture_playback"); lg=gen(c,l,"lecture-A")
    marker={"id":uid("seek"),"offset_ms":120000,"type":"lecture.seek","payload":{"lecture_id":"lecture-1","position_ms":600000}}
    def point():
        b=batch(lg,1,[span(0,180000,"playing","lecture:1")],[marker])
        assert ingest(c,b)=="committed" and ingest(c,b)=="duplicate"
        assert c.execute("select count(*) from event_markers").fetchone()[0]==1
        assert intervals(c,lg)==[(0,180000,"observed","lecture:1")]
        # A seek jumps video position, not elapsed time.
        assert intervals(c,lg)[0][1]-intervals(c,lg)[0][0]==180000
    check("11 seek marker is idempotent and adds no playback time",point)
    def atomic_marker():
        must_fail(lambda:ingest(c,batch(lg,2,[span(180000,190000,"playing","lecture:1")],[marker])))
        assert intervals(c,lg)[0][1]==180000
        assert c.execute("SELECT last_sequence FROM generations WHERE generation_id=?",(lg,)).fetchone()[0]==1
    check("12 duplicate marker in different batch rolls back span",atomic_marker)
    def joins():
        window=[(0,1200)]; presence=[(0,480),(600,1200)]; unlocked=[(0,900),(1020,1200)]
        browser=[(300,1100)]; playback=[(0,720)]; mobile=[(600,1140)]
        assert total(intersection(window,presence))==1080
        assert total(intersection(intersection(window,presence),unlocked))==960
        assert total(intersection(intersection(browser,window),unlocked))==680
        p=intersection(playback,unlocked)
        assert total(p)==720
        credited_windows=intersection(intersection(window,presence),unlocked)
        assert total(credited_windows+mobile)==1080
        assert total(subtract(credited_windows,[(50,100)]))==910
    check("13 temporal intersection, exclusion and cross-device union",joins)
    def midnight():
        tz=ZoneInfo("Africa/Cairo")
        a=datetime.datetime(2026,12,10,tzinfo=tz)
        b=a+datetime.timedelta(days=1)
        q0,q1=int(a.timestamp()*1000),int(b.timestamp()*1000)
        assert q1-q0==86400000
        # half-open interval straddling midnight, count exactly one minute each day
        assert total(intersection([(q1-60000,q1+60000)],[(q0,q1)]))==60000
        assert total(intersection([(q1-60000,q1+60000)],[(q1,q1+86400000)]))==60000
    check("14 local-day clipping across midnight",midnight)
    def idle_evidence():
        ps=stream(c,pc,"presence","presence"); pg=gen(c,ps,"presence-A")
        # A new input in the sampling window ending at 5s; then no input.
        ingest(c,batch(pg,1,[span(0,5000,"input_seen",None,coverage="estimated",reason="sample_window"),
                              span(5000,20000,"no_input",None)]))
        ingest(c,batch(pg,2,[span(20000,195000,"no_input",None)]))
        rows=intervals(c,pg)
        assert rows==[(0,5000,"estimated",None),(5000,195000,"observed",None)]
        evidence=[(r[0],r[1]) for r in c.execute("SELECT start_offset_ms,end_offset_ms FROM intervals WHERE generation_id=? AND state_key='no_input'",(pg,))]
        def afk(threshold): return total([(a,b) for a,b in evidence if b-a>=threshold])
        assert afk(180000)==190000 and afk(240000)==0
        assert intervals(c,pg)==rows  # no alteration to source evidence
    check("15 adjustable AFK threshold from unchanged idle evidence",idle_evidence)
    def permissions():
        c.execute("UPDATE devices SET enabled=0 WHERE device_id=?",(pc,))
        must_fail(lambda:ingest(c,batch(h,3,[span(30000,40000)])))
        c.execute("UPDATE devices SET enabled=1 WHERE device_id=?",(pc,))
        must_fail(lambda:c.execute("INSERT INTO streams(device_id,stream_key,kind) VALUES(?,?,?)",(uid("missing"),"x","foreground")))
    check("16 disabled device and missing foreign key rejected",permissions)
    def integrity():
        assert c.execute("PRAGMA integrity_check").fetchone()[0]=="ok"
        assert not c.execute("PRAGMA foreign_key_check").fetchall()
    check("17 database integrity and foreign keys",integrity)

def benchmark(c,path):
    d=device(c,"benchmark-device"); s=stream(c,d,"benchmark","foreground")
    g=gen(c,s,"benchmark-gen",BASE)
    n=100000; dt=20000
    start=time.perf_counter()
    c.execute("BEGIN IMMEDIATE")
    c.executemany("""INSERT INTO intervals(stream_id,generation_id,start_offset_ms,end_offset_ms,start_utc_ms,end_utc_ms,
      coverage,state_key,subject_key,payload_json) VALUES(?,?,?,?,?,?,'observed','focused',?, '{}')""",
      ((s,g,i*dt,(i+1)*dt,BASE+i*dt,BASE+(i+1)*dt,f"app:synthetic-{i%5}") for i in range(n)))
    c.execute("COMMIT")
    insert_time=time.perf_counter()-start
    assert c.execute("SELECT COUNT(*) FROM intervals WHERE stream_id=?",(s,)).fetchone()[0]==n
    c.execute("ANALYZE")
    # Valid only because the fixture has one nonoverlapping generation.
    # General user totals require canonical interval normalization, not a naive SUM across streams.
    q="""SELECT subject_key, SUM(min(end_utc_ms,?)-max(start_utc_ms,?)) AS duration_ms FROM intervals
         WHERE stream_id=? AND end_utc_ms>? AND start_utc_ms<? AND coverage='observed' GROUP BY subject_key"""
    def query(days,where="recent"):
        end=BASE+n*dt if where=="recent" else BASE+days*86400000; begin=end-days*86400000
        args=(end,begin,s,begin,end); ms=[]
        for i in range(21):
            t=time.perf_counter(); rows=c.execute(q,args).fetchall(); delta=(time.perf_counter()-t)*1000
            if i: ms.append(delta)
            assert sum(r[1] for r in rows)==days*86400000
        p95=sorted(ms)[int(.95*len(ms))-1]
        plan="; ".join(r[3] for r in c.execute("EXPLAIN QUERY PLAN "+q,args))
        print(f"{where} {days}-day grouped query: median={statistics.median(ms):.3f} ms, p95={p95:.3f} ms, 20 warm samples")
        print("query plan:",plan)
    print(f"BENCHMARK {n:,} intervals, bulk fixture insert {insert_time:.3f} s (single transaction, not production ingest)")
    query(1); query(7); query(1,"historical"); query(7,"historical")
    c.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    print(f"Main database size after checkpoint: {Path(path).stat().st_size:,} bytes (fixture + 100k synthetic intervals; not a prediction)")
    assert c.execute("PRAGMA integrity_check").fetchone()[0]=="ok"
    # SQLite online backup, including transactionally consistent committed state.
    backup=str(Path(path).with_suffix(".backup.sqlite3"))
    dst=sqlite3.connect(backup)
    c.backup(dst)
    assert dst.execute("PRAGMA integrity_check").fetchone()[0]=="ok"
    assert dst.execute("SELECT count(*) FROM intervals WHERE stream_id=?",(s,)).fetchone()[0]==n
    dst.close()
    print("PASS 19 SQLite online backup and count consistency")
    # Receipt overhead fixture: 8h/day, 3 streams, 10s checkpoint, 7 days.
    receipt_device=device(c,"receipt-size-fixture")
    print("RECEIPT FIXTURE: 60,480 receipt rows (7 days × 3 × 2,880); separate from interval benchmark")
    prior=Path(path).stat().st_size
    c.execute("BEGIN IMMEDIATE")
    for i in range(3):
        rs=stream(c,receipt_device,f"r{i}","foreground"); rg=gen(c,rs,f"receipt-{i}")
        c.executemany("INSERT INTO ingest_receipts VALUES(?,?,?,?,?)",
            ((rg,j,uid(f"receipt-{i}-{j}"),hashlib.sha256(f"{i}:{j}".encode()).digest(),BASE+j*10000)
             for j in range(1,20161)))
    c.execute("COMMIT"); c.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    assert c.execute("SELECT count(*) FROM ingest_receipts WHERE generation_id IN (SELECT generation_id FROM generations JOIN streams USING(stream_id) WHERE device_id=?)",(receipt_device,)).fetchone()[0]==60480
    print(f"Receipt fixture incremental main database size: {Path(path).stat().st_size-prior:,} bytes (includes indexes; not a production prediction)")
    assert c.execute("pragma integrity_check").fetchone()[0]=="ok"
    assert not c.execute("pragma foreign_key_check").fetchall()


def crash_child(path,g,mode):
    c=sqlite3.connect(path,isolation_level=None); c.row_factory=sqlite3.Row
    c.execute("PRAGMA foreign_keys=ON"); c.execute("PRAGMA synchronous=FULL")
    if mode=="uncommitted":
        c.execute("BEGIN IMMEDIATE")
        c.execute("UPDATE intervals SET end_offset_ms=20000,end_utc_ms=? WHERE generation_id=?",(BASE+20000,g))
        c.execute("INSERT INTO ingest_receipts VALUES(?,?,?,?,?)",(g,2,uid("uncommitted-receipt"),bytes(32),BASE+1))
    else:
        ingest(c,batch(g,2,[span(10000,20000)]))
    print("ready",flush=True)
    time.sleep(30)  # parent kills only this disposable fixture process
def crash_tests(path):
    c=open_db(path); d=device(c,"crash-fixture"); s=stream(c,d,"test","foreground"); g=gen(c,s,"crash-gen")
    ingest(c,batch(g,1,[span(0,10000)])); c.close()
    def terminate(mode):
        child=subprocess.Popen([sys.executable,str(Path(__file__).resolve()),"--crash-child",path,g,mode],
                               stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True)
        try:
            msg=child.stdout.readline().strip()
            assert msg=="ready", f"fixture child not ready: {msg}"
            child.kill(); child.wait(timeout=5)
        finally:
            if child.poll() is None: child.kill(); child.wait(timeout=5)
            child.stdout.close();child.stderr.close()
    def reopen():
        x=sqlite3.connect(path,isolation_level=None); x.row_factory=sqlite3.Row
        x.execute("PRAGMA foreign_keys=ON"); x.execute("PRAGMA synchronous=FULL")
        assert x.execute("PRAGMA integrity_check").fetchone()[0]=="ok"
        return x
    terminate("uncommitted")
    c=reopen()
    assert intervals(c,g)==[(0,10000,"observed","app:editor")]
    assert c.execute("select last_sequence from generations where generation_id=?",(g,)).fetchone()[0]==1
    c.close(); print("PASS 20 killed fixture writer before commit: transaction rolled back")
    terminate("committed")
    c=reopen()
    assert intervals(c,g)==[(0,20000,"observed","app:editor")]
    assert ingest(c,batch(g,2,[span(10000,20000)]))=="duplicate"
    assert c.execute("select last_sequence from generations where generation_id=?",(g,)).fetchone()[0]==2
    c.close(); print("PASS 21 killed fixture writer after commit, before ACK: retry not double-counted")

if __name__=="__main__" and len(sys.argv)>1 and sys.argv[1]=="--crash-child":
    crash_child(*sys.argv[2:])
elif __name__=="__main__":
    print("Python SQLite",sqlite3.sqlite_version,"| synthetic test only | OS:",__import__("platform").system())
    with TemporaryDirectory(prefix="lifeos-fixture-") as tmp:
        path=str(Path(tmp)/"lifeos.sqlite3")
        c=open_db(path)
        try:
            functional(c)
            # Close/reopen to validate persisted progress / receipt replay.
            saved=c.execute("select generation_id,last_sequence from generations where generation_id=?",(uid("window-B"),)).fetchone()
            c.close(); c=sqlite3.connect(path,isolation_level=None); c.row_factory=sqlite3.Row
            c.execute("pragma foreign_keys=on");c.execute("pragma synchronous=FULL")
            assert c.execute("select last_sequence from generations where generation_id=?",(saved[0],)).fetchone()[0]==saved[1]
            assert ingest(c,batch(saved[0],2,[span(20000,30000)]))=="duplicate"
            print("PASS 18 committed sequence and duplicate receipt survive reopen")
            benchmark(c,path)
        finally: c.close()
        crash_tests(str(Path(tmp)/"crash.sqlite3"))
    print("All 21 checks passed. No production Rust engine or Windows measurement.")
