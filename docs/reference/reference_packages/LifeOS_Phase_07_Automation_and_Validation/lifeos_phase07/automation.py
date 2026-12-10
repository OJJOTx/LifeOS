"""LifeOS Phase 7 reference model: synthetic event/outbox/lease logic.
Not an IPC server, Android controller, or production DB migration.
All time values are injected seconds on a deterministic test clock.
"""
import hashlib
import json
import sqlite3

SOURCE_TYPES = {
    "student": {"lecture.playing", "lecture.paused", "lecture.ended"},
    "context": {"context.off_plan", "context.cleared"},
    "user": {"focus.start", "focus.stop", "automation.revoke"},
}
ACTIONS = {"focus.apply", "focus.release", "notification.show"}
TTL = 120
MAX_EVENT_AGE = 30
COOLDOWN = 600
MAX_TRIES = 3


def canonical(x):
    return json.dumps(x, sort_keys=True, separators=(",", ":"), allow_nan=False)


def ident(*parts):
    return hashlib.sha256(canonical(parts).encode()).hexdigest()


class Rejected(ValueError):
    pass


class Engine:
    def __init__(self, path=":memory:"):
        self.db = sqlite3.connect(path)
        self.db.row_factory = sqlite3.Row
        self.db.executescript("""
        CREATE TABLE IF NOT EXISTS state (
            id INTEGER PRIMARY KEY CHECK(id=1),
            consent INTEGER NOT NULL, policy_generation INTEGER NOT NULL,
            focus_session TEXT, focus_revision INTEGER NOT NULL,
            last_notice INTEGER, notice_count INTEGER NOT NULL,
            halted INTEGER NOT NULL, lecture_id TEXT, focus_until INTEGER
        );
        INSERT OR IGNORE INTO state VALUES(1,0,0,NULL,0,NULL,0,0,NULL,NULL);
        CREATE TABLE IF NOT EXISTS event_receipts (
            seq INTEGER PRIMARY KEY, event_id TEXT UNIQUE NOT NULL,
            digest TEXT NOT NULL, result TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS closed_sessions (
            id TEXT PRIMARY KEY
        );
        CREATE TABLE IF NOT EXISTS outbox (
            id TEXT PRIMARY KEY, event_id TEXT NOT NULL,
            action TEXT NOT NULL, session_id TEXT NOT NULL,
            revision INTEGER NOT NULL, generation INTEGER NOT NULL,
            expires INTEGER NOT NULL, status TEXT NOT NULL,
            attempts INTEGER NOT NULL DEFAULT 0,
            next_attempt INTEGER NOT NULL
        );
        """)

    def state(self):
        return dict(self.db.execute("SELECT * FROM state WHERE id=1").fetchone())

    def consent(self):
        # Explicit settings action; does not restart old sessions.
        with self.db:
            self.db.execute("UPDATE state SET consent=1,halted=0,policy_generation=policy_generation+1 WHERE id=1 AND consent=0")

    def _update(self, **fields):
        self.db.execute("UPDATE state SET " + ",".join(k+"=?" for k in fields) + " WHERE id=1", tuple(fields.values()))

    def _enqueue(self, ev, action, session, now, lifetime=TTL):
        s = self.state()
        if action != "focus.release":
            lifetime = min(lifetime, s["focus_until"]-now)
        key = ident("policy-v1", s["policy_generation"], ev, action, "owned-phone", session, s["focus_revision"])
        self.db.execute(
            "INSERT OR IGNORE INTO outbox VALUES(?,?,?,?,?,?,?,'pending',0,?)",
            (key, ev, action, session, s["focus_revision"], s["policy_generation"], now+lifetime, now))
        return key

    def _close(self, ev, session, now):
        s = self.state()
        if not session or s["focus_session"] != session:
            return False
        self.db.execute("INSERT OR IGNORE INTO closed_sessions VALUES(?)", (session,))
        self._update(focus_session=None, focus_revision=s["focus_revision"]+1, lecture_id=None, focus_until=None)
        self.db.execute("UPDATE outbox SET status='cancelled' WHERE session_id=? AND action!='focus.release' AND status IN ('pending','inflight')", (session,))
        self._enqueue(ev, "focus.release", session, now, TTL)
        return True

    def ingest(self, peer, event, now):
        # In production peer is supplied by verified transport, never by payload.
        required = {"id", "type", "source", "time", "origin", "data"}
        if set(event) != required or event["type"] not in SOURCE_TYPES.get(peer, set()) or event["source"] != peer:
            raise Rejected("schema or source scope")
        if event["origin"] not in {"live", "replay", "backfill", "reclass"}:
            raise Rejected("invalid origin")
        if type(event["time"]) is not int or event["time"] > now+2:
            raise Rejected("bad clock")
        if not isinstance(event["id"], str) or not event["id"] or not isinstance(event["data"], dict):
            raise Rejected("bad envelope")
        digest = ident(event)
        self.tick(now)
        with self.db:
            old = self.db.execute("SELECT digest,result FROM event_receipts WHERE event_id=?", (event["id"],)).fetchone()
            if old:
                if old["digest"] != digest:
                    raise Rejected("event id conflict")
                return old["result"]
            result = self._evaluate(event, now)
            self.db.execute("INSERT INTO event_receipts(event_id,digest,result) VALUES(?,?,?)", (event["id"], digest, result))
            return result

    def _evaluate(self, ev, now):
        if ev["origin"] != "live" or (now-ev["time"] > MAX_EVENT_AGE and ev["type"] not in {"focus.stop","automation.revoke"}):
            return "historical"
        t, data, eid = ev["type"], ev["data"], ev["id"]
        s = self.state()
        session = data.get("session")
        if t == "automation.revoke":
            self._update(consent=0, halted=1, policy_generation=s["policy_generation"]+1)
            self._close(eid, s["focus_session"], now)
            return "revoked"
        if t == "focus.stop":
            return "stopped" if self._close(eid, session, now) else "no matching session"
        if not s["consent"] or s["halted"]:
            return "disabled"
        if t == "focus.start":
            if not isinstance(session, str) or not session:
                raise Rejected("session required")
            if s["focus_session"] == session:
                return "already active"
            if s["focus_session"]:
                return "busy"
            if self.db.execute("SELECT 1 FROM closed_sessions WHERE id=?", (session,)).fetchone():
                return "closed session"
            duration = data.get("duration", 1500)
            lecture = data.get("lecture_id")
            if type(duration) is not int or not 1 <= duration <= 14400 or (lecture is not None and not isinstance(lecture,str)):
                raise Rejected("invalid duration/lecture")
            self._update(focus_session=session, focus_revision=s["focus_revision"]+1, last_notice=None, notice_count=0, lecture_id=lecture, focus_until=now+duration)
            self._enqueue(eid, "focus.apply", session, now)
            return "started"
        if t == "lecture.ended" and data.get("verified") is True and s["lecture_id"] is not None and data.get("lecture_id")==s["lecture_id"]:
            return "stopped" if self._close(eid, session, now) else "no matching session"
        if t == "context.cleared" and session == s["focus_session"] and session:
            self.db.execute("UPDATE outbox SET status='cancelled' WHERE session_id=? AND action='notification.show' AND status IN ('pending','inflight')",(session,))
            return "context cleared"
        if t == "context.off_plan":
            if not session or session != s["focus_session"]:
                return "no matching session"
            if data.get("confidence") != "high" or data.get("private") is not False or data.get("conflict") is not False or data.get("quiet") is not False:
                self.db.execute("UPDATE outbox SET status='cancelled' WHERE session_id=? AND action='notification.show' AND status IN ('pending','inflight')",(session,))
                return "insufficient evidence or quiet"
            age = data.get("sustained_seconds")
            if type(age) is not int or age < 30:
                return "not sustained"
            if s["notice_count"] >= 3 or (s["last_notice"] is not None and now-s["last_notice"] < COOLDOWN):
                return "cooldown or cap"
            self._update(last_notice=now, notice_count=s["notice_count"]+1)
            self._enqueue(eid, "notification.show", session, now, 30)
            return "notified"
        # Playing and paused are observations, not authority to change restrictions.
        return "observed"

    def tick(self, now):
        with self.db:
            s=self.state()
            if s["focus_until"] is not None and now >= s["focus_until"]:
                self._close("deadline:"+s["focus_session"],s["focus_session"],now)

    def renew(self, now, nonce):
        # Intended for an authenticated live-session scheduler, not an external IPC call.
        self.tick(now)
        with self.db:
            s = self.state()
            if not s["consent"] or not s["focus_session"] or s["halted"]:
                return None
            # One outstanding apply per session; retries reuse its ID.
            old = self.db.execute("SELECT id FROM outbox WHERE session_id=? AND action='focus.apply' AND status IN ('pending','inflight')", (s["focus_session"],)).fetchone()
            if old:
                return old["id"]
            return self._enqueue("renew:"+nonce, "focus.apply", s["focus_session"], now)

    def pending(self, now):
        """Dispatch revalidation. An inflight command is redeliverable after timeout."""
        self.tick(now)
        with self.db:
            rows = list(self.db.execute("SELECT * FROM outbox WHERE status IN ('pending','inflight') ORDER BY CASE action WHEN 'focus.release' THEN 0 ELSE 1 END,rowid"))
            for r in rows:
                s = self.state()
                if now >= r["expires"]:
                    self._status(r["id"], "expired")
                    continue
                if r["action"] != "focus.release" and (not s["consent"] or s["halted"] or r["generation"] != s["policy_generation"] or r["session_id"] != s["focus_session"] or r["revision"] != s["focus_revision"]):
                    self._status(r["id"], "cancelled")
                    continue
                if r["attempts"] >= MAX_TRIES:
                    if now >= r["next_attempt"]:
                        self._status(r["id"], "uncertain")
                    continue
                if now < r["next_attempt"]:
                    continue
                self.db.execute("UPDATE outbox SET status='inflight',attempts=attempts+1,next_attempt=? WHERE id=?", (now+min(2**(r["attempts"]+1),30),r["id"]))
                cmd = dict(r)
                # Never extend expiry through retries; actual receiver clamps duration too.
                cmd["lease_seconds"] = min(TTL,r["expires"]-now)
                return cmd
        return None

    def _status(self, key, value):
        self.db.execute("UPDATE outbox SET status=? WHERE id=?", (value,key))

    def ack(self, key, result, now):
        # In production bind acknowledgment to authenticated target, command, revision.
        if result not in {"applied", "released", "shown", "rejected", "expired", "stale", "manual_stop"}:
            raise Rejected("invalid receipt")
        with self.db:
            old = self.db.execute("SELECT * FROM outbox WHERE id=?", (key,)).fetchone()
            if not old:
                raise Rejected("unknown command")
            if old["status"] in {"pending","inflight","uncertain"}:
                self._status(key, "ack:"+result)
                if old["action"] == "focus.apply" and result in {"manual_stop","stale","rejected"}:
                    self._close("receiver:"+key,old["session_id"],now)

    def rows(self):
        return [dict(r) for r in self.db.execute("SELECT * FROM outbox ORDER BY rowid")]


