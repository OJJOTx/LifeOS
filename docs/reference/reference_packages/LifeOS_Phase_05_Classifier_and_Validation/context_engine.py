"""Phase 5 synthetic reference context classifier, not production Rust or extension."""
from dataclasses import dataclass, replace
from pathlib import Path
from urllib.parse import urlsplit, parse_qs
from collections import defaultdict
import json

CONFIG=json.loads((Path(__file__).resolve().parent/"rules.json").read_text())
BROWSER_APPS={"app:chrome","app:edge","app:firefox","app:brave","app:vivaldi","app:opera"}
QUALIFIED={"interactive_evidence","recent_input","passive_supported"}
CONF={"unknown":0,"low":1,"medium":2,"high":3}
GAP={"unknown","redacted","unavailable"}
@dataclass(frozen=True)
class Span:
    device:str
    kind:str
    start:int
    end:int
    state:str|None=None
    subject:str|None=None
    coverage:str="observed"
    data:dict|None=None
    stream:str="default"
    generation:str="default"
    @property
    def payload(self): return self.data or {}
@dataclass(frozen=True)
class Decision:
    category:str
    project:str|None
    confidence:str
    engagement:str
    alignment:str="not_evaluated"
    reasons:tuple[str,...]=()
    devices:tuple[str,...]=()
    rule_version:int=1
@dataclass(frozen=True)
class Plan:
    mode:str="focus"
    allowed_categories:tuple[str,...]=()
    allowed_projects:tuple[str,...]=()
    blocked_categories:tuple[str,...]=()
@dataclass(frozen=True)
class Override:
    start:int
    end:int
    device:str|None
    category:str
    project:str|None=None
    revision:int=1

def host_match(host,domain,subdomains=False):
    if not host: return False
    return host==domain or (subdomains and host.endswith("."+domain))

def sanitize_browser(url, *, private=False, approved_context=None, config=CONFIG):
    """Illustrative local parsing on already-authorized active-tab metadata.
    Returns safe domain and approved route labels, never raw URL/query/title.
    Excluded/private input returns neutral state only. No browser access.
    """
    if private: return {"coverage":"redacted","reason":"privacy"}
    if not isinstance(url,str) or len(url)>8192: return {"coverage":"unknown","reason":"invalid_url"}
    try:
        p=urlsplit(url)
        if p.scheme.lower() not in {"http","https"} or not p.hostname:
            return {"coverage":"unknown","reason":"unsupported_scheme"}
        host=p.hostname.rstrip(".").encode("idna").decode("ascii").lower()
        # Reject whitespace/invalid host characters; no substring domain match.
        if not host or any(c not in "abcdefghijklmnopqrstuvwxyz0123456789.-" for c in host):
            return {"coverage":"unknown","reason":"invalid_host"}
    except (ValueError,UnicodeError):
        return {"coverage":"unknown","reason":"invalid_url"}
    a=config["approved_resources"]
    if any(host_match(host,x,True) for x in a["excluded_domains"]):
        return {"coverage":"redacted","reason":"privacy"}
    route=None
    if host_match(host,"youtube.com",True):
        if p.path.startswith("/shorts/"): route="youtube.shorts"
        elif p.path=="/watch":
            # Use only an explicitly approved resource mapping locally; discard
            # the query, including the video ID and any other parameter.
            v=parse_qs(p.query).get("v",[""])[0]
            route=a["youtube_videos"].get(v,"youtube.watch")
    elif host_match(host,"github.com"):
        parts=p.path.strip("/").split("/")
        if len(parts)>=2: route=a["github_repos"].get("/".join(parts[:2]).lower())
    elif host_match(host,"chatgpt.com"):
        # approved_context must come from explicit local user binding, not page content.
        if approved_context in a["chatgpt_contexts"]: route=approved_context
    out={"coverage":"observed","domain":host,"rule_version":config["version"]}
    if route: out["route_key"]=route
    return out

