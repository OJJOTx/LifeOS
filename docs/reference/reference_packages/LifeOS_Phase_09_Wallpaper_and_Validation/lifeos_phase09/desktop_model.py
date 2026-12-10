"""Phase 9 reference model: redacted snapshot, freshness, refresh and wallpaper ownership.
Pure Python. No Windows calls or user system changes."""
from dataclasses import dataclass
import hashlib, json, math, unicodedata, datetime
from zoneinfo import ZoneInfo, ZoneInfoNotFoundError

MIN_REFRESH_MS=60_000
STALE_MS=180_000
VALID_SCORE={"in_progress","no_plan","rest_day","not_scored","insufficient_evidence","range","complete"}
STATUS={"in_progress","complete","no_plan","rest_day","not_scored","insufficient_evidence","range"}
FOCUS={"idle","requested","pending_target","active","partial","unavailable","ended","revoked","expired","break"}
DEVICE={"available","unavailable","unknown","paused","revoked","syncing"}
TASK={"done","in_progress","todo"}
class Rejected(ValueError):pass

def req(cond,msg):
    if not cond:raise Rejected(msg)
def num(v,low=0,high=2**53-1):return type(v) is int and low<=v<=high
def fraction(v):return type(v) in (int,float) and math.isfinite(v) and 0<=v<=1
def safe_alias(v):
    # Only owner-approved public aliases; not a semantic PII detector.
    if not isinstance(v,str) or not v or any(unicodedata.category(c).startswith("C") for c in v):return None
    if any(c in v for c in ("/","\\",":","@","?","#","\n","\r","\t")):return None
    v=" ".join(v.split())
    return v if 0<len(v)<=64 else None
def fingerprint(obj):
    return hashlib.sha256(json.dumps(obj,sort_keys=True,separators=(",",":"),ensure_ascii=False,allow_nan=False).encode()).hexdigest()

def project(snapshot,allow_aliases=False,show_score=False):
    """Allowlist output only; invalid projection fails closed.
    Phase 7 standard fields + optional restricted wallpaper task projection."""
    req(isinstance(snapshot,dict),"snapshot")
    req(snapshot.get("schema_version")==1 and type(snapshot.get("schema_version")) is int,"schema")
    p=snapshot.get("privacy")
    req(isinstance(p,dict) and p.get("projection")=="wallpaper-redacted" and type(p.get("paused")) is bool,"projection")
    if p["paused"]:return {"mode":"privacy","reason":"Tracking paused"}
    date=snapshot.get("local_date")
    try:datetime.date.fromisoformat(date)
    except (ValueError,TypeError):raise Rejected("date")
    asof=snapshot.get("as_of_ms")
    req(num(asof,0,253402300799999),"as_of")
    try:
        z=ZoneInfo(snapshot.get("zone","UTC"))
        timestamp=datetime.datetime.fromtimestamp(asof/1000,z).strftime("%H:%M")
    except (ZoneInfoNotFoundError,TypeError,ValueError,OverflowError,OSError):
        timestamp=datetime.datetime.fromtimestamp(asof/1000,datetime.timezone.utc).strftime("%H:%M UTC")
    status=snapshot.get("plan_status")
    req(status in STATUS,"plan status")
    req(num(snapshot.get("plan_revision")),"plan revision")
    s=snapshot.get("study");o=snapshot.get("outcomes")
    req(isinstance(s,dict) and isinstance(o,dict),"study/outcomes")
    a,t,c=s.get("aligned_ms"),s.get("target_ms"),s.get("coverage")
    req((a is None or num(a)) and (t is None or num(t,1)) and (c is None or fraction(c)),"study values")
    completed,planned=o.get("completed"),o.get("planned")
    req((completed is None or num(completed)) and (planned is None or num(planned)) and (completed is None or planned is None or completed<=planned),"outcomes")
    f=snapshot.get("focus");req(isinstance(f,dict) and f.get("state") in FOCUS,"focus")
    actual=f.get("phone_actual","unavailable")
    req(actual in {"applied","requested","pending","unavailable","expired","released","revoked","conflict","idle","unknown"},"phone status")
    h=snapshot.get("health");req(isinstance(h,dict),"health")
    health={k:h.get(k,"unknown") for k in ("desktop","browser","student_tracker","android")}
    req(all(v in DEVICE for v in health.values()),"health enums")
    # Never claim phone applied unless Core indicates source available and confirmed freshness.
    if health["android"]!="available" or f.get("phone_confirmed_fresh") is not True:
        actual="unavailable"
    mode="focus" if f["state"] in ("active","partial","requested","pending_target") else "break" if f["state"]=="break" else "review" if status in ("complete","range") else "rest" if status=="rest_day" else "no_plan" if status=="no_plan" else "daily"
    tasks=[]
    raw=snapshot.get("wallpaper_tasks",[])
    req(isinstance(raw,list) and len(raw)<=50,"task list")
    for i,item in enumerate(raw[:3]):
        req(isinstance(item,dict) and item.get("status") in TASK,"task status")
        alias=safe_alias(item.get("public_alias")) if allow_aliases and item.get("alias_approved") is True else None
        tasks.append({"label":alias or "Planned task "+str(i+1),"status":item["status"]})
    score={"state":"hidden","text":None}
    sc=snapshot.get("score",{});req(isinstance(sc,dict) and sc.get("status") in VALID_SCORE,"score status")
    if show_score:
        if sc["status"]=="complete" and status=="complete":
            v=sc.get("value");req(type(v) in (int,float) and math.isfinite(v) and 0<=v<=100,"score exact")
            score={"state":"complete","text":f"{v:.1f}".rstrip("0").rstrip(".")}
        elif sc["status"]=="range" and status in ("complete","range"):
            lo,hi=sc.get("lower"),sc.get("upper")
            req(type(lo) in (int,float) and type(hi) in (int,float) and math.isfinite(lo) and math.isfinite(hi) and 0<=lo<=hi<=100,"score range")
            score={"state":"range","text":f"{lo:.1f}".rstrip("0").rstrip(".")+"–"+f"{hi:.1f}".rstrip("0").rstrip(".")}
        else:score={"state":"in_progress" if sc["status"] in ("complete","range") else sc["status"],"text":None}
    if status in ("rest_day","no_plan"):
        tasks=[];completed=None;planned=None;c=None
        if show_score:score={"state":status,"text":None}
    return {"mode":mode,"date":date,"as_of_label":timestamp,"plan_status":status,
        "aligned_ms":a if status not in ("no_plan","rest_day") else None,
        "target_ms":t if status not in ("no_plan","rest_day") else None,
        "coverage":c,"completed":completed,"planned":planned,"tasks":tasks,
        "score":score,"focus":f["state"],"phone":actual,"health":health}

