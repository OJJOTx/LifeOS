# LifeOS Phase 7 — Automation, Event Bus and Ecosystem Integration
**Engineering research and reference implementation | 10 December 2026 | Proposed v1**

## 1. Objective and decisions
LifeOS is the local-first coordination engine for the owner's Windows laptop, Student Tracker, Browser Companion, ArrestMe and future Smart Wallpaper. It is not an all-purpose home automation server or a replacement for these applications. Phase 7 specifies contracts, coordination and safe automation; Phase 8 will address the actual cross-device transport, enrollment, authentication, synchronization and Android integration; Phase 9 will implement the desktop experience/wallpaper design. Preserve Phase 1–6 constraints: Rust/Tokio/rusqlite, single SQLite writer, independent compressed activity streams, explicit privacy boundaries, browser tab context, evidence-aware analytics, no forced lifecycle beyond owner choice, and no restrictions based on score. The MVP is a non-elevated user-session agent; Windows service is optional later.

Recommended: typed local IPC, bounded channels, durable transition/events only where needed, current-state snapshot subscriptions, declarative allowlisted automations, a transactional outbox, idempotent actions and receiver-side leases. Read-only app integrations first; controls are independently opt-in. No Kafka/Redis/Node server inside Core, arbitrary shell rules, remote desktop control or access to unrelated users' devices.

## 2. Existing repository review (read-only)
Inspected existing owned repositories by their main-tree identifiers (not necessarily commit IDs). No repository modifications, releases or account changes.

### Student Tracker
Repository: https://github.com/OJJOTx/Student-Tracker (private; main tree 1c40e681114c0b41b83f0e00ce87ea1978eefb83). Electron 28, TypeScript, React and Zustand (package.json, app version 1.0.6 at inspection). Relevant sources:
- src/types/session.ts: SessionMetadata, stable session ID, subject, per-video watchTime, duration/position, completion, play count and manual completion provenance. Existing fields use session terminology; preserve data migration if UI renames to lectures.
- src/stores/sessionStore.ts: playback and completion status, calculates aggregate progress using stored watchTime/duration; manual completion and automatic completion are not equivalent to proven learning.
- src/stores/taskStore.ts: persisted Zustand tasks with UUID, todo/in-progress/done, dueDate, optional session path and XP. Keep tasks and lecture metadata owned by Student Tracker; LifeOS references stable namespaced IDs and does not independently award XP or duplicate completion.
- src/stores/focusStore.ts: local focus timer with study/shortBreak/longBreak and running/paused/idle. Keep the existing standalone timer when disconnected. When connected and explicitly managing a shared session, switch to authoritative Core session ID and display elapsed time rather than running a competing timer. Do not emit commands back upon receiving state.
- src/components/VideoPlayer/VideoPlayer.tsx: play/pause/timeupdate/durationchange/ended and progress listeners; current watchedTimeRef uses positive short content-position deltas. That is not reliable unique coverage or wall study time. Add playing/waiting/seeking/seeked/ratechange/visibility plus actual elapsed monotonic playback spans; keep progress buffer event distinct.
- electron/main.ts uses contextIsolation true/nodeIntegration false, ipcMain.handle, and preload.ts exposes restricted operations with contextBridge. Add typed IPC handlers in Electron main and small preload API; validate sender, payload and expected origin; no raw IPC or engine credentials exposed to arbitrary renderer. Node net IPC supports Windows pipes (see references). Check currently bundled Electron/Node compatibility and security support before shipping; inspection is not a complete security audit.

Proposed adapter: main opens authenticated local pipe, owns reconnect/backpressure/spooling and validated messages. Renderer/player emits sanitized observations via preload. Start linkage: explicitly set LifeOS focus session ID + lecture ID; lecture playing alone does not authorize device blocking. Emit verified lecture end only for matching assigned lecture and configured policy; general media ended/completed status still distinct. Stable per-video UUID added to existing metadata (not filenames, originalPath or full path); do not sync private file paths, marks, descriptions or notes. For task updates, persist a source revision/change receipt alongside app-side data via atomic durable storage rather than relying entirely on current localStorage persistence. On restart, reconcile a task/status snapshot and label historic changes as backfill; do not replay automatic actions.