def match_rule(*, app=None, domain=None, route=None, rule_version=None, config=CONFIG):
    if rule_version != config["version"]: route=None
    matches=[]
    for r in config["rules"]:
        if "app" in r and r["app"]!=app: continue
        if "domain" in r and not host_match(domain,r["domain"],r.get("subdomains",False)): continue
        if "route" in r and r["route"]!=route: continue
        matches.append(r)
    if not matches: return ("unknown",None,"unknown",("no_rule",))
    def rank(r):
        return (r["priority"],sum(k in r for k in ("app","domain","route")),int("domain" in r and not r.get("subdomains",False)))
    best_rank=max(map(rank,matches))
    tied=[r for r in matches if rank(r)==best_rank]
    if len({(r["category"],r.get("project")) for r in tied})>1:
        return ("unknown",None,"unknown",("conflicting_rules",))
    winner=sorted(tied,key=lambda r:r["id"])[0]
    return (winner["category"],winner.get("project"),winner["confidence"],("rule:"+winner["id"],))

def unknown(reason,engagement="unknown",category="unknown",device=None):
    return Decision(category,None,"unknown",engagement,reasons=(reason,),devices=(() if device is None else (device,)))
def available(rows):
    power=[r for r in rows if r.kind=="power"]
    desk=[r for r in rows if r.kind=="desktop_session"]
    for r in power+desk:
        if r.coverage=="redacted": return "private"
        if r.state in {"suspended","locked","disconnected"} and r.coverage=="observed": return "unavailable"
    if len(power)!=1 or len(desk)!=1: return "unknown"
    if power[0].coverage!="observed" or desk[0].coverage!="observed": return "unknown"
    return "available" if power[0].state=="awake" and desk[0].state=="unlocked" else "unknown"

def input_engagement(rows,threshold_ms):
    p=[r for r in rows if r.kind=="presence"]
    if len(p)!=1 or p[0].coverage not in {"observed","estimated"}: return "unknown"
    p=p[0]
    if p.state=="input_seen": return "interactive_evidence"
    if p.state=="no_input":
        if p.end-p.start>=threshold_ms: return "idle_unverified"
        # Lookback/normalizer attests a known prior input boundary. No inference
        # from a short no-input span beginning after boot or missing coverage.
        if p.payload.get("input_anchor_known") is True: return "recent_input"
    return "unknown"

