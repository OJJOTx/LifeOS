"""Phase 8 reference: durable phone outbox, Phase 4 ordered ingest, privacy fence,
freshness model. Authenticated peer is passed in by caller; no production network.
All records and clock inputs are synthetic."""
from pathlib import Path
import sqlite3, json, hashlib, uuid, secrets, math

MAX_FRAME=256*1024
MAX_BATCH=512
MAX_FUTURE_MS=120_000
MAX_HISTORY_MS=7*24*3600*1000
MAX_LEASE_MS=120_000
MAX_POLL_MS=15_000
SCHEMA=Path(__file__).with_name("phase4_schema_fixture.sql")
class Rejected(ValueError): pass

def canonical(obj):
    return json.dumps(obj, sort_keys=True, separators=(",",":"), ensure_ascii=False, allow_nan=False).encode()
def digest(obj): return hashlib.sha256(canonical(obj)).hexdigest()
def uid(): return str(uuid.uuid4())
def valid_uid(v):
    try: return type(v) is str and str(uuid.UUID(v))==v
    except (ValueError,TypeError,AttributeError): return False
def integer(v,low=0,high=2**53-1): return type(v) is int and low<=v<=high
def require(condition,detail):
    if not condition: raise Rejected(detail)

def connect(path):
    c=sqlite3.connect(path)
    c.row_factory=sqlite3.Row
    c.execute("PRAGMA foreign_keys=ON")
    c.execute("PRAGMA synchronous=FULL")
    if path!=":memory:": c.execute("PRAGMA journal_mode=WAL")
    return c

