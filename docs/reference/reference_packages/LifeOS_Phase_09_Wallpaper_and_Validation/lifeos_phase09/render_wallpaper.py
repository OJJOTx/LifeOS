"""Original LifeOS wallpaper renderer. Offline only; renders images, never applies wallpaper."""
from pathlib import Path
from functools import lru_cache
from PIL import Image, ImageDraw, ImageFont
from datetime import date
import os, json, argparse, math, tempfile
from desktop_model import Monitor, project

PALETTES={
 "midnight":{"bg":"#0A1822","outer":"#071018","panel":"#102330","panel2":"#142A38","line":"#2A414D","text":"#EFF5F2","muted":"#A8BDC4","accent":"#72DFC1","track":"#29444E","warm":"#EFC48F","dim":"#607D89"},
 "paper":{"bg":"#E7E5DA","outer":"#F1EEE4","panel":"#F9F7EF","panel2":"#E8EDE5","line":"#C7CEC3","text":"#18362F","muted":"#4F6863","accent":"#1D735D","track":"#D4DDD2","warm":"#9D502D","dim":"#748379"}
}
@lru_cache(maxsize=64)
def font(size,bold=False):
    suffix="700Bold" if bold else "400Regular"
    name="Inter_"+suffix+".ttf"
    files=[os.environ.get("LIFEOS_FONT_BOLD" if bold else "LIFEOS_FONT_REGULAR"),"/usr/share/fonts/truetype/artifacts/inter/"+name,
      "C:/Windows/Fonts/segoeuib.ttf" if bold else "C:/Windows/Fonts/segoeui.ttf",
      "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf" if bold else "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"]
    for p in files:
        if p and Path(p).exists():return ImageFont.truetype(p,max(8,size))
    return ImageFont.load_default(size=max(8,size))

def rgb(s):return tuple(int(s[i:i+2],16) for i in (1,3,5))
def gradient(w,h,p):
    # Low-res gradient upscaled; bounded memory, no animation.
    gw,gh=160,90
    a,b=rgb(p["outer"]),rgb(p["bg"])
    im=Image.new("RGB",(gw,gh))
    im.putdata([tuple(round(a[j]*(1-k)+b[j]*k) for j in range(3)) for y in range(gh) for x in range(gw) for k in [max(0,1-math.hypot((x/gw-.74)*.86,(y/gh-.43)*.95))]])
    return im.resize((w,h),Image.Resampling.BILINEAR)

def dur(ms):
    if ms is None:return "—"
    m=ms//60000
    return f"{m//60}h {m%60:02d}m" if m>=60 else f"{m}m"

class Painter:
    def __init__(self,img,geo,p):
        self.img=img;self.d=ImageDraw.Draw(img);self.p=p;self.s=geo["scale"];self.x,self.y=geo["rect"][:2]
    def pt(self,x,y):return (round(self.x+x*self.s),round(self.y+y*self.s))
    def rect(self,x,y,w,h,fill,r=20,outline=None):
        self.d.rounded_rectangle([self.pt(x,y),self.pt(x+w,y+h)],radius=max(1,round(r*self.s)),fill=self.p.get(fill,fill),outline=self.p.get(outline,outline) if outline else None,width=max(1,round(self.s)))
    def line(self,x1,y1,x2,y2,c="line",width=1):
        self.d.line([self.pt(x1,y1),self.pt(x2,y2)],fill=self.p.get(c,c),width=max(1,round(width*self.s)))
    def text(self,x,y,s,size=24,color="text",bold=False,align="left",maxw=None):
        f=font(max(8,round(size*self.s)),bold)
        s=str(s)
        if maxw:
            target=maxw*self.s
            if self.d.textlength(s,font=f)>target:
                while s and self.d.textlength(s+"…",font=f)>target:s=s[:-1]
                s=s+"…"
        self.d.text(self.pt(x,y),s,font=f,fill=self.p.get(color,color),anchor="rt" if align=="right" else "lt")
    def pill(self,x,y,w,h,text,color="accent"):
        self.rect(x,y,w,h,"panel2",r=h/2,outline="line")
        self.text(x+14,y+7,text,16,color,True,maxw=w-24)
    def progress(self,x,y,w,h,a,t):
        self.rect(x,y,w,h,"track",r=h/2)
        if a is not None and t:
            f=min(a/t,1)
            if f>0:self.rect(x,y,max(2,w*f),h,"accent",r=h/2)
    def mark(self,x,y,size=10,color="accent"):
        self.rect(x,y,size,size,color,r=size/2)

