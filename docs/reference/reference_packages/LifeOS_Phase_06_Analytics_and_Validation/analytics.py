"""LifeOS Phase 6: synthetic reference analytics, not a production service.
Time unit: integer milliseconds, half-open intervals. No personal-data access.
"""
from dataclasses import dataclass, field
from collections import Counter, defaultdict
from datetime import datetime, date, time as civil_time, timedelta
from zoneinfo import ZoneInfo
from math import isfinite
from statistics import median

MINUTE=60000
QUALIFIED={"interactive_evidence","recent_input","passive_supported"}
KNOWN={"aligned","unplanned","off_plan_candidate"}

def interval(a,b):
    if type(a) is not int or type(b) is not int or b<=a: raise ValueError("invalid interval")
    return a,b
def union(xs):
    out=[]
    for a,b in sorted(interval(a,b) for a,b in xs):
        if out and a<=out[-1][1]: out[-1]=(out[-1][0],max(b,out[-1][1]))
        else: out.append((a,b))
    return out
def intersect(a,b):
    a,b=union(a),union(b); i=j=0;out=[]
    while i<len(a) and j<len(b):
        x,y=max(a[i][0],b[j][0]),min(a[i][1],b[j][1])
        if x<y: out.append((x,y))
        if a[i][1]<b[j][1]:i+=1
        else:j+=1
    return out
def subtract(a,b):
    out=union(a)
    for lo,hi in union(b):
        nxt=[]
        for x,y in out:
            if hi<=x or lo>=y:nxt.append((x,y))
            else:
                if x<lo:nxt.append((x,lo))
                if hi<y:nxt.append((hi,y))
        out=nxt
    return out
def duration(xs):return sum(b-a for a,b in union(xs))
def day_bounds(day,tz="Africa/Cairo"):
    """Local civil day -> UTC epoch ms; not a fixed 24-hour assumption."""
    if isinstance(day,str):day=date.fromisoformat(day)
    a=datetime.combine(day,civil_time.min,tzinfo=ZoneInfo(tz))
    b=datetime.combine(day+timedelta(days=1),civil_time.min,tzinfo=ZoneInfo(tz))
    return int(a.timestamp()*1000),int(b.timestamp()*1000)
@dataclass(frozen=True)
class Slice:
    start:int
    end:int
    category:str
    project:str|None
    engagement:str
    alignment:str
    confidence:str="medium"
    hard_boundary:bool=False
@dataclass(frozen=True)
class Manual:
    start:int
    end:int
    category:str
    project:str|None
    alignment:str
    confirmed:bool=True
@dataclass(frozen=True)
class Outcome:
    task_id:str
    weight:float
    progress:float|None # 0 = known incomplete; None = status not available
@dataclass(frozen=True)
class Plan:
    day_start:int
    day_end:int
    windows:tuple[tuple[int,int],...]=()
    breaks:tuple[tuple[int,int],...]=()
    target_ms:int=0
    outcomes:tuple[Outcome,...]=()
    weights:dict=field(default_factory=lambda:{"outcomes":50,"attainment":30,"alignment":20})
    include_confirmed_self_report:bool=False
    coverage_gate:float=.8
    rest_day:bool=False
    policy_version:str="1"
    plan_version:str="1"
@dataclass(frozen=True)
class Cell:
    start:int
    end:int
    state:str
    evidence:str
    category:str
    project:str|None
    reason:str
    hard_boundary:bool=False

def validate_slices(rows):
    rows=sorted(rows,key=lambda r:(r.start,r.end))
    for i,r in enumerate(rows):
        interval(r.start,r.end)
        if i and rows[i-1].end>r.start:raise ValueError("person timeline overlaps")
    return rows
def status(r):
    if r is None:return "unknown","missing"
    if r.alignment=="conflict" or r.category=="mixed":return "unknown","conflict"
    if r.category=="private" or r.engagement=="private":return "unknown","private"
    if r.engagement=="unavailable" or r.category=="unavailable":return "unknown","device_unavailable"
    if r.engagement in QUALIFIED and r.alignment in KNOWN and r.confidence in {"medium","high"}:
        return r.alignment,"qualified_context"
    return "unknown","unverified_or_uncategorized"