class Core:
    def __init__(self,path=":memory:"):
        self.db=connect(path)
        if not self.db.execute("SELECT 1 FROM sqlite_master WHERE name='devices'").fetchone():
            self.db.executescript(SCHEMA.read_text())
        self.db.executescript("""
        CREATE TABLE IF NOT EXISTS sync_grants(
           peer_id TEXT PRIMARY KEY REFERENCES devices(device_id),
           epoch TEXT NOT NULL, revision INTEGER NOT NULL, active INTEGER NOT NULL,
           usage_allowed INTEGER NOT NULL, stream_id INTEGER NOT NULL REFERENCES streams(stream_id),
           cursor INTEGER NOT NULL DEFAULT 0
        ) STRICT;
        CREATE TABLE IF NOT EXISTS sync_receipts(
           peer_id TEXT NOT NULL, epoch TEXT NOT NULL, seq INTEGER NOT NULL,
           op_id TEXT NOT NULL UNIQUE, digest TEXT NOT NULL, result TEXT NOT NULL,
           PRIMARY KEY(peer_id,epoch,seq)
        ) STRICT;
        """)
    def enroll(self,peer,now,allow_usage=True):
        require(valid_uid(peer),"invalid device")
        with self.db:
            old=self.db.execute("SELECT * FROM sync_grants WHERE peer_id=?",(peer,)).fetchone()
            require(not old or not old["active"],"already enrolled")
            epoch=uid()
            rev=old["revision"]+1 if old else 1
            self.db.execute("INSERT OR IGNORE INTO devices VALUES(?,'android','Synthetic phone',?,1)",(peer,now))
            cur=self.db.execute("INSERT INTO streams(device_id,stream_key,kind) VALUES(?,?,'android_app')",(peer,"android:"+epoch))
            self.db.execute("INSERT OR REPLACE INTO sync_grants VALUES(?,?,?,?,?,?,0)",(peer,epoch,rev,1,int(allow_usage),cur.lastrowid))
            return epoch,rev
    def grant(self,peer):
        row=self.db.execute("SELECT * FROM sync_grants WHERE peer_id=?",(peer,)).fetchone()
        require(row is not None and row["active"] and row["usage_allowed"],"not authorized")
        return row
    def revoke(self,peer,purge=False):
        with self.db:
            g=self.db.execute("SELECT * FROM sync_grants WHERE peer_id=?",(peer,)).fetchone()
            require(g is not None,"unknown peer")
            # Disallow all older queued operations even after later enrollment.
            self.db.execute("UPDATE sync_grants SET active=0,revision=revision+1 WHERE peer_id=?",(peer,))
            self.db.execute("""UPDATE generations SET closed_offset_ms=covered_until_offset_ms,close_reason='retired'
              WHERE closed_offset_ms IS NULL AND stream_id IN (SELECT stream_id FROM streams WHERE device_id=?)""",(peer,))
            if purge:
                for tab in ("intervals","event_markers"):
                    self.db.execute("DELETE FROM "+tab+" WHERE stream_id IN (SELECT stream_id FROM streams WHERE device_id=?)",(peer,))
    def ingest(self,authenticated_peer,op,now):
        g=self.grant(authenticated_peer)
        require(type(op) is dict and set(op)=={"version","peer","epoch","revision","seq","op_id","kind","body"},"bad envelope")
        require(type(op["version"]) is int and op["version"]==1,"unsupported version")
        require(op["peer"]==authenticated_peer and op["epoch"]==g["epoch"] and op["revision"]==g["revision"],"peer/epoch/grant mismatch")
        require(integer(op["revision"],1) and integer(op["seq"],1) and valid_uid(op["op_id"]) and type(op["body"]) is dict,"bad identity")
        require(len(canonical(op))<=MAX_FRAME,"frame too large")
        d=digest(op)
        with self.db:
            old=self.db.execute("SELECT * FROM sync_receipts WHERE peer_id=? AND epoch=? AND seq=?",(authenticated_peer,g["epoch"],op["seq"])).fetchone()
            if old:
                require(old["op_id"]==op["op_id"] and old["digest"]==d,"receipt conflict")
                return json.loads(old["result"])
            require(op["seq"]==g["cursor"]+1,"expected sequence:"+str(g["cursor"]+1))
            require(not self.db.execute("SELECT 1 FROM sync_receipts WHERE op_id=?",(op["op_id"],)).fetchone(),"op id reused")
            answer=self._mutate(g,op["kind"],op["body"],now)
            ack={"peer":authenticated_peer,"epoch":g["epoch"],"revision":g["revision"],"seq":op["seq"],"op_id":op["op_id"],"digest":d,"result":answer,"origin":"backfill"}
            self.db.execute("INSERT INTO sync_receipts VALUES(?,?,?,?,?,?)",(authenticated_peer,g["epoch"],op["seq"],op["op_id"],d,canonical(ack).decode()))
            self.db.execute("UPDATE sync_grants SET cursor=? WHERE peer_id=?",(op["seq"],authenticated_peer))
            return ack
    def _mutate(self,grant,kind,b,now):
        stream=grant["stream_id"]
        gid=b.get("generation_id")
        require(valid_uid(gid),"generation id")
        if kind=="open":
            require(set(b)=={"generation_id","anchor_utc_ms","clock_basis","boot_key","session_key"},"bad open")
            require(integer(b["anchor_utc_ms"],max(0,now-MAX_HISTORY_MS),now+MAX_FUTURE_MS),"anchor outside import window")
            require(b["clock_basis"] in ("monotonic","reported_utc"),"clock basis")
            require(all(type(b[k]) is str and 0<len(b[k])<=128 for k in ["boot_key","session_key"]),"bad generation metadata")
            self.db.execute("INSERT INTO generations(generation_id,stream_id,boot_key,session_key,clock_basis,anchor_utc_ms) VALUES(?,?,?,?,?,?)",
                (gid,stream,b["boot_key"],b["session_key"],b["clock_basis"],b["anchor_utc_ms"]))
            return "opened"
        r=self.db.execute("SELECT * FROM generations WHERE generation_id=? AND stream_id=?",(gid,stream)).fetchone()
        require(r is not None and r["closed_offset_ms"] is None,"foreign/closed generation")
        if kind=="close":
            require(set(b)=={"generation_id","reason","final_offset_ms"} and b["reason"] in ("normal","restart","gap","privacy","clock_jump","lock","suspend","pause","disconnect"),"bad close")
            require(integer(b["final_offset_ms"]) and b["final_offset_ms"]==r["covered_until_offset_ms"],"unknown tail must be explicit")
            self.db.execute("UPDATE generations SET closed_offset_ms=?,close_reason=? WHERE generation_id=?",(b["final_offset_ms"],b["reason"],gid))
            return "closed"
        require(kind=="batch" and set(b)=={"generation_id","sequence","batch_id","spans"},"bad batch")
        require(valid_uid(b["batch_id"]) and integer(b["sequence"],1) and b["sequence"]==r["last_sequence"]+1,"batch identity/sequence")
        require(type(b["spans"]) is list and 1<=len(b["spans"])<=MAX_BATCH,"batch length")
        end=r["covered_until_offset_ms"]
        for f in b["spans"]:
            require(type(f) is dict and set(f)=={"start","end","coverage","subject","reason"},"bad span")
            a,z=f["start"],f["end"]
            require(integer(a) and integer(z) and a==end and a<z and r["anchor_utc_ms"]+z<=now+MAX_FUTURE_MS,"span gap/range/future")
            cov,subject,reason=f["coverage"],f["subject"],f["reason"]
            if cov=="observed":
                require(type(subject) is str and subject.startswith("pkg:") and 4<len(subject)<=256 and all(c.isascii() and (c.isalnum() or c in "._:") for c in subject) and reason is None,"bad observed subject")
                state="foreground"
            else:
                require(cov in ("unknown","unavailable","redacted") and subject is None and reason in ("missing","permission","privacy","clock","retention","ambiguous","offline_loss"),"gap data not allowed")
                state=None
            self.db.execute("""INSERT INTO intervals(stream_id,generation_id,start_offset_ms,end_offset_ms,start_utc_ms,end_utc_ms,coverage,state_key,subject_key,reason)
               VALUES(?,?,?,?,?,?,?,?,?,?)""",(stream,gid,a,z,r["anchor_utc_ms"]+a,r["anchor_utc_ms"]+z,cov,state,subject,reason))
            end=z
        self.db.execute("INSERT INTO ingest_receipts VALUES(?,?,?,?,?)",(gid,b["sequence"],b["batch_id"],bytes.fromhex(digest(b)),now))
        return "committed"
    def coverage(self,peer):
        return list(self.db.execute("""SELECT i.* FROM intervals i JOIN streams s ON i.stream_id=s.stream_id WHERE s.device_id=? ORDER BY i.start_utc_ms""",(peer,)))