def mode_name(v):
    return {"focus":"Focus session","daily":"Daily overview","break":"Break time","review":"Daily review","rest":"Rest day","no_plan":"No plan","offline":"Disconnected","privacy":"Privacy mode"}[v["mode"]]

def score_caption(v):
    sc=v.get("score",{"state":"hidden","text":None})
    return {"hidden":"Score hidden","in_progress":"Final review pending","insufficient_evidence":"Insufficient evidence","no_plan":"No score for unplanned day","rest_day":"Rest day · no score","not_scored":"Not evaluated","complete":"Plan execution / 100","range":"Plan execution range / 100"}.get(sc["state"],"Not evaluated")

def health_text(v,k):
    return {"available":"Available","unavailable":"Unavailable","unknown":"Unknown","paused":"Paused","revoked":"Revoked","syncing":"Syncing"}.get(v["health"].get(k),"Unknown")

def date_label(v):
    if "date" not in v:return ""
    dt=date.fromisoformat(v["date"])
    return dt.strftime("%a, %d %b").upper()

def header(p,v,w,sample=True):
    p.mark(0,9,13)
    p.text(26,0,"LIFEOS",26,"text",True)
    p.text(26,35,mode_name(v).upper(),13,"muted",True)
    if sample:p.pill(w-148,0,148,32,"SAMPLE DATA","warm")
    if "date" in v:p.text(w,42,date_label(v)+" · AS OF "+v.get("as_of_label","—"),16,"muted",True,"right",maxw=w-200)

def render_wide(p,v,sample):
    w,h=1152,874
    header(p,v,w,sample)
    if v["mode"] in ("offline","privacy"):
        p.rect(0,152,w,342,"panel",r=24,outline="line")
        p.text(35,189,"LIFEOS / STATUS",18,"muted",True)
        p.text(35,257,"Personal details hidden" if v["mode"]=="privacy" else "Waiting for LifeOS",46,"text",True,maxw=w-70)
        p.text(35,330,"Open LifeOS from the system tray when you're ready.",24,"muted",maxw=w-70)
        p.text(0,841,"DESKTOP VIEW  /  NO PERSONAL ACTIVITY DATA",15,"muted",True)
        return
    a,t=v["aligned_ms"],v["target_ms"]
    p.rect(0,94,719,310,"panel",outline="line")
    p.text(30,120,"TODAY / STUDY",17,"muted",True)
    p.text(30,167,"Rest day" if v["mode"]=="rest" else dur(a),73,"text",True,maxw=650)
    p.text(32,260,("of "+dur(t)+" goal") if t else "No study-time target",25,"muted")
    p.progress(32,310,655,12,a,t)
    percentage=f"{min(100,round(a/t*100))}% of goal" if a is not None and t else "Goal not set"
    p.text(32,342,percentage,21,"accent",True)
    cov=v["coverage"]
    p.text(687,344,("Evidence "+str(round(cov*100))+"%") if cov is not None else "Evidence unavailable",17,"muted",align="right")
    p.rect(743,94,409,310,"panel2",outline="line")
    p.text(770,120,"PLANNED OUTCOMES",16,"muted",True)
    n,k=v["completed"],v["planned"]
    p.text(770,167,f"{n if n is not None else '—'} / {k if k is not None else '—'}",62,"text",True,maxw=356)
    p.text(770,244,"Completed",20,"muted")
    p.line(770,284,1125,284)
    p.text(770,307,score_caption(v),17,"muted",maxw=354)
    sc=v["score"]
    p.text(770,342,sc["text"] or "—",34,"accent" if sc["text"] is not None else "dim",True,maxw=350)
    p.rect(0,426,719,360,"panel",outline="line")
    p.text(30,454,"YOUR PLAN",19,"text",True)
    p.text(687,456,"MAX 3 TASKS",14,"muted",True,"right")
    tasks=v["tasks"]
    if not tasks:p.text(30,523,"No tasks in this view",24,"muted")
    for i,row in enumerate(tasks):
        y=502+86*i
        done=row["status"]=="done";active=row["status"]=="in_progress"
        p.rect(28,y,663,72,"panel2" if active else "panel",r=13,outline="line")
        p.mark(48,y+27,16,"accent" if done or active else "dim")
        p.text(77,y+13,row["label"],23,"text",True,maxw=550)
        p.text(77,y+42,{"done":"COMPLETED","in_progress":"IN PROGRESS","todo":"NEXT TO DO"}[row["status"]],13,"accent" if done or active else "muted",True)
    p.rect(743,426,409,360,"panel",outline="line")
    p.text(770,454,"ECOSYSTEM / LAST REPORTED",17,"text",True)
    for i,(key,name) in enumerate([("desktop","Desktop tracking"),("browser","Browser context"),("student_tracker","Student Tracker"),("android","ArrestMe / phone")]):
        y=504+48*i
        up=v["health"].get(key)=="available"
        p.mark(771,y+3,12,"accent" if up else "warm")
        p.text(792,y,name,17,"text",maxw=205)
        p.text(1125,y,health_text(v,key),15,"accent" if up else "muted",align="right",maxw=125)
    p.line(770,694,1125,694)
    p.text(770,720,"Phone focus report",15,"muted")
    p.text(1125,720,v["phone"].replace("_"," ").title(),17,"text",True,"right",maxw=190)
    p.text(0,841,"LIFEOS  /  ONE DAY AT A TIME",15,"muted",True)
    p.text(w,841,"Open the tray for controls",16,"muted",align="right")