### ArrestMe (Android)
Repository: https://github.com/OJJOTx/ArrestMe (main tree b033c19129ffd12f096f9e2be233ac8551687dcc). Relevant sources:
- app/src/main/java/com/arrestme/benchmark/core/session/SessionModels.kt: existing SELF_ARREST, PARTNER_ARREST, MUTUAL_ARREST and lifecycle state. ActiveSessionSnapshot contains IDs, state and timing.
- .../core/session/SessionController.kt: StateFlow activeSession/remainingMs, SessionLifecycleObserver, startSession, pauseSession, resumeSession, emergencyStop; monotonic elapsed realtime timing. Build a separate explicitly labeled LifeOS-owned session/lease adapter. Do not reuse partner authorization or session IDs, silently change a user's permitted apps, or clear unrelated sessions. Existing emergency stop must always win.
- .../core/analytics/UsageMonitor.kt: real-time foreground transitions and UsageStats reconciliation with confidence/permission availability. Export authorized bounded observed intervals and gaps, not every internal monitoring event or notification content. Existing monitoring mainly targets sessions; always-on activity collection requires explicit permission/configuration and native lifecycle study in Phase 8.
- .../core/backend/CloudCommandCoordinator.kt: command polling/sequence storage, authorization and acknowledgments. Reuse conceptual delivery/reconciliation patterns, not the existing cloud privilege model. LifeOS should work without the ArrestMe cloud.

Backend repo: https://github.com/OJJOTx/ArrestMe-backend (tree 25f6973e540fbe7405f45cbb5d63cff5baf16c86). docs/API.md documents /api/v1, session idempotency keys and cursor-paginated durable command queue plus command acknowledgment endpoints. Useful patterns, not automatic permission to use the backend, or a claim that backend supports LifeOS now. A local enrolled device adapter is preferred; a cloud relay can be separately evaluated only with owner consent in Phase 8. Keep Android's real permission state visible: no assumption of applied restriction until acknowledged and confirmed by current status. No privileged/root mechanisms, permission bypasses or coercive persistence. Owner can stop/disconnect this integration locally.

### Browser companion and wallpaper
Browser Companion is a producer of active-tab context only (Phase 5). Native Messaging allowed extension origin -> native bridge -> scoped local pipe. No arbitrary command forwarding. Extension cannot request phone blocking, read task names/history unless separate optional read permission, or access unrelated data. Private-mode exclusions remain at collection time.
Smart Wallpaper is a scoped read-only subscriber to a redacted DailySnapshot (Phase 6). No raw browsing history, activity titles, credentials, lecture filesystem paths or device package lists displayed by default. User controls display permissions. Future desktop toolbar/tray can offer explicit actions through a separate capability; rendering process itself does not own commands.

## 3. Design: one authority per domain
| Domain | Authoritative source | Core projection |
|---|---|---|
| Raw Windows/browser/phone observations | respective collectors | Phase 4 intervals and provenance |
| Lecture/task content and status | Student Tracker | reference + status/revision |
| Daily plan, selected next task, plan revision | Core | authoritative |
| Shared focus intent | Core when connected and owner starts it | desired state/session/expiry |
| Actual Android lease enforcement | Android adapter, subject to manual owner control | pending/applied/unavailable and last-confirmed timestamp |
| Wallpaper rendering and theme | Desktop renderer | redacted read-only snapshot |
| Rules/consent | owner settings in Core and explicit Android enrollment | revisions, audit, revoke |