def scope_cells(rows,windows,manual=(),include_manual=False):
    """Canonical person stream, aligned to explicit evaluation windows."""
    rows=validate_slices(rows); manual=list(manual)
    for m in manual:
        interval(m.start,m.end)
        if m.alignment not in {"aligned","unplanned"}:raise ValueError("manual alignment must be explicit and nonpunitive")
    out=[]
    for lo,hi in union(windows):
        starts=defaultdict(list); ends=defaultdict(list); points={lo,hi}
        for i,r in enumerate(rows):
            a,b=max(lo,r.start),min(hi,r.end)
            if a<b:
                starts[a].append(("r",i,r));ends[b].append(("r",i));points.update((a,b))
        if include_manual:
            for i,m in enumerate(manual):
                a,b=max(lo,m.start),min(hi,m.end)
                if a<b and m.confirmed:
                    starts[a].append(("m",i,m));ends[b].append(("m",i));points.update((a,b))
        active={}; ps=sorted(points)
        for a,b in zip(ps,ps[1:]):
            for k,i in ends[a]:active.pop((k,i),None)
            for k,i,x in starts[a]:active[(k,i)]=x
            vals=[x for (k,_),x in active.items() if k=="r"]; assert len(vals)<=1
            r=vals[0] if vals else None; state,reason=status(r)
            ev=r.engagement if state!="unknown" else "unknown"
            cat,proj=(r.category,r.project) if r else ("unknown",None)
            hard=(a==lo or (r is not None and r.start==a and r.hard_boundary))
            ms=[x for (k,_),x in active.items() if k=="m"]
            if ms and state=="unknown" and reason!="conflict":
                identities={(x.category,x.project,x.alignment) for x in ms}
                if len(identities)==1:
                    cat,proj,state=next(iter(identities)); ev="self_reported";reason="confirmed_manual"
                else: reason="manual_conflict"
            # Known telemetry wins over overlapping manual record; explicit
            # attribution correction belongs to Phase 5, not duration inflation.
            cell=Cell(a,b,state,ev,cat,proj,reason,hard)
            if out and not hard and out[-1].end==a and (
                out[-1].state,out[-1].evidence,out[-1].category,out[-1].project,out[-1].reason)==(
                state,ev,cat,proj,reason):
                prev=out[-1];out[-1]=Cell(prev.start,b,state,ev,cat,proj,reason,prev.hard_boundary)
            else:out.append(cell)
    return out

def metrics(cells):
    totals=Counter();evidence=Counter();categories=Counter();reasons=Counter()
    for c in cells:
        n=c.end-c.start;totals[c.state]+=n; evidence[c.evidence]+=n
        if c.state!="unknown":categories[c.category]+=n
        else:reasons[c.reason]+=n
    scope=sum(totals.values());a=totals["aligned"];u=totals["unknown"]
    known=scope-u
    return {"scope_ms":scope,"aligned_ms":a,"unplanned_ms":totals["unplanned"],
            "off_plan_ms":totals["off_plan_candidate"],"unknown_ms":u,
            "coverage":known/scope if scope else None,
            "known_alignment":a/known if known else None,"evidence_ms":dict(evidence),
            "category_ms":dict(categories),"unknown_reasons_ms":dict(reasons),
            "aligned_interactive_ms":sum(c.end-c.start for c in cells if c.state=="aligned" and c.evidence in {"interactive_evidence","recent_input"}),
            "aligned_passive_ms":sum(c.end-c.start for c in cells if c.state=="aligned" and c.evidence=="passive_supported"),
            "aligned_self_reported_ms":sum(c.end-c.start for c in cells if c.state=="aligned" and c.evidence=="self_reported")}

def outcomes_summary(outcomes):
    seen=set();total=known=credit=0
    for o in outcomes:
        if o.task_id in seen or not o.task_id:raise ValueError("duplicate/empty planned task")
        if not isfinite(o.weight) or o.weight<=0:raise ValueError("invalid outcome weight")
        seen.add(o.task_id); total+=o.weight
        if o.progress is not None:
            if not isfinite(o.progress) or not 0<=o.progress<=1:raise ValueError("invalid outcome progress")
            known+=o.weight;credit+=o.weight*o.progress
    coverage=known/total if total else None
    return {"total_weight":total,"known_weight":known,"completed_weight":credit,"coverage":coverage,
            "lower":credit/total if total else None,"upper":min(1,(credit+total-known)/total) if total else None,
            "planned_tasks":len(outcomes),"completed_tasks":sum(o.progress==1 for o in outcomes),"unknown_tasks":sum(o.progress is None for o in outcomes)}