class Spool:
    """Exactly one writer per device+enrollment. No destructive pruning on send."""
    def __init__(self,peer,epoch,revision,path=":memory:",max_ops=2000,max_bytes=32*1024*1024):
        self.db=connect(path); self.max_ops=max_ops; self.max_bytes=max_bytes
        self.db.executescript("""
        CREATE TABLE IF NOT EXISTS local_state(id INTEGER PRIMARY KEY CHECK(id=1),peer TEXT,epoch TEXT,revision INTEGER,next_seq INTEGER,acked INTEGER);
        CREATE TABLE IF NOT EXISTS queue(seq INTEGER PRIMARY KEY,op_id TEXT UNIQUE,digest TEXT,body BLOB);
        """)
        with self.db:
            self.db.execute("INSERT OR IGNORE INTO local_state VALUES(1,?,?,?,1,0)",(peer,epoch,revision))
            s=self.state()
            require((s["peer"],s["epoch"],s["revision"])==(peer,epoch,revision),"spool identity mismatch; use new enrolled spool")
    def state(self): return self.db.execute("SELECT * FROM local_state").fetchone()
    def add(self,kind,body):
        with self.db:
            s=self.state()
            op={"version":1,"peer":s["peer"],"epoch":s["epoch"],"revision":s["revision"],"seq":s["next_seq"],"op_id":uid(),"kind":kind,"body":body}
            raw=canonical(op)
            n,size=self.db.execute("SELECT COUNT(*),COALESCE(SUM(length(body)),0) FROM queue").fetchone()
            require(len(raw)<=MAX_FRAME and n<self.max_ops and size+len(raw)<=self.max_bytes,"spool full: retain old data, stop and record explicit gap when capacity returns")
            self.db.execute("INSERT INTO queue VALUES(?,?,?,?)",(op["seq"],op["op_id"],digest(op),raw))
            self.db.execute("UPDATE local_state SET next_seq=next_seq+1")
            return op
    def head(self):
        r=self.db.execute("SELECT body FROM queue ORDER BY seq LIMIT 1").fetchone()
        return json.loads(r[0]) if r else None
    def ack(self,receipt):
        # Caller MUST obtain response from mutually authenticated Core.
        with self.db:
            s=self.state()
            require((receipt.get("peer"),receipt.get("epoch"),receipt.get("revision"))==(s["peer"],s["epoch"],s["revision"]),"ack wrong peer/epoch/revision")
            seq=receipt.get("seq")
            require(integer(seq,1),"bad ack sequence")
            if seq<=s["acked"]: return False
            row=self.db.execute("SELECT * FROM queue ORDER BY seq LIMIT 1").fetchone()
            require(row is not None and row["seq"]==seq==s["acked"]+1 and receipt.get("op_id")==row["op_id"] and receipt.get("digest")==row["digest"] and receipt.get("result") in ("opened","committed","closed"),"ack mismatch")
            self.db.execute("DELETE FROM queue WHERE seq=?",(seq,))
            self.db.execute("UPDATE local_state SET acked=?",(seq,))
            return True
    def count(self): return self.db.execute("SELECT COUNT(*) FROM queue").fetchone()[0]