Never create two write authorities for the same resource. When standalone, each app keeps autonomy. After reconnection compare actual state, desired revision, session IDs and policy rather than assume Core wins indiscriminately. Acknowledgments are facts about command handling, not another new start. Task/lecture status updates from app and shared plan revisions from Core are separate entities. Use optimistic compare-and-set expected revision for edits; return conflict and a fresh projection rather than overwrite. No duplicate automatic completion, XP, timers or phone restrictions.

## 4. Local transport and API
Use Phase 2/3 Windows named pipes (e.g. \\.\pipe\lifeos.<owner-scope>.v1, generated owner-scope) in message framing (u32 byte length + UTF-8 JSON/Serde initially, up to 256 KiB per frame proposal; per-endpoint tighter limits, versioned). Implement per-user SID DACL with remote connection rejection, no world-writable pipe, check peer identity and process/credential binding, separate authenticatable per-app grants issued after enrollment. Same-user process boundary alone is insufficient: least-privilege scopes and optionally protected/rotatable app credentials (e.g. Windows Credential Manager/DPAPI subject to threat model); same-user malware can still compromise user data, not a sandbox guarantee. Authenticated sender role/owner/device assigned by engine, never trust payload's claimed source or origin. Pipe server rejects malformed/oversized messages, unknown version, unauthenticated token; redact logs. Rate limits/max in-flight by role, avoid deadlock/backpressure; separate control lane for manual stop/revoke, bounded connection counts/timeouts. External phone transport needs authenticated encrypted pairing (Phase 8); no general LAN HTTP port or unauthenticated control.
Browser native host validates registered extension origin and limits requests; browser native message framing is separate from Core's framing. Student Tracker main communicates through node:net IPC; IPC handlers validate senderFrame and allowlisted payload. Renderer cannot invoke arbitrary method strings. Renderer unsubscribe cleanup. UI must remain responsive when Core is unavailable.

Proposed method contracts (typed request/response with request_id, protocol_version and error enum):
| Method | Direction/scope | Contract |
|---|---|---|
| Hello | all enrolled clients | negotiate version/features, connection session; authenticate first |
| GetEngineHealth | health:read | minimal status/availability, no admin data |
| GetSnapshot | snapshot:read (role-specific projection) | latest state + engine_epoch + seq + as_of + revisions |
| Subscribe | snapshot:subscribe | subscribe relevant projection from cursor; initial snapshot + deltas |
| GetTimeline / GetDailyStats | history:read / analytics:read | bounded date range, cursor pagination, permission-aware results |
| OpenGeneration, PublishBatch, CloseGeneration | observations:write with authorized stream kind | Phase 4 typed generations/sequence/durable batch receipts, no direct DB |
| PublishLectureStatus | lecture:write | stable resource ID, source revision, event ID, verified provenance; no private path |
| PublishTaskStatus | task:write | source ID/revision/status/due; app snapshot/reconciliation |
| UpdatePlan | plan:write (owner UI) | expected revision, new planned goal/outcome references |
| RequestFocusSession | focus:request (owner, or narrow delegated Student Tracker explicit user action) | idempotency key, session ID, profile, duration, planned task/lecture, explicit confirmation |
| EndFocusSession | focus:stop | matching LifeOS session, idempotent; bypass low-priority automation backlog |
| ReportFocusStatus | adapter:status | device ID, desired revision + session, actual status, receipt, local expiry, errors |
| SetAutomationRule | rules:write (owner UI) | validate typed trigger/condition/action, revision, enable; separate target consent |
| RevokeIntegration / PauseAutomation | owner only | invalidate commands, stop further effects, initiate release of owned lease |
| Request/ReportCommand | enrolled adapter only | versioned desired-state command and authenticated ACK |

Queries are side-effect free; command calls must return accepted/pending versus actual applied status. Request_id is tracing, idempotency_key deduplicates durable application intents. Error examples INVALID_ARGUMENT, UNSUPPORTED_VERSION, UNAUTHENTICATED, FORBIDDEN, CONFLICT, QUEUE_FULL, STALE, EXPIRED, PAUSED, UNAVAILABLE, TIMEOUT. Never retry validation/permission conflicts blindly. Request timeouts are uncertain outcomes, not failure proof; look up receipt or snapshot. API version schema and migration tests required; no arbitrary JSON-RPC named method execution.