def render_compact(p,v,sample):
    w=670
    header(p,v,w,sample)
    if v["mode"] in ("offline","privacy"):
        p.rect(0,130,w,340,"panel",outline="line")
        p.text(25,170,mode_name(v),31,"text",True,maxw=w-50)
        p.text(25,235,"Personal details hidden",24,"muted",maxw=w-50)
        return
    p.rect(0,95,w,265,"panel",outline="line")
    p.text(25,120,"TODAY / STUDY",18,"muted",True)
    p.text(25,172,"Rest day" if v["mode"]=="rest" else dur(v["aligned_ms"]),59,"text",True,maxw=w-50)
    p.text(25,241,("of "+dur(v["target_ms"])+" goal") if v["target_ms"] else "No study-time target",23,"muted")
    p.progress(25,286,w-50,12,v["aligned_ms"],v["target_ms"])
    p.text(25,317,("Evidence "+str(round(v["coverage"]*100))+"%") if v["coverage"] is not None else "Evidence unavailable",16,"muted")
    p.rect(0,380,w,112,"panel2",outline="line")
    p.text(25,403,"PLANNED OUTCOMES",15,"muted",True)
    p.text(25,435,f"{v['completed'] if v['completed'] is not None else '—'} / {v['planned'] if v['planned'] is not None else '—'}",36,"text",True)
    p.text(w-25,419,score_caption(v),17,"muted",align="right",maxw=360)
    p.text(w-25,449,v["score"]["text"] or "—",28,"accent",True,"right")
    p.rect(0,512,w,281,"panel",outline="line")
    p.text(25,536,"YOUR PLAN",18,"text",True)
    for i,row in enumerate(v["tasks"]):
        y=580+63*i
        p.mark(27,y+8,13,"accent" if row["status"]!="todo" else "dim")
        p.text(51,y,row["label"],23,"text",True,maxw=w-80)
        p.text(51,y+29,row["status"].replace("_"," ").upper(),13,"muted",True)
    if not v["tasks"]:p.text(25,580,"No tasks in this view",22,"muted")
    p.text(0,824,"Phone last report: "+health_text(v,"android"),17,"muted",True)
    p.text(w,824,"Open tray for controls",17,"muted",align="right")

def render_minimal(p,v,sample):
    w=440
    p.rect(0,0,w,370,"panel",outline="line")
    p.text(22,20,"LIFEOS",20,"text",True)
    if sample:p.text(w-22,24,"SAMPLE DATA",13,"warm",True,"right")
    p.text(22,68,mode_name(v),24,"muted",True,maxw=w-44)
    if v["mode"] in ("offline","privacy"):p.text(22,137,"Personal details hidden",25,"text",True,maxw=w-44);return
    p.text(22,120,dur(v["aligned_ms"]),44,"text",True,maxw=w-44)
    p.text(22,182,("of "+dur(v["target_ms"])+" goal") if v["target_ms"] else "No time target",19,"muted")
    p.progress(22,228,w-44,10,v["aligned_ms"],v["target_ms"])
    p.text(22,266,("Evidence "+str(round(v["coverage"]*100))+"%") if v["coverage"] is not None else "Evidence unavailable",18,"muted")
    p.text(22,314,"Controls in tray",17,"muted")