def classify_device(rows,device,threshold_ms=180000,config=CONFIG):
    active=available(rows)
    if active=="unavailable": return unknown("locked_sleep_disconnected","unavailable","unavailable",device)
    if active=="private": return unknown("privacy","private","private",device)
    if active!="available": return unknown("availability_unknown",device=device)
    primary=[r for r in rows if r.kind in {"foreground","android_app"}]
    if len(primary)!=1: return unknown("missing_or_conflicting_foreground",device=device)
    fg=primary[0]
    if fg.coverage=="redacted": return unknown("privacy","private","private",device)
    if fg.coverage in GAP: return unknown("foreground_gap",device=device)
    app=fg.subject
    engagement=input_engagement(rows,threshold_ms)
    category,project,confidence,reasons=match_rule(app=app,config=config)
    # The typed correlation fields below are produced by the trusted normalizer;
    # this prototype does not claim that the browser provides a native HWND.
    if app in BROWSER_APPS:
        candidates=[r for r in rows if r.kind=="browser" and r.payload.get("browser_app")==app]
        # Private records contain no content; browser-family binding is stream metadata.
        # Fixture can identify private gap through neutral stream key (not a URL/title).
        if any(r.coverage=="redacted" for r in rows if r.kind=="browser" and
               (r.stream==app or r.payload.get("browser_app")==app)):
            return unknown("browser_privacy","private","private",device)
        matched=[r for r in candidates if r.coverage not in GAP and r.state=="focused_tab" and
                 r.payload.get("window_focused") is True and r.payload.get("match_status")=="matched"]
        if len(matched)!=1:
            return Decision("digital.browser",None,"low",engagement,
                            reasons=("browser_context_ambiguous" if len(matched)>1 else "browser_context_missing",),
                            devices=(device,),rule_version=config["version"])
        tab=matched[0]; t=tab.payload
        category,project,confidence,reasons=match_rule(app=app,domain=t.get("domain"),route=t.get("route_key"),
                                                      rule_version=t.get("rule_version"),config=config)
        if category=="unknown": category="digital.browser"; confidence="low"
        reasons+=("browser_foreground_overlap",)
        if t.get("media_playing") is True and t.get("progress_observed") is True and t.get("page_visible") is True:
            if engagement not in {"interactive_evidence","recent_input"}:
                engagement="passive_supported"
                reasons+=("visible_media_progress",)
        # Tab audible alone never changes engagement or education classification.
        # Lecture integration may enrich only with exact shared resource binding
        # in addition to surface app matching (below).
    lectures=[r for r in rows if r.kind=="lecture_playback" and r.coverage=="observed" and
              r.payload.get("surface_app")==app and r.payload.get("authenticated_integration") is True]
    if app in BROWSER_APPS:
        lectures=[r for r in lectures if t.get("resource_key") and t["resource_key"]==r.subject]
    if len(lectures)==1:
        l=lectures[0]
        if l.state=="playing":
            category,project,confidence="study.lecture",l.payload.get("course"),"high"
            reasons=("lecture_integration","foreground_surface_matched")
            if l.payload.get("progress_observed") is True and l.payload.get("visible") is True and engagement not in {"interactive_evidence","recent_input"}:
                engagement="passive_supported"; reasons+=("visible_lecture_progress",)
        elif l.state in {"paused","buffering"}:
            reasons+=("lecture_not_playing",)
    if fg.coverage=="estimated" or (app in BROWSER_APPS and tab.coverage=="estimated"):
        if confidence=="high": confidence="medium"
        elif confidence=="medium": confidence="low"
        reasons+=("estimated_source_coverage",)
    # Android foreground can be counted as device screen-use evidence only when
    # availability is established. It does not prove input/attention.
    return Decision(category,project,confidence,engagement,reasons=reasons,devices=(device,),rule_version=config["version"])

def override_device(d, ovs, device):
    if d.category in {"private","unavailable"} or d.engagement in {"private","unavailable"}: return d
    matches=[o for o in ovs if o.device==device]
    if not matches: return d
    o=max(matches,key=lambda x:x.revision)
    return replace(d,category=o.category,project=o.project,confidence="high",
                   reasons=d.reasons+("user_label_override",))
def project_match(a,b): return a is not None and a==b
def cat_match(cat,root): return cat==root or cat.startswith(root+".")
def person_decision(ds,ovs,config=CONFIG):
    quality=[d for d in ds if d.engagement in QUALIFIED]
    if not quality:
        if any(d.category=="private" for d in ds): return unknown("private_or_unattributed","private","private")
        if any(d.engagement=="unavailable" for d in ds): return unknown("device_unavailable_no_qualified_engagement")
        return unknown("no_qualified_engagement")
    # Prefer one interactive signal over a concurrent passive stream, without
    # claiming the passive stream is absent. Two distinct equally eligible
    # categories are mixed; never auto-mark phone use as distraction.
    interactive=[d for d in quality if d.engagement=="interactive_evidence"]
    pool=interactive or quality
    if len({(x.category,x.project) for x in pool})>1:
        out=Decision("mixed",None,"unknown","interactive_evidence" if interactive else "passive_supported",
                     reasons=("simultaneous_conflicting_activities",),devices=tuple(sorted({dev for d in quality for dev in d.devices})),rule_version=config["version"])
    else:
        best=max(pool,key=lambda x:(CONF[x.confidence],x.engagement=="interactive_evidence"))
        out=replace(best,devices=tuple(sorted({dev for d in quality for dev in d.devices})),
                    reasons=best.reasons+(("parallel_activity",) if len(quality)>1 else ()))
    person_ovs=[o for o in ovs if o.device is None]
    if person_ovs:
        o=max(person_ovs,key=lambda x:x.revision)
        out=replace(out,category=o.category,project=o.project,confidence="high",
                    reasons=out.reasons+("user_person_label_override",))
    return out
