# LifeOS — Phase 04: Database schema and event architecture
**Date:** 2026-12-10  
**Status:** Proposed v1 schema, implemented as SQL and validated with a synthetic Python/SQLite reference harness (21 checks passing). Not production Rust, not tested on the owner's Windows laptop.  
**Baselines:** [Phase 01](https://chatgpt.com/library?file_id=libfile_0756e6045c8c819194798214060b9b28&account_id=personal), [Phase 02](https://chatgpt.com/library?file_id=libfile_8a1b465cdf2c8191815ee4911269d21b&account_id=personal), [Phase 03](https://chatgpt.com/library?file_id=libfile_6c58b369c728819195ff743221b218c6&account_id=personal).  
**Companion package:** 001_initial.sql, validate.py, validation_results.txt. SQL is for new empty DBs; do not run it against existing personal activity data.

## 1. Architecture and scope
Use a local per-owner SQLite database as the authoritative source of compressed activity evidence. Rust single writer, rusqlite bundled SQLite, bounded queues, WAL; no direct DB writes by Student Tracker, browser, Android or dashboard. Independent streams from device/collector; versioned typed serialized batches; source intervals, point markers, idempotency receipts; derived canonical timeline calculated from source evidence and user overrides. Add cached summaries only after query profiling. No cloud database required. Cross-device transport, pairing and sync conflict policy are Phase 8, not implemented here. MVP supports one owner and one active generation per stream. Sources can overlap across streams; app, browser, lecture and phone durations must not be added naively.

The Phase 1 ActivityWatch heartbeat model motivates interval compression, buckets and temporal operations. LifeOS adds hard generation boundaries, monotonic time, sequence+batch identity, explicit uncertainty, and separates original data from interpretation. Record sufficient evidence to recalculate rather than only saving daily totals.

Pipeline: authorized collector -> privacy filter BEFORE logging/spooling -> per-stream state + bounded in-memory observations -> validated interval fragments/markers -> optional durable producer outbox -> transactional ingest -> SQLite source intervals/markers/receipts -> normalized timeline -> analytics/API. On local in-process collector use same logical commit contract without unnecessarily duplicating the database. Live state is responsive and provisional; durable historical coverage has a separate confirmed-through watermark.

## 2. Storage model and event contracts
Three types of data:
- Observations: immediate Windows event/poll/tab/media update; generally in memory, timestamped at occurrence and sequenced per producer. Never store keystroke contents, clipboard or screenshots; never record every 1-second poll as a database row. Opt-in debug data must be sanitized.
- Source intervals: half-open [start,end) with positive integer millisecond duration; coverage and typed state and subject. Compress stable adjacent fragments, preserve explicit boundaries. Stored evidence may itself be approximate (coverage estimated); classification is a separate derived result.
- Markers: zero-duration point events (e.g. lecture start, pause, seek, complete, progress) with stable event IDs. Marker does not award elapsed study time, and video position changes are not wall-clock duration.

Stream kinds in v1 schema:
| Kind | State examples | Subject and payload (proposal) |
|---|---|---|
| foreground | focused | canonical app key; optional sanitized title, no full user/file path by default |
| presence | input_seen, no_input | no subject; inferred/observed evidence as below |
| power | awake, suspended | no subject |
| desktop_session | unlocked, locked, disconnected | no other user identity details |
| browser | focused_tab | browser/profile-specific stream, sanitized domain key; optional path, audible; private mode excluded |
| lecture_playback | playing, paused, buffering | stable lecture ID, optional playback rate; position/progress as markers, not changing every heartbeat |
| android_app | foreground | stable package key; only if enrolled and user approves |
| manual_activity | recorded | user-supplied activity key, no implicit validation as foreground |

Each collector must validate a typed allowlist, semantic value types/limits and authorized stream kind, not accept arbitrary fields. Canonicalize JSON representation with stable key ordering for equality/digest. The schema enforces generic shape, bounds, referential integrity and privacy-gap payload restrictions; Python harness demonstrates only a subset of semantic validators, not real privacy sanitization or authentication. Exact semantic classifier in Phase 5.

Example event batch (all identifiers illustrative):
```json
{
  "schema_version": 1,
  "generation_id": "64e5e2a1-d729-4b3e-8f1b-59f4000e5173",
  "sequence": 42,
  "batch_id": "7bc07b8b-98db-42e1-9aae-46fdfcb43256",
  "spans": [
    {
      "start_offset_ms": 410000,
      "end_offset_ms": 420000,
      "coverage": "observed",
      "state_key": "focused",
      "subject_key": "app:vscode",
      "payload_version": 1,
      "payload": {"title": "LifeOS"},
      "reason": null
    }
  ],
  "markers": []
}
```
Generation metadata supplies the device/session/stream/anchor and authenticated producer binding; the receiver derives UTC start/end from offsets and validates the mapping. A batch carries one generation and consecutive fragment coverage. Batch max proposal 512 spans+markers, per-payload JSON 8 KiB, transport frame size limit set separately (e.g. 256 KiB after testing). Strongly typed IPC errors, never log unfiltered frames. Ack includes generation ID, confirmed sequence, covered offset; no success before successful transaction commit. 

## 3. Time model, identity and lifecycle
- Each device gets a random persisted UUID (not a hostname, MAC or username). Use one DB per consenting owner. Stream identity is device_id + stable source key; one kind per stream. Distinguish browser profiles or multiple authorized telemetry producers by stable stream keys.
- Each producer recording epoch per stream has a fresh UUID generation_id, pseudonymous boot/session keys, clock_basis and anchor_utc_ms. Never compare monotonic ticks across devices/boots/epochs. Windows agent uses wrap-safe/unbiased and suspend-aware timing as Phase 2; derive offset from monotonic elapsed relative to anchor, not wall clock, and rotate generation on discontinuity/restart. Imported history with UTC-only evidence uses reported_utc, explicitly less certain; never pretend it has native monotonic timestamps. Validate time range, future skew, source clock drift and device identity; remote calibration in Phase 8.
- UTC epoch integer milliseconds (signed 64-bit in Rust/SQLite; wire values within JS safe integer range); source duration = end_offset - start_offset. UTC start/end = anchor + offset. Half-open intervals avoid duplicate boundary credit. Store UTC; compute local-day windows in IANA timezone Africa/Cairo initially (including DST), clip by boundaries, do not assume every civil day is 24 hours.
- A generation closes on restart, logging out, actual clock discontinuity, loss of producer continuity, or a hard source-specific privacy/lock/sleep edge. For independent power/session streams, a locked/suspended state can itself be an observed interval; do not force all streams to share the same generation. Close at last confirmed known offset, mark reason; no active interval extends across an unavailable period. Resume creates new generation or explicit unavailable/redacted/unknown span as appropriate. On crash, new epoch, leave uncovered gap as unknown. Do not invent duration from shutdown/restart interval. Recognize hard boundaries throughout query transforms; do not flood over them.
- Wall-clock regression can produce overlapping UTC projections across epochs. Preserve epochs and flags; deduplicate on projected wall timeline conservatively, flag attribution/duration uncertainty rather than claim physical elapsed time can always be reconstructed from conflicting timestamps. Do not merge the epochs. 
- Ordered sequence per generation, starts 1. Only one open generation for logical stream; offline/replay across generations accepted serially (create/close commands idempotent, authenticated; Phase 8 must stage out-of-order remote generations before ingest). No accepted new batches into closed generations; exact known retries can be ACKed. If irreversible loss, current generation closes at known evidence, mark unknown, explicit new generation. No skip-and-forget sequence.

Coverage definitions:
| Coverage | Meaning |
|---|---|
| observed | source confirms state/measurement over span under its declared semantics, not proof of human attention |
| estimated | bounded inferred time with stated reason |
| unknown | missing or insufficient evidence |
| redacted | private/excluded; no identity or payload |
| unavailable | no meaningful observation (locked/disconnected etc. where relevant) |
Only observed/estimated rows may carry state/subject metadata. Other spans require neutral reason and empty payload. Unknown is not zero activity. Clock uncertainty and estimated coverage remain exposed in analytics.

### Presence and reversible AFK logic
ActivityWatch backdates AFK to last input when idle threshold is reached. LifeOS stores input evidence instead of an irreversible active/AFK classification so the threshold may be changed later.
- GetLastInputInfo at sample time tells last input time, not all individual keys/mouse events. Use Phase 2's tick handling. If it advances, mark sampling window up to last input as input_seen, coverage estimated ('sample_window': at least one input, not continuous activity); record no_input suffix from last input to current sample. If it does not advance, record no_input for the interval. Long contiguous no_input spans merge. Ignore impossible/out-of-order ticks conservatively, unknown on failure.
- Initial state may be partly unknown, especially if last input predates generation start; don't extrapolate earlier activity, but expose current OS idle recency separately. Lock/sleep/pause end/segment relevant streams; never treat mouse activity on locked device as engagement.
- Derive AFK by detecting contiguous no_input spans >= configurable threshold (initial 180 s) within valid available coverage. Backdate classification to span start after reaching threshold; before threshold live state is provisional. Threshold change recalculates from evidence, no historical source rewrite. User may distinguish reading/lecture playback despite input silence; engagement model Phase 5.
- Tested: a 190 s no-input span qualifies at 180 s but not at 240 s, unchanged stored spans.

## 4. Schema (companion 001_initial.sql)
Eight SQLite STRICT tables with foreign keys, checks and time indexes:
| Table | Key fields / role |
|---|---|
| devices | device_id UUID PK, platform, label, enrollment time, enabled |
| streams | INTEGER PK, device_id FK, stream_key UNIQUE per device, kind, enabled |
| generations | generation_id UUID PK, stream_id FK, boot/session keys, basis/UTC anchor, covered_until_offset_ms, last_sequence, closed_offset_ms, close_reason; unique partial index one open gen/stream; immutable identity and non-regressing cursors |
| intervals | INTEGER PK, stream+gen composite FK, offset and UTC bounds, coverage/state/subject, payload version, JSON object, neutral reason; unique gen/start offset; idx_intervals_stream_end_start; append & extend triggers |
| event_markers | event_id UUID PK, stream+gen FK, offset and UTC, event_type, payload version/JSON; indexed by stream/time; immutable |
| ingest_receipts | PK generation + sequence, unique batch UUID, 32-byte digest of accepted sanitized batch, receipt time; cursor advance trigger, timestamp-indexed for retention; immutable |
| activity_overrides | override UUID, optional device scope (NULL person-wide), UTC interval, category key, created timestamp, optional private note; indexed for range lookup |
| settings | key, JSON value, updated UTC; no credentials |
PRAGMA user_version=1 migration. A new database transaction creates all schema atomically. Verify SQLite min compatibility, schema hash/migration order and backup before version upgrade, foreign_keys enabled each connection. UUID string length checks in DB are structural only; full UUID and auth verification in Rust. Avoid storing secrets in settings or events. Generic JSON only for bounded type-specific extra fields; commonly queried stream/time/state/subject columns typed/indexed. No general EAV, no large ORM, no per-poll raw event table or permanent unbounded receipt log.
 
Triggers: interval append must be contiguous to generation covered_until; any intentional gap must be recorded explicitly (or new epoch). Start/end UTC match anchor+offset. End extension permitted only for latest row, same start/state/subject/payload, strictly greater endpoint in open generation. Cursor maintained even if historical rows deleted; retained high-water prevents replay. No negative/zero intervals or invalid mappings. Marker insert must target open generation and valid mapping; receiver also checks marker offset within coverage. Receipt sequence must equal last_sequence + 1 and advance it atomically. These guards help protect against code errors, not a security boundary against arbitrary DB writers. Database owner sole writer and no direct access for apps. Cross-stream invariants enforced at query/ingestion domain level; the SQL cannot know whether phone activity overlaps lecture or a different stream was locked.

## 5. Compression + transaction protocol
MVP 10 s durable checkpoint target, immediate boundary flush when feasible. First observation establishes start; future verified observations establish end. A sample is not permission to project indefinitely into the future. Confirm short gaps based on per-source tolerance; beyond tolerance mark unknown/redacted/unavailable, never silently extend. Foreground callbacks capture time; 2 s reconciliation poll. Coalesce stable state in memory and on disk. Match semantic identity (not dynamic fields like progress/last input); payload canonical JSON equality; retain old start and extend end. Tri-state exact rules for bounded inferred boundary; no cross-generation merging. Merge neutral adjacent gap spans only if same reason/state. 
Reference ingest:
1. Accept only authenticated enabled owner/device/stream and version. Source redaction before durable outbox or logs; receiver validates again. Canonical batch digest of sanitized data only; digest is integrity aid, not authentication.
2. BEGIN IMMEDIATE. Find existing receipt (generation, seq): same id+digest => return duplicate committed; conflicting id/payload => reject. If receipt pruned and seq <= durable last_sequence, reject stale without reapplying, give authenticated covered cursor; not a claim of identical payload. If seq > last+1, NACK expected next. Unknown generation/new seq on closed gen rejected. If disabled/redacted purge, reject unauthorized retry; no contents echoed.
3. For each fragment, validate typed payload and bounds, start matches cursor; extend compatible last interval or insert; append markers with unique IDs. 
4. Insert receipt; DB advances last_sequence, then COMMIT. Only after successful commit acknowledge. Any failed interval/marker/receipt rolls back entire batch and cursor. 
5. Producer removes outbox record upon ack. Connection failure retries exact same id+sequence+payload. Durable producer spool for separate process/extension/phone; local process may use internal writer without replaying all polls. Bounded queues and payload sizes; if disk failure persists, health flag, record loss/no coverage, not unbounded memory. Never store unredacted data for later retry.
6. Generation close separately serialized/transactional, idempotent by generation id, after last valid batch and marker; validate reported close against confirmed coverage. No backfill if process ended unexpectedly.

The test harness includes true disposable writer termination before and after commit (not simulation of loss of disk power). It demonstrates atomicity and replay with SQLite 3.53.1 in Linux. Production durability still depends on filesystem/hardware, native Windows integration and integration outbox behavior.

## 6. Canonical timeline and queries
Do not add source durations. To derive foreground application usage, intersect foreground observed/qualified spans with awake, unlocked and optionally input-qualified/evidence spans; if availability unknown do not claim confirmed usage. For browser, intersect corresponding browser profile/window activity with current browser foreground + awake/unlocked; enrich window segments, don't add both. For Student Tracker, playback time (wall elapsed) is its own metric; video progress, completion and seek markers distinguish content progress; studying is estimated/confirmed separately. Passive lecture may count despite AFK only under Phase 5 evidence policy; never automatically count playback while locked or away as effective study. Android screen-time has independent metrics; person-level active duration is time union of qualified device spans, not sum. Resolve conflicting activity categories with versioned deterministic context policy, per-person total must not exceed union; preserve device breakdowns and unknown coverage. Explicit user override may change semantic classification/record manual activity, not manufacture observed usage; expose provenance. Store overrides and original evidence separate. Derived analytics can be replayed; if cache added, record rule version + source revision and invalidate affected ranges on delayed receipts, edits, deletion, rule change, time zone change. No materialized category scores in v1. 

Typical time query (stream scoped):
```sql
SELECT stream_id, start_utc_ms, end_utc_ms, coverage,
       state_key, subject_key, payload_json
FROM intervals
WHERE stream_id = :stream_id
  AND end_utc_ms > :range_start
  AND start_utc_ms < :range_end
ORDER BY start_utc_ms;
```
Clip endpoints to query bounds and normalize overlaps for canonical totals. For a known single generation/nonoverlapping stream, sum min(end, rangeEnd) - max(start, rangeStart) can produce raw app duration; don't apply across overlapping clock generations or streams. SQL uses idx_intervals_stream_end_start; old query can scan future matching end times, benchmark recent/historical; consider second start index, day chunking or aggregate cache only if measured need. Store little indexed JSON; don't query arbitrary untrusted expressions. Reader timeout and pagination/range bounds; don't hold read snapshots forever.
 
Integration API candidates (names illustrative, full contract Phase 7):
GetCurrentActivity (live + durable watermark), GetTimeline(range, scope, limit, cursor), GetDailyStats(local date/timezone, device/person, rule version), GetLectureProgress(lecture id), RecordObservationBatch (privileged collector scope), RecordManualActivity, SetActivityOverride, GetEngineHealth (last successful commit, queue/backlog/drops, clock warnings, disk usage), ExportData and DeleteHistory (user authorized). Notification/rule event emitted after source state update; durable effects need idempotence; avoid triggering duplicate automation on replay.

## 7. Reliability, SQLite versions, privacy and retention
- SQLite WAL on local filesystem only. Enable foreign_keys=ON each connection and synchronous=FULL on writer; busy timeout (start 3–5 s, measure), bounded short writes, one owned writer, separate query-only reader connections when needed. Preserve actual commit boundaries and no per-heartbeat forced WAL truncation; SQLite transaction COMMIT to durable WAL is not the same as checkpoint folding WAL into main DB. Checkpoint during suitable idle/shutdown windows, monitor long readers/size, never copy just live main file. Check integrity/foreign keys on verification/migration; use SQLite online backup API for consistent snapshots and test restoring. 
- Critical upstream discovery: SQLite WAL-reset corruption bug in 3.7.0–3.51.2, fixed 3.51.3 (2026-03-13), with certain backports. Pin supported current patched SQLite (>=3.51.3 and current security fixes); verify actual bundled runtime via sqlite_version() + source_id; do not rely on rusqlite crate version alone. The test SQLite 3.53.1 is patched for this bug. No claim this test validates all SQLite correctness.
- Per-user folder %LOCALAPPDATA%/LifeOS; future service moves owner database to ACL-secured service storage with backup and scoped access. No server exposure by default. Default personal data store ACL user-only and permitted service identity if deployed; encryption at rest is a separate decision, OS full-disk protection or SQLCipher if warranted (test key storage and backup). No plaintext secret in DB.
- Titles/URLs may contain personal data. Domain-first by default, strip credentials/query/fragment unless explicitly needed, optional sanitized path/title; private/incognito and excluded apps not recorded, no sensitive logs/digests of unredacted content. If privacy pause occurs close/break intervals and no inference across gap. Filters in collectors AND Core; user-visible pause/delete/export.
- Keep compressed history locally until user-selected retention or deletion, provide storage summary and configurable detail retention (e.g. 365 days if wanted). Propose 7-day receipt retention for MVP local replay, adjust to offline retry horizon before Android sync. Preserve durable high-water per generation; after receipt prune stale sequence cannot be reapplied. Keep retired stream/generation tombstones or reject unknown ids from retired producer after purge; no silent resurrection from stale outbox. User deletion removes matching payloads/affected receipts and derived summaries; keep minimal non-content anti-replay metadata. Whole-row expired deletion works with cursor retained. Partial interval deletion/redaction needs dedicated controlled rewrite/rebuild transaction preserving remaining slices and high-water; not implemented in provided schema/harness. Delete associated backups/export by user-selected lifecycle, remember WAL and SSD behavior: logical deletion, secure_delete/checkpoint/vacuum where appropriate do NOT promise physical forensic erasure. Grounded privacy design—not an encryption or security audit. 
- Backup proposal daily while awake/idle if enabled, rotating 7 recent local backups, before migration especially; no forced waking. Store safely; explicit delete options. No cloud copy unless user authorizes and when Phase 8 sync architecture is defined.
 
Official SQLite sources:
https://www.sqlite.org/wal.html
https://www.sqlite.org/pragma.html
https://www.sqlite.org/stricttables.html
https://www.sqlite.org/foreignkeys.html
https://www.sqlite.org/partialindex.html
https://www.sqlite.org/lang_transaction.html
https://www.sqlite.org/backup.html
https://www.sqlite.org/json1.html
https://sqlite.org/news.html

## 8. Actual synthetic validation results
Executed companion validate.py in Linux, Python sqlite3 linked to SQLite 3.53.1, on temporary synthetic files; all 21 checks passed.
- Schema and foreign keys, compressed 60 ten-second checkpoints to one 10-minute interval, exact replay and changed payload rejection, out-of-order/noncontiguous rejection, redaction, atomic rollback, direct overlap/mapping/history guards, backward clock generation and time union, retention/sequence replay, seek marker/no credited time, duplicate marker atomic rejection, temporal joins/union and exclusions, Cairo midnight clipping, adjustable AFK threshold, disabled device/FK, integrity, persistent cursor after reopen, online backup, killed writer before/after COMMIT. See validation_results.txt.
- 100,000 synthetic intervals inserted in one bulk fixture transaction in 0.594 s. NOT a production throughput benchmark.
- Recent day query median 0.764 ms, p95 0.812 ms; recent week median 5.848 ms, p95 6.059 ms; historical day median 3.604 ms p95 3.814 ms; historical week median 8.101 ms p95 11.571 ms. 20 warm samples each (discard initial); basic grouped SQL on one nonoverlapping synthetic stream, not complete semantic timeline, IPC, native Rust or owner's laptop. Index used; old query scans more. These numbers support design plausibility, not real-time guarantees.
- Main database after WAL checkpoint: 19,668,992 bytes (~19.67 MB decimal / 18.76 MiB) including small functional fixtures and 100k synthetic intervals, not real production payload sizes.
- 60,480 separate synthetic receipt rows (8h/day * 3 streams * 7 days at 10s checkpoints) added 17,387,520 bytes (~17.39 MB) including indexes. Demonstrates receipts are nontrivial overhead, bounded by retention; size estimates not guarantee, WAL and backups extra. No full browsing history recorded. An illustrative 500 intervals/day/year yields 182,500 intervals; scaling the fixture density gives ~36 MB compressed interval data before larger payloads/extra streams/markers/receipts, approximate only.
- 10s checkpoint target and <200 ms typical query target remain unverified on actual Windows laptop. No native FFI, durable cross-process outbox, authentication, full redaction, time-source adapter, schema migrations from existing data, arbitrary historical edits or sync implementation yet. Test fixture not appropriate as production Python engine.
 
## 9. Phase 5 handoff
Context recognition/classification should use the normalized interval pipeline and versioned rules: define activity/subject taxonomy, contextual signal/precedence model, lecture/reading/passive engagement, source reliability, uncertainty, manual overrides, focus/distraction semantics, conflict resolution (desktop/phone), and sample classification tests. Distinguish measured playback/input/application telemetry from estimated engagement. This phase intentionally does not implement score formula, task management, cross-device networking or GUI.