class SnapshotController:
    def __init__(self,allow_aliases=False,show_score=False):
        self.epoch=None;self.seq=-1;self.view=None;self.received_mono=None;self.valid_until=None
        self.connected=False;self.local_privacy=False;self.locked=False
        self.allow_aliases=allow_aliases;self.show_score=show_score
    def connect(self,epoch):
        req(isinstance(epoch,str) and 0<len(epoch)<=128,"epoch")
        # Trusted handshake only. Reconnecting to same epoch retains seq but
        # requests full snapshot; allow exact latest full on new connection.
        if self.epoch!=epoch:self.seq=-1
        self.epoch=epoch;self.connected=True;self.view=None;self.received_mono=None
    def disconnect(self):
        self.connected=False;self.view=None;self.received_mono=None
    def set_locked(self,value):
        self.locked=bool(value);self.view=None;self.received_mono=None
    def set_privacy(self,value):
        self.local_privacy=bool(value);self.view=None;self.received_mono=None
    def apply(self,snapshot,mono,wall):
        req(self.connected and snapshot.get("engine_epoch")==self.epoch,"wrong connection epoch")
        seq=snapshot.get("snapshot_seq");asof=snapshot.get("as_of_ms")
        req(num(seq) and seq>=self.seq and (seq>self.seq or self.view is None),"old/duplicate snapshot")
        req(num(asof) and wall-STALE_MS<=asof<=wall+5000,"stale/future snapshot")
        req(num(mono),"monotonic time")
        try:v=project(snapshot,self.allow_aliases,self.show_score)
        except Rejected:
            self.view=None;self.received_mono=None
            raise
        self.view=v;self.seq=seq;self.received_mono=mono;self.valid_until=mono+max(0,STALE_MS-max(0,wall-asof))
    def current(self,mono):
        if self.locked or self.local_privacy:return {"mode":"privacy","reason":"Personal details hidden"}
        if not self.connected or self.view is None:return {"mode":"offline","reason":"Waiting for LifeOS"}
        if mono<self.received_mono or mono>=self.valid_until:return {"mode":"offline","reason":"Snapshot unavailable"}
        return self.view