## 5. Event bus
Distinguish observation batches (Phase 4), committed domain facts (transition/events), commands (intent), queries and projections. High-frequency observation batches are not all persisted a second time as event-bus messages. From committed state emit relevant transitions, e.g. activity.changed, context.changed, context.off_plan_candidate, context.cleared, lecture.playing/paused/ended/completed, task.changed/completed, plan.updated, focus.requested/started/ended, device.status, analytics.updated, snapshots. Distinguish end of a video from actual completion/granted focus end. Include state/plan/rule revisions for change. Use a trusted internal context engine to generate confidence and off-plan episode (use Phase 5 sustained threshold); browser is not allowed to assert off-plan policy eligibility. Source roles and payload schema checked before persistence. 
Event envelope example (illustrative JSON, timestamps UTC ms):
```json
{
  "schema_version": 1,
  "event_id": "uuid-event",
  "event_type": "lecture.playing",
  "source_id": "student-tracker:enrolled-instance",
  "device_id": "device-uuid",
  "stream_id": "lecture:player-1",
  "generation_id": "generation-uuid",
  "source_seq": 42,
  "occurred_at_ms": 1796889600000,
  "received_at_ms": 1796889600050,
  "commit_seq": 1204,
  "origin": "live",
  "correlation_id": "focus-session-uuid",
  "causation_id": null,
  "payload": {
    "lecture_id": "lecture-uuid",
    "player_state": "playing",
    "active_focus_session_id": "focus-session-uuid"
  }
}
```
Server fills trusted identity, receive time, origin, commit sequence (never trust external sender to mark imported history live). UTC mapping/stream generations follow Phase 4. Causation and correlation separate from ID; use bounded chain/depth and allowlisted trigger types to avoid feedback loops. Live fact trigger eligibility requires fresh observations after commit, current generation, consistent monotonic source data, matching plan/focus revisions and current context, not just a timestamp. Reject duplicates with conflicting canonical payload; return original receipt for exact retry. Core maintains event receipt retention horizon at least source retry/replay window; beyond horizon refuse new effects for stale event/epoch. Avoid logging full raw payload.