def align(d,plan):
    if not plan: return replace(d,alignment="not_evaluated")
    if d.engagement not in QUALIFIED: return replace(d,alignment="not_attributed")
    if d.category=="mixed": return replace(d,alignment="conflict")
    if plan.mode=="break": return replace(d,alignment="break")
    if d.confidence in {"low","unknown"} or d.category=="unknown": return replace(d,alignment="unknown")
    # Blocked category means user explicitly opted into this rule in the plan.
    # An exact permitted project can override a broader blocked category.
    if any(project_match(d.project,p) for p in plan.allowed_projects): return replace(d,alignment="aligned")
    if any(cat_match(d.category,x) for x in plan.blocked_categories): return replace(d,alignment="off_plan_pending")
    if any(cat_match(d.category,x) for x in plan.allowed_categories): return replace(d,alignment="aligned")
    if d.category in {"digital.ai_assistant","digital.document","media.video","digital.browser"}:
        return replace(d,alignment="unknown")
    return replace(d,alignment="unplanned")

def fuse(rows,start,end,*,plan=None,overrides=(),threshold_ms=180000,config=CONFIG):
    """Sweep all half-open source/override boundaries; output person and
    per-device spans. Expected normalized synthetic rows, no actual collectors."""
    additions=defaultdict(list); removals=defaultdict(list); points={start,end}
    devices=set()
    hard_boundaries=set()
    by_stream=defaultdict(list)
    for r in rows: by_stream[(r.device,r.kind,r.stream)].append(r)
    for stream_rows in by_stream.values():
        ordered=sorted(stream_rows,key=lambda x:(x.start,x.end))
        for before,after in zip(ordered,ordered[1:]):
            if before.generation!=after.generation:
                hard_boundaries.add(after.start)
    for i,r in enumerate(rows):
        if not (type(r.start) is int and type(r.end) is int and r.end>r.start): raise ValueError("invalid source interval")
        if r.end<=start or r.start>=end: continue
        a,b=max(start,r.start),min(end,r.end); points.update([a,b]); additions[a].append((i,r));removals[b].append(i);devices.add(r.device)
    for o in overrides:
        if o.end>start and o.start<end: points.update([max(start,o.start),min(end,o.end)])
    active={}; cells=[]; timeline=sorted(points)
    for a,b in zip(timeline,timeline[1:]):
        for i in removals[a]: active.pop(i,None)
        for i,r in additions[a]: active[i]=r
        by_device=defaultdict(list)
        for r in active.values(): by_device[r.device].append(r)
        ovs=[o for o in overrides if o.start<=a and o.end>=b]
        per={dev:override_device(classify_device(by_device[dev],dev,threshold_ms,config),ovs,dev) for dev in sorted(devices)}
        person=align(person_decision(list(per.values()),ovs,config),plan)
        cells.append((a,b,person,per))
    # Candidate requires sustained contiguous matching off-plan activity. Split
    # when category/project changes, plan changes or eligibility is lost.
    i=0
    while i<len(cells):
        if cells[i][2].alignment!="off_plan_pending": i+=1;continue
        j=i+1; key=(cells[i][2].category,cells[i][2].project)
        while j<len(cells) and cells[j][0] not in hard_boundaries and cells[j][2].alignment=="off_plan_pending" and (cells[j][2].category,cells[j][2].project)==key: j+=1
        tag="off_plan_candidate" if cells[j-1][1]-cells[i][0]>=30000 else "unplanned"
        for k in range(i,j):
            a,b,d,per=cells[k];cells[k]=(a,b,replace(d,alignment=tag),per)
        i=j
    # Merge only exactly equal interpretations, not across marked source gaps.
    out=[]
    for a,b,d,per in cells:
        if out and a not in hard_boundaries and out[-1][1]==a and out[-1][2:]==(d,per): out[-1]=(out[-1][0],b,d,per)
        else: out.append((a,b,d,per))
    return out