def clock_quality(c1,s2,s3,c4,max_delay=2000):
    """NTP-style indicative sample; not a bound under arbitrary clock changes."""
    if not all(integer(x) for x in (c1,s2,s3,c4)) or c4<c1 or s3<s2:
        return None
    delay=(c4-c1)-(s3-s2)
    if delay<0 or delay>max_delay: return None
    return {"offset_ms":((s2-c1)+(s3-c4))/2,"round_trip_ms":delay,"network_uncertainty_ms":delay/2}

class LeaseGate:
    """Phone-side freshness/ownership model. All timestamps local monotonic ms.
    Caller authenticates Core and binds response to live poll. No OS enforcement."""
    def __init__(self,peer,epoch,revision):
        self.peer=peer;self.epoch=epoch;self.grant=revision
        self.enabled=True;self.armed=True;self.lease=None;self.polls={};self.closed=set();self.highest_revision=0;self.receipts={}
    def poll(self,mono):
        require(self.enabled and integer(mono),"not enabled")
        self.polls={n:t for n,t in self.polls.items() if mono>=t and mono-t<=MAX_POLL_MS}
        require(len(self.polls)<8,"too many polls")
        nonce=secrets.token_hex(16);self.polls[nonce]=mono
        return nonce
    def active(self,mono):
        if self.lease and mono>=self.lease["until"]:
            self.closed.add(self.lease["session"]); self.lease=None
        return self.lease is not None
    def stop(self):
        self.armed=False
        if self.lease: self.closed.add(self.lease["session"])
        self.lease=None;self.polls.clear()
    def arm(self):
        require(self.enabled,"revoked")
        self.armed=True
    def reboot(self):
        self.stop()  # production persists closed session and refuses old session/epoch.
    def revoke(self):
        self.enabled=False;self.stop()
    def apply(self,cmd,mono):
        self.active(mono)
        require(self.enabled and (cmd.get("peer"),cmd.get("epoch"),cmd.get("grant"))==(self.peer,self.epoch,self.grant),"wrong device/grant")
        require(valid_uid(cmd.get("id")) and valid_uid(cmd.get("session")) and integer(cmd.get("revision"),1) and cmd.get("action") in ("apply","release"),"bad command")
        # One-use nonce, bound to this request and local monotonic clock.
        sent=self.polls.pop(cmd.get("nonce"),None)
        require(sent is not None and integer(mono) and 0<=mono-sent<=MAX_POLL_MS,"stale/unknown poll")
        d=digest({k:v for k,v in cmd.items() if k not in ("nonce","remaining_ms")})
        if cmd["id"] in self.receipts:
            require(self.receipts[cmd["id"]][0]==d,"command conflict")
            return self.receipts[cmd["id"]][1]
        sess=cmd["session"];rev=cmd["revision"]
        if cmd["action"]=="release":
            self.closed.add(sess)
            if self.lease and self.lease["session"]==sess:self.lease=None
            self.highest_revision=max(self.highest_revision,rev)
            result="released"
        elif not self.armed or sess in self.closed or rev<self.highest_revision:
            result="stale"
        elif self.lease and self.lease["session"]!=sess:
            result="conflict"
        else:
            require(integer(cmd.get("remaining_ms"),1,MAX_LEASE_MS),"bad TTL")
            usable=cmd["remaining_ms"]-(mono-sent)
            if usable<=0: result="expired"
            else:
                self.lease={"session":sess,"revision":rev,"until":mono+usable}
                self.highest_revision=rev
                result="applied"
        self.receipts[cmd["id"]]=(d,result)
        return result