Internal Rust channels:
- Bounded Tokio mpsc per ingress class -> validation and single SQLite writer. Ack after committed Phase 4 batch/event receipt. Backpressure/spool per producer, explicit unavailable gap if continuity lost. Do not drop safety controls behind telemetry; separate small prioritized channel.
- Tokio watch for current immutable Arc snapshot, latest-only state (wallpaper/tray don't need every update). Coalesce visual updates on meaningful changes.
- Bounded Tokio broadcast for transient transitions; lag detected, snapshot/resync on gap and engine epoch change. Not durable or authoritative for automation. Initial subscription snapshot/watermark captured atomically before subscribing/delta resume to avoid race; duplicate seq ignored, gap triggers resubscribe.
- SQLite durable event receipts/decisions/outbox for significant effects, never relying on lossless in-memory notifications. One writer still authoritative. Computation/IPC and rendering outside DB transaction; commit state + decision + outbox atomically before scheduling I/O. Long queries on separate bounded readers, snapshot capped and redacted. 
Initial tuning candidates: mpsc 256 messages per producer class, broadcast 128 transitions, coalesced visual update 5–30s depending content, bounded per-client pending writes; tune against real laptop. No unbounded retries, offline queue or audit log. User device state clock and engine epoch explicitly track restart. LifeOS chooses simple in-process modules rather than microservices.

## 6. Automation engine
Learn from Home Assistant's trigger-condition-action and concurrency modes. LifeOS v1 exposes a finite schema of built-in triggers and actions, not arbitrary code. Rule is versioned (rule_id/revision/enabled/owner, trigger, typed conditions, typed actions with scoped target, consent_id, priority, cooldown, max executions, execution mode, expires/quiet hours, audit policy). Rule management UI shows preview/dry-run without effects and explicit enable, safety/off switches. Validate references and action permissions; changing a rule invalidates pending actions of prior revision unless safe cleanup. If user explicitly arms a rule like "When I start a study session on Student Tracker, request my Study focus profile on enrolled phone", adapter must have enrollment and per-device local approval; casual playback alone never starts restriction. Rules disabled initially. Example:
```json
{
  "rule_id": "study-focus",
  "revision": 1,
  "enabled": false,
  "trigger": {"type": "focus.requested", "origin":"owner_live"},
  "conditions": [
    {"type":"focus_session_matches_plan"},
    {"type":"device_enrolled","target":"my-phone"},
    {"type":"has_grant","scope":"focus:apply","target":"my-phone"}
  ],
  "actions":[{"type":"focus.apply_profile","target":"my-phone","profile_id":"study","lease_seconds":120}],
  "mode":"single",
  "priority":"owner_plan",
  "cooldown_seconds":0
}
```
Evaluate against committed current plan/session and relevant live evidence. State-changing actions validated at decision *and immediately before dispatch* (grant revision, target and command validity, user stop watermark, resource generation, context/quiet hours). Context triggers only high confidence, not private, hidden, unknown, conflicting or unconfirmed; no score-triggered enforcement. Context changes that invalidate a pending reminder cancel it. No restriction or reminder generated from replay/backfill/reclassification; historic changes update analytics only. Deadlines, timers and periodic checks use monotonic clock in process and explicit reconciliation on wake/restart, no flood of missed triggers. On reboot or loss of live explicit focus authorization never silently restart restrictions; release/expiry is safe.

Built-ins:
| Trigger | Conditions | Action |
|---|---|---|
| Owner starts planned study focus | configured profile, paired consent, no conflict | launch shared session tracking; request owned mobile lease; publish snapshot |
| Student Tracker playing | player observed + matched foreground/evidence | record playback status, update active task; no automatic block alone |
| Pause/buffer/seek | active linked session | split playback intervals; preserve session until explicit break/end/deadline |
| Linked verified lecture end | owner opted end-on-lecture, matching lecture/session | finish focus or suggest next task, release owned lease |
| User takes approved break / stop | current managed session | mark break/end, release only owned lease; never release independent session |
| Off-plan episode | valid explicit focus policy, high confidence, sustained 30 s, quiet hours allow | optional gentle reminder; default 10 min cooldown, max 3 per focus session, short TTL; no block |
| Task completed | source revision and planned ID | update outcome progress, suggest next task (never silently reschedule or change task status) |
| Plan updated | owner revision | recompute plan/state, cancel outdated intent; require separate user approval for changed focus profile |
| Engine startup | login, user settings | read current plan, show state/health, no automatic expired commands |
| End of day | local zone and explicit review | create daily report, no score enforcement |
| Device disconnected | transport/liveness lost | mark actual unavailable; stop renewals if not healthy; local lease expires |
| Owner revoke / emergency stop | authenticated owner / local phone | cancel outstanding apply, release or expire only LifeOS-owned lease |

Priority: local emergency/manual stop and revoke > expiry/reconciliation/cleanup > explicit current user intent > configured plan automation > passive notices. Resource-key serialization and generations prevent racing conflicting focus actions. Single mode for focus, latest coalesced for snapshot, bounded queue for durable events, limited concurrent independent read-only effects. No duplicate focus session by rapid clicks. Per-session rule state and context episode hysteresis; cooldown measured in monotonic elapsed in production. Preview rule impact; audit minimal decision IDs, rule version, reason code and timestamps; report failures without sensitive context. Make snooze, disable, manual pause and revoke immediate and visible.

## 7. Outbox and event handling
Atomic writer: validate/read current state -> evaluate against allowed live event (or durable decision worker processing committed events) -> update intent/version + decision receipt + outbox row -> commit -> ACK receipt -> notify dispatcher. If transaction fails no externally visible effect or successful ACK. Retry with same event ID and digest. Key = hash(owner, rule id/revision, causal event id, action index/type, target, session/revision); unique constraint. For explicit manual command use user request id/idempotency key with matching body. Example schema proposal for future migration (not replacing phase 4):
- integration_grants(id, peer, scopes, allowed_devices, revision, issued, expires/revoked_at)
- event_receipts(event_id, canonical_payload_hash, source, commit_sequence, receipt_result, retention_until)
- automation_rules(rule_id, revision, trigger_json, conditions_json, actions_json, consent_ref, policy, enabled)
- automation_decisions(decision_id, event_id, rule_id, rule_revision, evaluated_state_revision, result_code, created_at)
- desired_focus_sessions(session_id, owner, task/lecture_id, profile_id, state, revision, granted_policy_revision, start/deadline/end, reason)
- action_outbox(command_id, decision_id, target, scope, target_revision, immutable payload_digest, expires_at, state, attempt_count, retry_at, receipt)
- target_receipts(command_id, canonical_digest, result, target_revision, observed_at)
- device_latest_state(device_id, status, active_managed_session, last_confirmed, permission evidence, expiry)
Production migration needs STRICT constraints, indexes, version testing, FK/transaction semantics, collision handling, retention and privacy deletion respecting open command state. Prototype uses a separate SQLite schema; Phase 4 untouched.

External effects are NOT exactly-once in general. At-least-once delivery + idempotent receiver with durable receipt, or explicit uncertain failure when a non-idempotent effect cannot be safely retried. Desired-state messages (set managed profile on session/revision; release matching session) not toggles. Receiver writes receipt and local desired state transactionally; actual Android/Windows OS operation may be a second non-atomic step. Reconcile actual effects after restart before ACK applied; command receipt is not proof of continued applied state. For notifications use stable replacement tag if supported; if actual notification status uncertain and replacement unavailable, avoid repeating. New desired revisions supersede stale ones. No auto-dispatch of historical records. Per-action TTL and retry backoff, finite attempts, separate critical release lane. Expired pending start must not reappear after end/revoke. No high-rate backlog catchup of distractions. Audit status: pending, in_flight, applied/acknowledged, rejected, failed, cancelled, expired, uncertain. Status visible to user with separate desired/actual and freshness.

## 8. Shared focus state machine and Android lease
Proposed v1: idle -> requested -> pending_target -> active/partial/unavailable, then ended/revoked/expired. Core session lifetime bounded by explicit user-selected maximum; desktop work can proceed if mobile unavailable. Phone local state always authoritative for actual restriction. User starts once through Core or explicit delegated start UI; consent is separate for telemetry and focus controls. Core issues command indicating stable device/session/desired revision, profile key approved on device, expires_at, remaining lease duration and idempotency key. Android authenticates sender and target identity, confirms local consent and profile, session and revision, rejects unrelated/expired commands, checks conflicting independent ArrestMe session and local stop watermark. If a conflict, no takeover: report conflict. Restriction is an owner-approved temporary lease with emergency/calls and necessary apps kept available based on permission/profile. No arbitrary package installation or changing permissions. 
Lease proposal: maximum 120s, heartbeat/renew at about 30–45s only while explicit session valid, Core healthy and phone enrolled/connected; benchmark battery/reliability in Phase 8. Receiver uses local monotonic timer and clamps remaining TTL to known expiry, accounting for clock uncertainty; if unable to establish freshness do not start. Core and Android monotonic clocks cannot be directly compared. Release/end removes only LifeOS-owned lease and records closed session/revision tombstone. Local emergency stop invalidates that session; subsequent delayed starts/renewals ignored until genuinely new explicit start. A lease that expired is terminal for that LifeOS session; explicit new session needed. Reboot, revoke, local stop, clock/transport uncertainty => safe release/expiry for owned lease only, no modification of other restrictions. Local scheduler must recover expire/release if process pauses; Phase 8 verify actual OS limitations (background execution, reboot, permission loss). Never claim hard time guarantee before native tests. If phone offline show last-confirmed state age, never assume applied; after lease expiry show expired/unavailable based on confirmed evidence, not fabricated success.
Race example: apply S rev1 sent, owner stops S rev2, release S rev2 arrives first. Receiver stores terminal tombstone; delayed rev1 cannot reopen. If apply arrives before release, local TTL bounds exposure even if release lost. If applied then ACK lost, retry same immutable command ID returns recorded result without repeating state transition or extending TTL; then fetch actual fresh state. Core doesn't let late historical ACK undo end/revoke. Renew uses new command ID, valid current session and deadline. Phone emergency stop notifies Core when online; if ACK/reconnect delayed, subsequent same-session requests are rejected locally. A stale release never clears another session. Pending release is allowed after revoke via cleanup-only scope or local expiry; never grants new applies. Actual secure protocol, key lifecycle/rotation, clock calibration, signed/expiry envelopes, replay windows, source queues, capability pairing and native integration tests belong to Phase 8.

## 9. Snapshots for desktop and apps
Read-only per-role DailySnapshot projection (matching Phase 6):
```json
{
 "schema_version":1,
 "engine_epoch":"uuid-boot",
 "snapshot_seq":238,
 "as_of_ms":1796889600000,
 "local_date":"2026-12-10",
 "zone":"Africa/Cairo",
 "plan_revision":3,
 "plan_status":"in_progress",
 "active_goal":{"id":"outcome-id","label":"Lecture 4","status":"in_progress"},
 "next_task":{"id":"task-id","label":"Practice questions"},
 "study":{"aligned_ms":3600000,"target_ms":7200000,"coverage":0.92},
 "outcomes":{"completed":2,"planned":4},
 "score":{"status":"in_progress","value":null},
 "focus":{"session_id":"session-id","state":"active","phone_desired":"requested","phone_actual":"unavailable","last_confirmed_ms":null},
 "health":{"desktop":"available","browser":"available","student_tracker":"available","android":"unavailable"},
 "privacy":{"paused":false,"projection":"wallpaper-redacted"}
}
```
Fields illustrative, not live user stats. No raw windows/tabs, full paths or sensitive notes by default. Names/labels optional user-approved redaction; short label or generic "Study" when private. Snapshot contains no command authority. Render last confirmed snapshot with stale timestamp or blank private panel when Core disconnects; clear on lock/privacy/revocation (more details Phase 9); avoid inconsistent state by deriving from one revision/watermark. Wallpaper itself never needs DB access or a constantly running full browser. Snapshot coalescing; tray/manual UI subscribes to controls/status, separate from wallpaper renderer. Performance targets from Phase 3 (core idle CPU <1%, resident <100MB) remain unverified; event-driven architecture helps but native benchmark required.

## 10. Verification and implementation stages
A Python/SQLite synthetic reference model accompanies this report (automation.py / validate.py). It deliberately demonstrates one owner's one managed focus session, a simulated receiver and example off-plan reminder; no real phone or OS control; default-off consent. The sample uses a combined consent toggle only for test simplicity; production grants must be per action/target, separate notification and mobile consent. Ingest simulates authenticated role and live/historic labels; actual transport identity, complete schema validation, privacy sanitization, monotonic clock mapping, command signatures, target multi-device identity, conflict/profile enforcement, separate priority lanes and native effects are NOT implemented. The receiver uses injected shared deterministic seconds and an SQLite-modeled lease/receipt, not actual Android boot/background clock or system change. It ends a verified linked lecture by default in the demo; production must require end-on-lecture setting. Notification in same simulated receiver is a logical action-counter, not desktop notification. SnapshotRing models bounded lag recovery, not Tokio. Demo schema is separate and not a migration of Phase 4. Its event ordering and authorization assumptions are deliberately limited to trusted internal producer events; production must validate monotonic sequence and latest state at dispatch, ensure cancellation wins across in-flight commands where possible, model real network/OS effects and reconcile. Receipt/outbox test validates durability under clean database reopen, not real process power loss or multi-writer stress. The prototype stores all synthetic receipts, no retention sweeper or live scheduler. No claims of production readiness, measured battery/CPU/RAM, or exact human focus.

45 passing synthetic checks:
- Default disabled; explicit start; duplicate event and changed-payload conflict; source scope; live vs replay/backfill/reclass/stale/future; play and pause observations; linked end vs unrelated end.
- Stop cancels offline pending start; reorder tombstone; pending/receiver expiry; retry same command ID; duplicate not extending lease; expiry when offline; emergency stop prevents renew/reopen; valid renewal; revoke; closed session; deadline clamps TTL.
- Low/unknown/private/conflicting/quiet context; sustained threshold; cooldown and cap; notification idempotency; cancellation on session end/new context.
- Bounded retries uncertainty; receiver receipt conflict; release of other session does not clear current; durable event/outbox/receiver receipt through reopen; failed transaction doesn't receipt; lagged snapshot recovers; late ACK cannot undo stop; mismatched session; stale revision; stale-clock live stop; replayed stop suppressed.
Actual test log in bundle. Unit tests use simulated data only; no native code run on user's Windows or Android. 
Build order:
1. Rust protocol/shared event types, serde validation, Phase 4 writer interface, command/query endpoints, authorization and state revisions.
2. IPC + source grants + read-only Student Tracker adapter (main/preload + lifecycle) and browser read-only integration, conformance tests.
3. State projection/watch + subscription/gap resync + tray/health; manual focus intent; run standalone with no phone/control.
4. Durable rules/decisions/outbox and synthetic/real integration tests; manual opt-in and dry run, notifications with contextual cooldown. End-to-end stop/revoke/mutation race, crash between transaction and dispatch, reconnect, rule updates.
5. Phase 8 Android secure transport and local-owned lease adapter, telemetry coverage and energy profiling. Verify permissions, sleep/wake, lost ACK, reboot, offline expiry, stale/forged/duplicate commands, local stop, competing unrelated session.
6. Phase 9 desktop experience/smart wallpaper using read-only snapshots and monitor-aware layout. Pilot on owner's Windows 10 x64 HP ProBook Ryzen 5 3500U/16 GB and own phone; measure resource use with realistic traffic. Default all automation off until owner chooses rules and explicit profiles. 
Proposed acceptance: no duplicate action on retries/replay, stale command no effect, stop/revoke always prioritized, no automatic reactivation after local expiry, no cross-session release, task revisions consistent, safe unavailable/unknown states, no private data in renderer/logs, actual permission respected, no unbounded queues, no UI freeze; physical benchmarks and secure end-to-end integration still outstanding.

## 11. Primary references
- Tokio mpsc (bounded/backpressure): https://docs.rs/tokio/latest/tokio/sync/mpsc/
- Tokio watch (last value): https://docs.rs/tokio/latest/tokio/sync/watch/
- Tokio broadcast bounded lag: https://docs.rs/tokio/latest/tokio/sync/broadcast/
- Home Assistant automation concurrency modes: https://www.home-assistant.io/docs/automation/modes/
- AWS Prescriptive Guidance transactional outbox: https://docs.aws.amazon.com/prescriptive-guidance/latest/cloud-design-patterns/transactional-outbox.html
- Microsoft named-pipe security: https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights
- Chrome native messaging: https://developer.chrome.com/docs/extensions/develop/concepts/native-messaging
- Node.js net IPC: https://nodejs.org/api/net.html
- Electron security: https://www.electronjs.org/docs/latest/tutorial/security
- Phase 1–6 engineering documents and test fixtures.
- Existing owner GitHub repositories reviewed above (read-only source).