def validate_plan(plan):
    interval(plan.day_start,plan.day_end)
    if not 0<=plan.coverage_gate<=1:raise ValueError("coverage gate")
    if type(plan.target_ms) is not int or plan.target_ms<0:raise ValueError("target")
    if any(k not in {"outcomes","attainment","alignment"} or not isfinite(v) or v<0 for k,v in plan.weights.items()):
        raise ValueError("weights")
    if not plan.rest_day and abs(sum(plan.weights.values())-100)>1e-9:raise ValueError("weights must total 100")
    for a,b in [*plan.windows,*plan.breaks]:
        interval(a,b)
        if a<plan.day_start or b>plan.day_end:raise ValueError("plan interval outside civil day")
    outcomes_summary(plan.outcomes)
def plan_scope(plan):
    return subtract(plan.windows,plan.breaks)
def raw_metrics(rows,day_start,day_end,device_usage=None):
    rows=validate_slices(rows);window=[(day_start,day_end)]
    q=[(r.start,r.end) for r in rows if r.engagement in QUALIFIED]
    bycategory=Counter();byengagement=Counter()
    for r in rows:
        a,b=max(day_start,r.start),min(day_end,r.end)
        if b>a and r.engagement in QUALIFIED:
            bycategory[r.category]+=b-a;byengagement[r.engagement]+=b-a
    dev= None if device_usage is None else {d:duration(intersect(spans,window)) for d,spans in device_usage.items()}
    # Only time union of independently observed device-use intervals;
    # not an attention or productivity measure.
    device_union=None if device_usage is None else duration(intersect([x for xs in device_usage.values() for x in xs],window))
    return {"evidence_qualified_ms":duration(intersect(q,window)),"evidence_category_ms":dict(bycategory),
            "engagement_ms":dict(byengagement),"device_usage_ms":dev,"observed_device_union_ms":device_union}

def bouts(cells):
    aligned=[]; off=[]
    for c in cells:
        if c.state=="aligned":
            # Course/project identity defines continuity; resource/app changes
            # within the same project are not automatically interruptions.
            key=c.project or c.category
            if aligned and not c.hard_boundary and aligned[-1][1]==c.start and aligned[-1][2]==key:
                aligned[-1]=(aligned[-1][0],c.end,key)
            else:aligned.append((c.start,c.end,key))
        if c.state=="off_plan_candidate":
            if off and not c.hard_boundary and off[-1][1]==c.start:off[-1]=(off[-1][0],c.end)
            else:off.append((c.start,c.end))
    recovery=[];censored=0
    for start,end in off:
        cursor=end;ready=False
        for c in cells:
            if c.end<=end:continue
            if c.start!=cursor or c.hard_boundary or c.state=="unknown":break
            if c.state=="aligned":
                recovery.append(c.start-end);ready=True;break
            cursor=c.end
        if not ready:censored+=1
    return {"aligned_bouts":len(aligned),"longest_bout_ms":max([b-a for a,b,_ in aligned],default=0),
            "off_plan_episodes":len(off),"off_plan_ms":sum(b-a for a,b in off),
            "observed_recovery_ms":recovery,"median_recovery_ms":median(recovery) if recovery else None,
            "censored_recoveries":censored}