def render(view,monitor,theme="midnight",sample=True):
    monitor.validate();geo=monitor.layout();p=PALETTES[theme]
    im=gradient(monitor.width,monitor.height,p)
    painter=Painter(im,geo,p)
    {"wide":render_wide,"compact":render_compact,"minimal":render_minimal}[geo["kind"]](painter,view,sample)
    return im

def atomic_png(im,path):
    """Stage a new picture in its destination directory; no OS wallpaper call."""
    path=Path(path);path.parent.mkdir(parents=True,exist_ok=True)
    fd,name=tempfile.mkstemp(prefix=".render-",suffix=".png",dir=path.parent)
    try:
        with os.fdopen(fd,"wb") as f:
            im.save(f,format="PNG",compress_level=5);f.flush();os.fsync(f.fileno())
        os.replace(name,path)
    finally:
        if os.path.exists(name):os.unlink(name)
    return path

def demo_snapshot():
    return {"schema_version":1,"engine_epoch":"demo-core","snapshot_seq":9,"as_of_ms":1796889600000,
      "local_date":"2026-12-10","zone":"Africa/Cairo","plan_revision":3,"plan_status":"in_progress",
      "active_goal":{"id":"private-id","label":"Private raw title not displayed"},
      "study":{"aligned_ms":6120000,"target_ms":10800000,"coverage":.92},
      "outcomes":{"completed":2,"planned":5},"score":{"status":"in_progress","value":None},
      "focus":{"state":"active","phone_actual":"applied","phone_confirmed_fresh":False},
      "health":{"desktop":"available","browser":"available","student_tracker":"available","android":"unavailable"},
      "privacy":{"paused":False,"projection":"wallpaper-redacted"},
      "wallpaper_tasks":[{"public_alias":"Lecture 04","alias_approved":True,"status":"in_progress"},
       {"public_alias":"Practice questions","alias_approved":True,"status":"todo"},
       {"public_alias":"Review notes","alias_approved":True,"status":"todo"}]}

def main():
    ap=argparse.ArgumentParser(description="Render sample LifeOS wallpaper PNG. Does not change OS wallpaper.")
    ap.add_argument("--width",type=int,default=1920);ap.add_argument("--height",type=int,default=1080)
    ap.add_argument("--theme",choices=PALETTES,default="midnight");ap.add_argument("--mode",choices=["daily","focus","break","review","privacy","offline","rest"],default="focus")
    ap.add_argument("--output",default="wallpaper.png");args=ap.parse_args()
    s=demo_snapshot()
    if args.mode=="privacy":s["privacy"]["paused"]=True
    if args.mode=="review":
        s["plan_status"]="range";s["focus"]["state"]="ended";s["study"]={"aligned_ms":10200000,"target_ms":10800000,"coverage":.98};s["outcomes"]={"completed":4,"planned":5};s["score"]={"status":"range","lower":87.2,"upper":88.2};s["wallpaper_tasks"][0]["status"]="done";s["wallpaper_tasks"][1]["status"]="done"
    if args.mode=="rest":s["plan_status"]="rest_day";s["focus"]["state"]="idle";s["score"]={"status":"rest_day","value":None};s["wallpaper_tasks"]=[];s["outcomes"]={"completed":None,"planned":None};s["study"]={"aligned_ms":None,"target_ms":None,"coverage":None}
    if args.mode=="daily":s["focus"]["state"]="idle"
    if args.mode=="break":s["focus"]["state"]="break"
    v={"mode":"offline","reason":"Waiting for LifeOS"} if args.mode=="offline" else project(s,allow_aliases=True,show_score=True)
    m=Monitor(args.width,args.height,(0,0,args.width,args.height-max(24,round(args.height*.05))))
    atomic_png(render(v,m,args.theme),args.output)
    print(args.output,m.layout()["kind"],Image.open(args.output).size)
if __name__=="__main__":main()