class PairingGate:
    """Demonstrate one-use invitation lifecycle ONLY. Caller must establish
    pinned server TLS, validate/verify CSR proof, and get actual local approvals.
    Does not issue certs or verify CSR contents."""
    SCOPES={"usage:write","snapshot:read","focus:receive","focus:status"}
    def __init__(self,path=":memory:"):
        self.db=connect(path)
        self.db.execute("""CREATE TABLE IF NOT EXISTS invites(
          id TEXT PRIMARY KEY,secret_digest TEXT,expires INTEGER,attempts INTEGER,
          state TEXT,csr_fingerprint TEXT,scopes TEXT)""")
    def create(self,now):
        token=secrets.token_hex(32);inv=uid()
        with self.db:
            self.db.execute("INSERT INTO invites VALUES(?,?,?,0,'open',NULL,NULL)",(inv,hashlib.sha256(token.encode()).hexdigest(),now+120000))
        return inv,token
    def claim(self,inv,token,csr_fp,scopes,now):
        with self.db:
            row=self.db.execute("SELECT * FROM invites WHERE id=?",(inv,)).fetchone()
            if not row or row["state"]!="open" or now>=row["expires"] or row["attempts"]>=5:return False
            good=type(token) is str and len(token)==64 and secrets.compare_digest(hashlib.sha256(token.encode()).hexdigest(),row["secret_digest"])
            good=good and type(csr_fp) is str and len(csr_fp)==64 and all(c in "0123456789abcdef" for c in csr_fp)
            good=good and isinstance(scopes,list) and all(type(x) is str and x in self.SCOPES for x in scopes) and bool(scopes)
            if not good:
                self.db.execute("UPDATE invites SET attempts=attempts+1 WHERE id=?",(inv,))
                return False
            self.db.execute("UPDATE invites SET state='pending',secret_digest=NULL,csr_fingerprint=?,scopes=? WHERE id=?",(csr_fp,canonical(sorted(set(scopes))).decode(),inv))
            return True
    def approve(self,inv,csr_fp,selected,now):
        with self.db:
            row=self.db.execute("SELECT * FROM invites WHERE id=?",(inv,)).fetchone()
            require(row and row["state"]=="pending" and now<row["expires"] and row["csr_fingerprint"]==csr_fp,"expired or unconfirmed")
            require(isinstance(selected,list) and bool(selected) and set(selected)<=set(json.loads(row["scopes"])),"scope escalation")
            self.db.execute("UPDATE invites SET state='consumed' WHERE id=?",(inv,))
            return sorted(set(selected))
    def cancel(self,inv):
        with self.db:
            self.db.execute("UPDATE invites SET state='cancelled',secret_digest=NULL WHERE id=? AND state!='consumed'",(inv,))