def evaluate(plan,rows,*,manual=(),device_usage=None,now=None,finalized=True):
    """Compare against a frozen plan revision; caller controls finalization.
    No score from a partial day or no declared evaluation scope.
    """
    rows=validate_slices(rows);validate_plan(plan)
    cutoff=plan.day_end if now is None else min(plan.day_end,max(plan.day_start,now))
    full=plan_scope(plan); elapsed=intersect(full,[(plan.day_start,cutoff)]) if cutoff>plan.day_start else []
    cells=scope_cells(rows,elapsed,manual,plan.include_confirmed_self_report)
    m=metrics(cells); o=outcomes_summary(plan.outcomes); f=bouts(cells)
    raw=raw_metrics(rows,plan.day_start,cutoff,device_usage) if cutoff>plan.day_start else {
        "evidence_qualified_ms":0,"evidence_category_ms":{},"engagement_ms":{},"device_usage_ms":None if device_usage is None else {},"observed_device_union_ms":None if device_usage is None else 0}
    out={"policy_version":plan.policy_version,"plan_version":plan.plan_version,
         "weights":dict(plan.weights),"scope_ms":duration(full),"elapsed":m,
         "outcomes":o,"focus":f,"raw":raw,"components":{},"score_range":None,"score":None}
    if plan.rest_day:out["status"]="rest_day";return out
    a,u,s=m["aligned_ms"],m["unknown_ms"],m["scope_ms"]
    if plan.target_ms>0:out["aligned_target_progress"]=min(1,a/plan.target_ms)
    if not finalized or cutoff<plan.day_end:
        out["status"]="in_progress";return out
    enabled={k:w for k,w in plan.weights.items() if w>0}
    if ("attainment" in enabled or "alignment" in enabled) and s==0:
        out["status"]="not_scored";out["reason"]="no_evaluation_scope";return out
    if "attainment" in enabled and (plan.target_ms<=0 or plan.target_ms>duration(full)):
        out["status"]="not_scored";out["reason"]="missing_or_inconsistent_time_target";return out
    if "outcomes" in enabled and o["total_weight"]==0:
        out["status"]="not_scored";out["reason"]="no_planned_outcomes";return out
    comps={}
    if "outcomes" in enabled:comps["outcomes"]=(o["lower"],o["upper"],o["coverage"])
    if "attainment" in enabled:comps["attainment"]=(min(1,a/plan.target_ms),min(1,(a+u)/plan.target_ms),m["coverage"])
    if "alignment" in enabled:comps["alignment"]=(a/s,(a+u)/s,m["coverage"])
    lo=sum(enabled[k]*v[0] for k,v in comps.items());hi=sum(enabled[k]*v[1] for k,v in comps.items())
    assert -1e-9<=lo<=hi+1e-9<=100+1e-8
    out["components"]={k:{"low":x,"high":y,"coverage":c,"weight":enabled[k]} for k,(x,y,c) in comps.items()}
    out["score_range"]=[lo,hi]
    if any(v[2] is None or v[2]<plan.coverage_gate for v in comps.values()):
        out["status"]="insufficient_evidence"
    elif abs(hi-lo)<1e-9:
        out["status"]="complete";out["score"]=lo
    else:out["status"]="range"
    return out

@dataclass(frozen=True)
class Playback:
    wall_start:int
    wall_end:int
    content_start:int
    content_end:int
    rate:float
    state:str="advance" # validated monotonic advance vs seek, pause, buffer
    verified:bool=True
def lecture_progress(length_ms,segments,completion_status=None):
    if type(length_ms) is not int or length_ms<=0:raise ValueError("invalid lecture duration")
    content=[];wall=[];ignored=0
    for p in segments:
        interval(p.wall_start,p.wall_end)
        if (p.state!="advance" or not p.verified or not isfinite(p.rate) or p.rate<=0
            or type(p.content_start) is not int or type(p.content_end) is not int
            or not 0<=p.content_start<p.content_end<=length_ms
            or p.content_end-p.content_start>(p.wall_end-p.wall_start)*p.rate+2000):
            ignored+=1;continue
        a,b=max(0,p.content_start),min(length_ms,p.content_end)
        if a<b:content.append((a,b));wall.append((p.wall_start,p.wall_end))
        else:ignored+=1
    unique=duration(content)
    return {"unique_content_ms":unique,"content_coverage":unique/length_ms,
            "verified_playback_wall_ms":duration(wall),"completion_status":completion_status,
            "ignored_segments":ignored,"covered_content_ranges":union(content)}

def unplanned_day(rows,day_start,day_end,device_usage=None):
    """Metrics without a plan. Do not evaluate an unplanned day."""
    return {"status":"no_plan","score":None,"score_range":None,
            "raw":raw_metrics(rows,day_start,day_end,device_usage)}

def weekly(summaries):
    """Aggregate comparable raw numerators, not an average of daily scores.
    Caller selects a calendar week and matching policy/plan metric scope.
    """
    counts=Counter(r["status"] for r in summaries)
    eligible=[r for r in summaries if r["status"] not in {"rest_day","no_plan","in_progress"} and "elapsed" in r]
    totals=Counter()
    for r in eligible:
        for k in ("scope_ms","aligned_ms","unplanned_ms","off_plan_ms","unknown_ms"):
            totals[k]+=r["elapsed"][k]
    s=totals["scope_ms"];known=s-totals["unknown_ms"]
    return {"status_counts":dict(counts),"totals":dict(totals),
            "known_alignment":totals["aligned_ms"]/known if known else None,
            "coverage":known/s if s else None,"daily_scores_averaged":False}