class RefreshGate:
    def __init__(self,min_ms=MIN_REFRESH_MS):
        self.min_ms=min_ms;self.last_mono=None;self.last_hash=None;self.last_mode=None;self.suppressed=False
    def decision(self,view,layout_key,mono,forced=False):
        h=fingerprint([{k:v for k,v in view.items() if k!="as_of_label"},layout_key])
        urgent=view.get("mode") in ("privacy","offline") and view.get("mode")!=self.last_mode
        if h==self.last_hash:return False,h
        if urgent or forced:return True,h
        if self.suppressed:return False,h
        if self.last_mono is None or mono<self.last_mono or mono-self.last_mono>=self.min_ms:return True,h
        return False,h
    def committed(self,view,h,mono):
        self.last_hash=h;self.last_mono=mono;self.last_mode=view["mode"]

@dataclass(frozen=True)
class Monitor:
    width:int
    height:int
    work:tuple  # local pixel coordinates x,y,x2,y2
    icon_fraction:float=.25
    icon_side:str="left"
    def validate(self):
        req(num(self.width,320,7680) and num(self.height,240,4320),"size")
        req(self.width*self.height<=33_177_600,"pixel budget")
        req(isinstance(self.work,tuple) and len(self.work)==4 and all(num(x) for x in self.work),"work")
        l,t,r,b=self.work
        req(0<=l<r<=self.width and 0<=t<b<=self.height,"work area")
        req(fraction(self.icon_fraction) and self.icon_fraction<=.5 and self.icon_side in ("left","right","none"),"icon zone")
    def layout(self):
        self.validate()
        l,t,r,b=self.work
        margin=max(12,round(min(self.width,self.height)*.035))
        reserve=round((r-l)*self.icon_fraction)
        if self.icon_side=="left":l+=reserve
        if self.icon_side=="right":r-=reserve
        l+=margin;r-=margin;t+=margin;b-=margin
        w,h=r-l,b-t
        req(w>=80 and h>=80,"safe area too small")
        if w/h>=1.12:tw,th,kind=1152,874,"wide"
        else:tw,th,kind=670,910,"compact"
        scale=min(w/tw,h/th)
        if scale<.43:tw,th,kind=440,370,"minimal";scale=min(w/tw,h/th)
        req(scale>=.35,"safe layout too small")
        x=l+(w-tw*scale)/2;y=t+(h-th*scale)/2
        return {"kind":kind,"scale":scale,"rect":(x,y,x+tw*scale,y+th*scale),"safe":(l,t,r,b),"base":(tw,th)}

class MockWallpaperAdapter:
    """Simulates COM; explicitly not Windows or filesystem control."""
    def __init__(self,paths=None):
        self.paths=dict(paths or {"primary":"original.jpg"})
        self.fail=set()
    def get(self,monitor):return self.paths.get(monitor)
    def set(self,monitor,path):
        if monitor in self.fail or monitor not in self.paths:return False
        self.paths[monitor]=path;return True

class WallpaperOwnership:
    def __init__(self,adapter):
        self.adapter=adapter;self.monitors={};self.enabled=False
    def enable(self,monitors,compatible=True):
        req(not self.enabled and compatible,"enable requires compatible explicit mode")
        self.enabled=True
        for m in monitors:
            p=self.adapter.get(m)
            if p is not None:self.monitors[m]={"original":p,"last":None,"owned":True}
    def apply(self,m,path):
        if not self.enabled or m not in self.monitors:return "disabled"
        s=self.monitors[m]
        if not s["owned"]:return "external-change"
        current=self.adapter.get(m)
        expected=s["last"] if s["last"] is not None else s["original"]
        if current!=expected:s["owned"]=False;return "external-change"
        if not self.adapter.set(m,path):return "failed"
        s["last"]=path
        if self.adapter.get(m)!=path:s["owned"]=False;return "uncertain"
        return "applied"
    def disable(self):
        result={}
        for m,s in self.monitors.items():
            if s["owned"] and s["last"] is not None and self.adapter.get(m)==s["last"]:
                result[m]="restored" if self.adapter.set(m,s["original"]) else "restore-failed"
            else:result[m]="left-unchanged"
        self.enabled=False
        return result