class Receiver:
    """Separate durable simulated phone. Only LifeOS-owned lease is modeled."""
    def __init__(self, path=":memory:"):
        self.db = sqlite3.connect(path)
        self.db.row_factory = sqlite3.Row
        self.db.executescript("""
        CREATE TABLE IF NOT EXISTS receiver (
            id INTEGER PRIMARY KEY CHECK(id=1),
            highest_revision INTEGER NOT NULL, session_id TEXT,
            lease_until INTEGER, notices INTEGER NOT NULL, applies INTEGER NOT NULL
        );
        INSERT OR IGNORE INTO receiver VALUES(1,0,NULL,NULL,0,0);
        CREATE TABLE IF NOT EXISTS receipts(id TEXT PRIMARY KEY,digest TEXT,result TEXT);
        CREATE TABLE IF NOT EXISTS stops(session_id TEXT PRIMARY KEY);
        """)

    def state(self):
        return dict(self.db.execute("SELECT * FROM receiver WHERE id=1").fetchone())

    def _stop(self, session):
        if session:
            self.db.execute("INSERT OR IGNORE INTO stops VALUES(?)", (session,))
            self.db.execute("UPDATE receiver SET session_id=NULL,lease_until=NULL WHERE id=1 AND session_id=?", (session,))

    def tick(self, now):
        with self.db:
            s=self.state()
            if s["lease_until"] is not None and now >= s["lease_until"]:
                self._stop(s["session_id"])

    def manual_stop(self):
        with self.db:
            self._stop(self.state()["session_id"])

    def apply(self, cmd, now):
        self.tick(now)
        # Bind immutable command semantics. Remaining TTL and attempt metadata may vary.
        digest = ident(*(cmd[k] for k in ("id","action","session_id","revision","generation","expires")))
        with self.db:
            old = self.db.execute("SELECT * FROM receipts WHERE id=?", (cmd["id"],)).fetchone()
            if old:
                if old["digest"] != digest:
                    raise Rejected("command id conflict")
                return old["result"]
            result = self._apply(cmd, now)
            self.db.execute("INSERT INTO receipts VALUES(?,?,?)", (cmd["id"],digest,result))
            return result

    def _apply(self, cmd, now):
        a, session, rev = cmd["action"], cmd["session_id"], cmd["revision"]
        if a not in ACTIONS:
            return "rejected"
        if now >= cmd["expires"]:
            return "expired"
        s = self.state()
        # Release never stops any other session. A release tombstone prevents reorder.
        if a == "focus.release":
            self._stop(session)
            self.db.execute("UPDATE receiver SET highest_revision=MAX(highest_revision,?) WHERE id=1",(rev,))
            return "released"
        if self.db.execute("SELECT 1 FROM stops WHERE session_id=?", (session,)).fetchone():
            return "manual_stop"
        if rev < s["highest_revision"]:
            return "stale"
        if a == "notification.show":
            self.db.execute("UPDATE receiver SET notices=notices+1 WHERE id=1")
            return "shown"
        if s["session_id"] and s["session_id"] != session:
            return "rejected"
        duration = min(TTL,cmd["lease_seconds"],cmd["expires"]-now)
        if duration <= 0:
            return "expired"
        self.db.execute("UPDATE receiver SET highest_revision=?,session_id=?,lease_until=?,applies=applies+1 WHERE id=1",(rev,session,now+duration))
        return "applied"

class SnapshotRing:
    """In-memory stand-in for watch/latest + bounded broadcast; not Tokio itself."""
    def __init__(self, capacity=3):
        self.capacity=capacity
        self.seq=0
        self.latest=None
        self.ring=[]

    def publish(self, snapshot):
        self.seq+=1
        self.latest=snapshot
        self.ring=(self.ring+[(self.seq,snapshot)])[-self.capacity:]

    def since(self, seq):
        if seq>self.seq or (self.ring and seq<self.ring[0][0]-1):
            return {"mode":"resync","sequence":self.seq,"snapshot":self.latest}
        return {"mode":"delta","events":[x for x in self.ring if x[0]>seq]}
