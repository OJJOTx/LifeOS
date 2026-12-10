# LifeOS — Master Research & Development Plan
**Version:** 1.0 research baseline | **Date:** 10 December 2026 | **Owner:** personal LifeOS project

**Purpose:** consolidate the nine completed research phases into one coherent technical/product specification and build sequence. This document is the decision baseline for implementation; the original phase reports retain full findings, upstream links, nuances, and test evidence. Where earlier proposals differ, follow the reconciled decisions in this master. Version intentional changes in an ADR rather than silently changing the architecture. 

**Status:** research and reference validation complete, production implementation not started. The six existing validation packages have been independently rerun from fresh extracted archives: 282/282 reference checks passed, including actual Linux SQLite transaction/crash checks and loopback TLS tests. These are not production or native Windows/Android acceptance tests. Existing repositories were inspected read-only; no LifeOS repository, Windows service, Android pairing, or deployed application created in this work.

## 1. Product vision
LifeOS is a local-first personal operating layer for the owner's work and study environment. It tracks actual device activity, recognizes context, relates it to explicit daily intentions, reports evidence-aware progress and—with individual consent—coordinates existing applications. It is intended to reduce friction and help the owner decide what to do next, not measure personal worth, enforce productivity by score, infer human attention with certainty, or monitor others.

### Product objectives
- Lightweight Windows background engine (available while the owner is logged in), not dependent on GUI, Internet, paid cloud or another app always running.
- Observe active applications, session/power/input recency; distinguish activity evidence, inferred purpose, study exposure, actual completion and declared plan.
- Treat browser as a multifunctional application. Selected active-tab context enables domain/route/project-aware classification, never a fixed browser productivity category.
- Integrate Student Tracker (lecture player and tasks) as authoritative source of study content/progress. Avoid replacing its existing study functionality, while preserving the future lecture-oriented redesign.
- Connect the owner's ArrestMe Android application for independently consented usage sync and local focus management; mobile and laptop remain independently usable.
- Provide passive smart wallpaper, native tray controls, on-demand dashboard and optional opt-in automation.
- Keep personal history on local devices, respect deliberate pause/exclusion/deletion and show unknown/unavailable rather than fabricating “zero” or inferred activity.

### Known target environment
| Target | Research basis / qualification |
|---|---|
| HP ProBook 445R G6 | AMD Ryzen 5 3500U, Vega 8 integrated graphics; 16 GB dual-channel; previous Windows 10 Pro x64 22H2 report. Current OS, configured RAM speed, display resolution and battery conditions not live-verified. |
| Redmi Note 10S | User's own Android phone; Android 13/other ROM context known but current installed ROM and permissions unverified. ArrestMe source targetSdk/compileSdk 35, minSdk 26 at review. Profile actual phone and supported target API before shipping. |
| Student Tracker | Existing Electron 28/TypeScript/React/Zustand project, reviewed source; app version 1.0.6 at inspection, not verified installed release. |
| ArrestMe | Existing Kotlin/Room/OkHttp/Retrofit app, separate backend; existing session lifecycle/usage monitoring. |
Windows 10 Home/Pro 22H2 standard support ended 14 October 2025; ESU status unknown. Verify actual OS security support/patches at M0 before enabling LAN networking. Supported toolchain does not imply supported OS. Use maintained build CI and verify native runtime. Plan development with test hardware, no need to replace hardware or run an extra heavy model.

### Scope tiers
- **V0 reliable Windows core:** opt-in at login, foreground/presence/power capture, durable local history, status/health CLI and simple timeline, stop/pause. No GUI or Android required to prove accuracy.
- **V1 study operating layer:** browser + Student Tracker read-only semantic adapters, rules/canonical timeline, daily plan and evidence-aware analytics, tray, optional smart wallpaper, on-demand dashboard. Useful with no phone.
- **V2 connected ecosystem:** paired Android usage sync, explicit status/health and optionally owner-approved managed focus, resilient disconnect/stop/revoke. Optional remote network.
- **Later, needs evidence:** SCM service host only for boot/logged-out needs; remote store-and-forward encrypted relay, optional local AI-assisted categorization, more operating systems/devices, animated/interactive desktop widgets, deeper planner features. No mandatory cloud, no permanent LLM, no generalized plugin arbitrary execution, no attention biometrics, keylogging, clipboard/screen capture, browsing-history scraping, silent restrictions, or focus enforcement from score.

## 2. Research map and reconciled decisions
| Phase | Main evidence studied | Adopted result | Validation |
|---|---|---|---|
| 01 ActivityWatch | aw-watcher-window/afk/web, aw-client, aw-core, aw-server-rust, web queries and managers | independent streams, heartbeat compression, joins, SQLite, source lifecycle; independently implement instead of fork whole system | source inspection |
| 02 Windows | WinEvent, session/power APIs, SCM/Task Scheduler, IPC ACL | per-owner non-elevated at-login agent first; optional later service + interactive agent | design; physical tests pending |
| 03 stack | Rust/.NET/Go support and native APIs, upstream Rust manifests, resource tradeoffs | Rust stable MSVC, Tokio, rusqlite, Windows bindings, separate optional UI | design; benchmark pending |
| 04 events/data | timestamp/interval schema, WAL, idempotent ingest, SQLite triggers and consistency | append/extend compressed spans per stream generation, durable batch receipts, single writer | 21/21 |
| 05 context/browser | browser extension and native messaging; explicit semantic mapping, temporal fusion | tab-level understanding, domain-first privacy, deterministic context and explainability | 42/42 |
| 06 analytics | planned outcomes, progress, coverage, activity exposure vs outcomes | evidence-qualified scope, optional plan execution score, ranges/withheld | 41/41 |
| 07 automation/integrations | existing Student Tracker and ArrestMe/backend, event modes, outbox | typed facts/commands/projections, allowlisted opt-in rules, bounded idempotent effects, leases | 45/45 |
| 08 sync | Android APIs, ActivityWatch aw-sync, Syncthing, Tailscale, TLS | local-first ordered phone spool, paired mTLS, optional VPN, history vs live control separate | 67/67 |
| 09 desktop | IDesktopWallpaper, WIC, DirectWrite, Rainmeter/Lively, tray | generated PNG snapshots, native tray, optional separate dashboard, public-safe display | 66/66 |
**Total: 282 reference checks rerun from six archived validation packages; these include related/reused fixture tests, not 282 independent proof obligations.**

### Architecture decision records (ADR baseline)
| ID | Decision | Rationale / rejected alternative |
|---|---|---|
| ADR-01 | At-login native agent is initial physical host; Rust core separate logical module | Windows services are Session 0, can't observe real owner desktop. “Always running” means while owner logged in and enabled. Optional SCM later, no LocalSystem by default. |
| ADR-02 | Rust MSVC x64 + Tokio + windows-rs + rusqlite | Low-footprint design candidate, memory/concurrency safety, direct Win32. .NET/Go viable alternatives, not rejected on unsupported performance claim; native pilot determines suitability. |
| ADR-03 | SQLite durable evidence, one writer, local WAL | No server/database daemon, no direct GUI or integration writes. Verify actual bundled patched SQLite version including WAL-reset fix (>=3.51.3 or vetted patched backport; maintained current version preferred). |
| ADR-04 | Stream-specific epochs and monotonic offsets mapped to UTC | Do not merge across boundary or invent history; sequence/receipt separate from timestamps. |
| ADR-05 | Typed named pipe, browser Native Messaging | Phase 3 possible loopback HTTP fallback superseded by Phase 5/7 default. No broad localhost HTTP or wildcard CORS; if necessary explicit scope/auth. LAN server separate only in mobile opt-in. |
| ADR-06 | Browser category derived from selected tab bound to OS foreground | Generic unknown browser when extension absent/private/ambiguous; no global “productive/distraction” browser category. |
| ADR-07 | Rules + authorized app semantics before AI | Explainable, fast, correctable; no always-on LLM, no remote transfer of private metadata. |
| ADR-08 | Optional evidence-aware plan evaluation | Weights/coverage proposed editable, not approved/calibrated. No final live score, no grading full day without scope, no score enforcement. |
| ADR-09 | Durable outbox and idempotent desired-state effects | At-least-once delivery, not exact-once external effects; no historic/reclassified events trigger actions. |
| ADR-10 | Mobile direct private LAN mTLS, optional Tailscale | Local data, no public port/cloud dependence; no promise VPN works if laptop asleep. Phone queued offline; optional encrypted mailbox future. |
| ADR-11 | Mobile restriction lease independent of other ArrestMe sessions | Explicit local grant/arm; fresh nonce and short remaining lease based on receiver monotonic time; manual stop/revoke/deadline wins, no auto reopen after stop/reboot. |
| ADR-12 | Native still wallpaper updated by meaningful state | No hidden browser/video renderer; no sensitive detail in OS cache; per-monitor explicit reversible ownership. Tray actual controls; dashboard on-demand. |
| ADR-13 | Source app owns content, Core owns plans, receiver owns actual state | No circular writes, duplicate XP/timers/completion or partner-session takeover. |
| ADR-14 | Observability, retention, deletion and authorization are release gates, not optional polish | Do not accept plaintext secret, raw excluded payload or unbounded queue, no silent loss/resurrection. |
| ADR-15 | Keep source/reference evidence separate from production | Python packages are reference implementations and tests, not deployable engine. Implement in Rust/Kotlin/TS and port fixtures with native conformance/security tests. |

## 3. System architecture
Logical flow: Windows foreground/presence/power/session adapter, Browser Companion, Student Tracker app adapter, Android source -> authenticated ingestion -> typed stream validation -> compressed SQLite evidence and durable receipt -> versioned context fusion -> plan/analytics projection -> automation evaluator/outbox and read-only subscriptions -> tray, wallpaper, dashboard, Android status. Core persists only necessary source spans/markers and transition/decision receipts, not a second permanent copy of every event on internal bus.

MVP physical composition:
- LifeOS.Agent.exe owns one Core and SQLite writer; dedicated Win32 message loop (hidden top-level HWND; not message-only for broadcasts) + bounded events, async Tokio worker, blocking DB worker, query-only readers if needed.
- LifeOS.CLI.exe or built-in subcommands uses authenticated pipe: health, capture current/history, pause/resume/stop, diagnostics. Small native tray inside agent. No permanent WebView, other language process, external database broker.
- Rust Native Messaging host per supported browser, lightweight process only when browser uses it; validates extension identity and forwards narrow observation protocol.
- Existing Student Tracker Electron main bridges typed pipe; renderer uses narrow validated preload methods. Existing ArrestMe Kotlin uses scoped independent HTTPS client, local Room outbox; no rewrite or cloud partner authority.
- Dashboard separate Tauri (TS/React optional as developer familiar); no auto startup unless owner chooses. 
- Optional later LifeOS.Service.exe low-privilege SCM/service SID and restricted data path, owner login agent still collects. Do not promote until need for logged-out sync or boot tasks demonstrated; stop/migrate/backup one writer, explicit installation and owner authorization. Correct SCM STOP/SHUTDOWN recovery, no watchdog that defeats deliberate stop. 

### Authority and boundaries
| Domain | Owner |
|---|---|
| OS/app/browser/Android usage observations | respective enrolled collector; immutable sanitized source spans |
| Lecture/course IDs, playback, completion, tasks | Student Tracker; explicit source revisions |
| Daily plan, priorities, scope, policy and analytics | LifeOS Core (per user) |
| Shared focus desired intent | Core when explicitly started & authorized |
| Actual managed mobile focus state | ArrestMe locally, authority for stop, conflict and permissions |
| Wallpaper rendering/config | user-controlled desktop agent; read-only snapshot |
| Access/consent | owner via per-app/target grant, paired phone also locally authorizes |
All apps independently function offline; reconcile state and provenance on reconnect. Commands vs facts/query/snapshot are different message types. Backfilled actions never re-executed. No administrative control via telemetry, no secrets in JSON/logs/settings.

### Proposed repository structure
    lifeos/
      Cargo.toml, Cargo.lock, rust-toolchain.toml
      crates/
        lifeos-contracts/       typed DTOs, versions, schemas, errors
        lifeos-core/            state, timeline, context, plan, analytics, automation
        lifeos-storage/         SQLite migrations, writer, receipts, indexes, backup
        lifeos-windows/         Win32 FFI, session/power/presence/foreground
        lifeos-ipc/             local ACL-scoped pipe/auth/client
        lifeos-sync/            separate mobile TLS/routes/pairing, later
        lifeos-desktop/         tray, wallpaper, user session lifecycle
      apps/
        lifeos-agent/           normal-user executable
        lifeos-cli/             manual control/status/debug
        lifeos-native-host/     browser bridge
        lifeos-dashboard/       separate on-demand GUI (later)
        lifeos-service/         deferred
      integrations/
        browser/                Chromium/Chrome/Edge TS; Firefox later
        student-tracker/        contract/examples; actual changes in existing repo
        android/                contract/examples; actual changes in ArrestMe repo
      tests/fixtures/          synthetic, versioned reference traces
      tests/windows/           native scenarios
      tests/integration/       end-to-end fault/permission cases
      docs/adr/                decisions + protocol + deployment
Keep crates cohesive; no premature microservices. Shared language-neutral schema/examples, conformance tests across Rust/TS/Kotlin; adapter code in appropriate existing projects. Use locked dependencies, reproducible builds, cargo fmt/clippy/test, audit/deny/license notices, CI on maintained Windows and portable logic Linux, minimal feature flags, localized reviewed unsafe FFI. No repo created for this document; implementation can create new LifeOS repo with user's preferred hosting/visibility.

## 4. Windows native activity engine (Phases 1–3)
### Collection strategy
ActivityWatch source uses 1s foreground polling, Win32 process lookup, input last recency, heartbeat merge and independent buckets. Adapt with event-driven foreground changes + reconciliation rather than sample-only. SetWinEventHook out-of-context FOREGROUND + relevant title events, dedicated message loop; callback captures timestamp/source and bounded queue, never block on DB/network/process resolution. Resolve HWND via GetWindowThreadProcessId, process image minimal rights, cache by PID + creation time, handle UWP ApplicationFrameHost/unknown/access denied without escalation. Windows title capture off by default for browser; optional user-approved sanitized non-browser titles only. No contents, clipboard or keystrokes. Callback data can be missed; poll to reconcile and record uncertainty. 
- GetLastInputInfo + tick wrap-safe mapping. Last-input recency separate from app foreground/engagement; initial 180s threshold, 5s idle poll. No input reading from other Windows sessions. 
- WTSRegisterSessionNotification THIS_SESSION, WTSInfoEx initial+reconcile, lock/unlock/logoff/session switch, WM_POWERBROADCAST sleep/resume, WM_QUERYENDSESSION vs confirmed end. Unknown on failed initial query. Lock/suspend/pause/disconnect closes spans and prevents attribution; don't backdate sleep, don't capture another user. GetTickCount64 and QueryUnbiasedInterruptTime help detect elapsed/sleep boundaries; monotonic per boot+gen mapped UTC, rotate on clock jump.
- Poll foreground initially 2s typical while available (test 1/2/5), immediate transitions, up to 10s steady-state durable checkpoints. Native estimates only; browser alarms and Android background are different precision envelopes. Hard gaps explicitly unavailable.
- Startup opt-in Task Scheduler per-user logon task, non-elevated, singleton owner DB and session mutex; controlled crash restart/backoff, no intentional-stop restart. No admin requirement or autorun hidden from user. Graceful bounded drain/DB flush, intentional quit stops, crash leaves unknown tail. Per-user data directory %LOCALAPPDATA%/LifeOS, ACL restrictive. Redacted rotated logs, health errors/queue/drops/last commit, no indefinite spin or sleep prevention.
- IPC local framed protocol u32 length + UTF-8 serde JSON, versioned; explicit Windows DACL owner SID/approved service identity, reject remote pipe clients, verify actual caller session/token/device and app grant; ACL alone insufficient among same-user apps. Scoped methods; no arbitrary file write or shell commands. Optional service credentials separate and not blanket machine DPAPI. Size/rate/time limits, local role authorization, errors not leaking content. 
### Stack
Rust edition 2024 stable x86_64-pc-windows-msvc pinned at implementation; windows/windows-sys, Tokio with lean runtime/checkpoint worker, serde/json, UUID + chrono, rusqlite bundled/backup, regex compiled, tracing redacted, thiserror/anyhow. Windows native APIs through safe wrappers. CLI clap optional. Axum/rustls/TLS only for separate mobile group. Tauri2 dashboard candidate; keep UI separate. User's Windows 10 security support and WebView2/toolchain compatibility explicitly verify.

## 5. Persistent evidence and contracts (Phase 4)
### Storage model
Use companion schema 001_initial.sql as reviewed initial NEW database fixture. Eight STRICT tables: devices, streams, generations, intervals, event_markers, ingest_receipts, activity_overrides, settings. Later migrations add plans/outcomes, grants/receipts, rule revisions, decision/outbox, snapshots/cache only when justified; reference demo schemas separate, not directly merge migrations. Validate actual bundled SQLite (WAL-reset fix and current security), foreign_keys ON each conn, synchronous FULL writer, one writer with bounded short tx, query-only bounded reader, busy timeout ~3–5s tune, WAL local filesystem only. Index stream/time and receipt time; benchmark queries before extra indexes/cache. 
- Stable device UUID (not MAC/user email); logical stream (device + source key/kind), generation per boot/source continuity/privacy boundary and clock basis (monotonic or reported_utc), UTC anchor integer ms; half-open offset spans [start,end). UTC derived anchor + monotone elapsed; local dates in IANA Africa/Cairo inc DST. Never compare monotonic across device/boots, never merge past privacy, lock, sleep, generation, discontinuity. 
- Span coverage observed, estimated (reason), unknown, redacted, unavailable. Gaps contain no subject/state/private payload. Observation starts at valid evidence, confirmed time extends based on bounded evidence; no indefinite extrapolation after crash. State/subject/schema/payload verified; stable semantic fields equality for compression, dynamic progress markers separate. Unknown/estimated explicitly labeled.
- Point event markers (seek/progress/task/session change) not duration. Store normalized rule-independent raw evidence (already privacy redacted). Overrides are separate interpretation/mapping, not raw interval mutation or invented duration. Original actual-source identity only if relevant permitted. 
- Local native checkpoint candidate 10s, transition flush promptly, no raw 1s poll table. Extend compatible last interval within open gen; append new state/gap at previous cursor. Guards validate contiguous append/extension and UTC mapping, one open gen per stream, last sequence immutability. Clock regressions may overlap UTC projections: preserve epochs and ambiguity.
### Batch protocol
Version, generation_id, sequence >=1, batch_id UUID, spans and markers (max 512 items), bounded typed payload (8KiB each) + transport limit candidate 256KiB; fields validated before persistence, source identity from auth. ACK includes exact ID/seq and committed offset. Algorithm:
1. Validate grant and semantic/privacy rules; canonical sanitized payload digest, not authentication. Begin transaction.
2. Known same generation/seq/ID/digest -> return original commit receipt; different content conflict. Seq > expected -> return expected; pruned prior seq reject stale; new data closed generation reject.
3. Append/extend spans, markers and cursor in one transaction; add receipt, advance seq, COMMIT then ACK. Crash before commit rollback; crash after commit before ACK retry exact content safely.
4. Producer durable spool for separate process/device; prune only exact success ACK. Bound spools/queues, report loss as explicit coverage gaps, stop on disk failure without unbounded memory. Local writer same domain interface. Do not replay raw excluded fields.
5. Close old generation at last confirmed coverage before new; noncontiguous unavailable tail explicit, no skip-and-guess.
Canonicalization must be cross-language exact (select RFC8785 or canonical wire protocol with safe integer constraints), Python fixture serialization not complete conformance. Cross-device operation layer in section 9 preserves order across generations.

### Queries, backup and deletion
Queries time range and stream scope with cursor/paging; overlapping half-open filter then clip bounds; do not sum all streams. Canonical person-level fusion per section 6. Prefer derive/cache only when measured, version key includes scope/day/zone/source watermark/plan/rule revisions and deletion. No arbitrary SQL from UI. 
Use SQLite online backup API, not main WAL file copy; integrity/FK check migration/restore; local backup daily when awake/idle optional proposal 7 rotating, before migration. Config detail retention e.g. 365 days user chooses; receipts >= retry horizon, local 7 days candidate, mobile policy revisit; durable cursor/epoch fences maintained after retention. Partial date/interval deletion requires controlled split/rebuild preserving valid portions/cursor + tombstone, invalidate projections/backup/export per user. Demo supports only subset deletion. No promised forensic erase on SSD/WAL/backups. Secrets Windows DPAPI/CNG or appropriate credential store, not events/settings. ACL user-only, optional at-rest encryption decide threat model/backup; don't claim existing encryption or security audit.

## 6. Context intelligence and browser (Phase 5)
### Browser mechanism — user requirement
Browser Companion first-class TypeScript WebExtension Chrome/Edge first (Firefox later) + native messaging host exact allowed extension IDs -> scoped Windows pipe. tabs/windows APIs selected active tab, onActivated/onUpdated/focus change/onRemoved, snapshot on startup/reconnect/OS foreground, MV3 worker suspension handled by persisted sanitized queue and new generation if continuity unknown, 60s alarm best-effort with candidate 90s stale bound only if qualified; no always-on worker hack. 
- Browser window/tab IDs aren't native HWND. Match family + uniquely recently focused candidate profile/window plus OS foreground and time overlap. Fresh snapshot on browser entry; multiple profile ambiguity/stale/absent -> generic browser unknown intent. Background tabs and browser outside OS foreground don't add person-level time. 
- tabs metadata/storage/alarms/nativeMessaging permissions as needed; optional host+scripting only explicitly approved media sites; no history/cookies/page bodies/passwords/screenshots/conversations, no broad all-URLs content injection, no DevTools debug port. incognito not_allowed where supported, defensive private/excluded filtering and boundary, OS browser title disabled by default to avoid private leak. Domain-first normalized via URL parser; exact host/subdomain boundary/IDNA; strip credentials/query/fragment/private path; safe allowlisted route/resource key (e.g. youtube.shorts); optional approved alias/title. Payload v2 decoder upgrade required beyond Phase 4 generic schema; not merely accept arbitrary JSON.
- On approved media sites observe playing/pause/waiting/seeking/ended/rate/progress/visibility; progress not seek, audio alone not study; match foreground media context, corroborated real progress. Student Tracker emits stronger direct semantics. 
### Semantics
Category/style indicates content, project key optional, engagement independent, alignment against declared plan only. Example taxonomy study.lecture/reading/practice/revision/research, development.coding/resources/project/design/docs, communication, admin, entertainment.short_form/gaming/video, media.video generic, digital.ai_assistant/document/browser. Unknown/mixed/private/unavailable separate coverage/attribution states. Example YouTube unknown video = media.video, Shorts = format short_form (not automatically distraction), approved course mapping + valid progress = study.lecture, GitHub generic development.resources without project assumption, ChatGPT unknown purpose unless explicit approved mapping, PDF generic with optional course mapping, VS Code coding not automatically productive.
- Engagement: interactive_evidence (recent input sample), recent_input with known input boundary (<180s threshold), passive_supported (awaken/unlocked/foreground bound media and advancing visible playback), idle_unverified, unknown, unavailable/private, self_reported independent. Offline reading/manual study not automatic AFK penalty; user can attest voluntarily, not observation. 
- Alignment: aligned, unplanned, unknown, explicitly planned break, off_plan_candidate only explicit active focus rule + recognized blocked category and sustained >=30s, conflict, not_attributed/no plan not_evaluated. Confidence ordinal high/medium/low/unknown not probability; source/provenance and rule revision. Action reminder Phase 7 stricter high confidence, not medium, no private/unknown/conflict. 
- Deterministic precedence: availability/privacy first > explicit labeled override (not adding time) > verified direct app semantics matched surface > approved resource/project > safe route > domain > app > unknown. User explicit priority/specificity, equal conflicting wins abstain; explain why classified. Version rule data, validate allowed fields, compile safe patterns, no arbitrary script/rule executes OS commands. User corrections affect derived classification, never retroactive acts.
### Canonical interval fusion
Intersect device foreground with valid power/session and input/semantic evidence; browser enrichment only matching OS browser, lecture exposure not automatically learning; Android raw foreground not input attention. Split by all boundaries and select known eligible context. Retain parallel device breakdown; incompatible simultaneously qualified contexts -> conflict/mixed and unknown for score; person-level time union (not sum). Example desktop lecture 30m overlapping phone 15m = 30m elapsed device-use union, not 45m. Unknown availability can't assume active. Hard gaps cannot flood or infer across. Versioned classification output with source IDs/reason/confidence/rule/plan provenance, corrected time labels separate.

## 7. Planning, study analytics and score (Phase 6)
### Explicit daily plan
Core owns plan revisions, stable namespaced task/lecture outcome references from source, declared focus windows and approved breaks, target study minutes, optional weighted outcomes and score settings. Freeze plan/revision before scoring, edits prospective with reason/explicit review, no silent retroactive task removal or gap→break. Local date/timezone incl DST. Scheduled focus scope is union windows minus breaks. Flexible day progress raw; choose explicit evaluation scope or outcome-only plan before score, not every awake hour. Rest/no plan no score. Manual self-reported approved inclusion separate, union with existing evidence and preserve provenance; never manufacture observed attendance, conflict unresolved remains unknown. 
### Measurement layers
Observed device use, person evidence union, study category exposure, verified media playback wall-time, unique content-time union, task/lecture completion provenance, declared aligned time, known off-plan and unknown, break and recovery, weekly trends with same scope/policy. 
Student Tracker 2x speed 60m content in 30m wall playback; repeated content doesn't inflate unique coverage; seek to end adds no coverage; completion source/explicit manual completion distinct from playback and comprehension. Practice correctness/attempt counts from actual source, not time assumptions. Focus bouts same project across app switches, break/unknown/new project interrupts; off-plan episodes counted once after sustained rule, recovery censored by gaps. 
### Optional LifeOS Plan Execution Score (0–100)
Not scientific measure of attention, intelligence, knowledge or self-worth. Initial configurable weights: planned outcomes W_o=50%, target attainment W_t=30%, focus alignment W_a=20%. Select applicable weights at plan creation; freeze sum 100, no hidden redistribution due missing data. Outcome-only optional W_o=100 if chosen. Current day progress only, final after closure/selected revision; score hidden by default on wallpaper. 
Within finalized net focus scope S = A+N+U: A evidence-qualified aligned; N known unplanned/off-plan; U unknown/conflict/private/unattributed/low confidence. Coverage C=(A+N)/S. S>0 and target T>0 valid against scope.
- Outcome lower = known sum(w_i*p_i)/total weight, upper = (known credit + unknown weight)/total. Known incomplete progress 0; missing null, not same.
- Attainment lower = min(1,A/T), upper=min(1,(A+U)/T). 
- Alignment lower=A/S, upper=(A+U)/S. Known-time alignment A/(A+N) separate.
- Composite lower/upper weighted sum of component bounds. Gate: every active component >=80% applicable coverage candidate; otherwise withhold and explain evidence, don't grade failure. Exact only when all active bounds coincide, else range (logical bounds, not statistical confidence). Rest/no plan/not_scored/in_progress/insufficient_evidence/range/complete statuses. No bonus beyond time goal, no punitive score or forced work.
Example tested S=T=120min; A=90,N=30,U=0, outcome=.8 -> 77.5. A=90,N=10,U=20 coverage 83.3% -> 77.5–85.83. A=60,N=0,U=60 gate withheld. Actual user's weights and targets not approved; choose during pilot. 
Plan tables proposed daily_plans, plan_revisions, plan_windows, plan_outcomes, outcome_status_events, summary cache later. Immutable source revision/status marker idempotent and plan expected-revision compare-and-set; transactional plan update. 
Snapshot projection version/as-of/epoch/seq/day/zone/plan revision and status, active goal, next task, study aligned/target/coverage, outcomes, score status/value/range, focus desired/actual/stale, health and privacy. Redacted roles differ; renderer no command scope.

## 8. Integration event bus and automation (Phase 7)
### Data flow and API
Internal bounded Tokio mpsc critical inputs to writer (separate priority stop/revoke lane), watch latest snapshot, broadcast bounded ephemeral facts with sequence/lag resync. Do not rely on broadcast for durable effects. Committed state transition facts distinct from high-frequency telemetry. Schema version/event UUID/type/source/device/session/time/commit seq/origin/correlation and causation. Server assigns actual source and origin (live, replay, backfill, reclass). Deduplicate/conflict, use versioned allowed facts (activity.changed, browser.context_changed, lecture.playing/paused/ended/completed, task.completed, focus lease/status, plan.updated, context.off_plan/cancel, device.status, analytics.updated). On lag/epoch change request atomic initial snapshot plus compatible deltas. Ack after commit; old events cannot trigger commands. 
Pipe methods proposed Hello, GetEngineHealth, GetSnapshot, Subscribe, GetTimeline/GetDailyStats, OpenGeneration/PublishBatch/CloseGeneration, PublishLectureStatus/PublishTaskStatus, SetActivityOverride, UpdatePlan expected revision, RequestFocusSession/EndFocusSession (owner scope), ReportFocusStatus, SetRule/Disable/Revocation, Export/Delete (owner and explicit scope). Typed errors and bounded frame. Client role permissions (collectors write own stream only, wallpaper read-only redacted, dashboard/CLI owner specific capability). Avoid raw multi-purpose IPC/token or secrets in Electron renderer.
### Existing Student Tracker adapter
Reviewed files src/types/session.ts, stores/sessionStore, taskStore, focusStore, VideoPlayer component, electron main/preload. Reuse Electron main Node net Windows pipe, contextIsolation true/nodeIntegration false, sender/payload validation; narrow preload methods. Stable UUID per lecture/video/task, migrate session naming carefully; do not expose full filesystem path, title notes/marks without explicit permitted alias. Playback events playing/pause/waiting/seek/rate/ended/visibility+monotonic duration & content coverage; existing cumulative watchTime insufficient for unique content/wall time. Keep completion/manual provenance, task todo/in-progress/done and source revision; no duplicate XP. Core owns plan and shared focus intent only; standalone app focus timer remains independent offline, synchronize on explicit connected session not competing timer.
### Existing ArrestMe adapter
Reviewed Kotlin SessionModels/SessionController (state, monotonic, emergencyStop), UsageMonitor (transitions+UsageStats reconciliation confidence), CloudCommandCoordinator and backend docs/API.md (command seq/poll/ACK/idempotency), Room v2, Retrofit API. Reuse delivery and lifecycle patterns, separate LifeOS-owned managed session and local grant. No changes to self/partner/mutual restrictions, delegated authority or existing cloud. Mobile actual state via status/receipt, permission and local stop authoritative.
### Rules
Trigger -> condition -> typed action with owner consent, target scopes, rule ID/revision, cooldown, cap, priority, execution mode and short TTL. Disabled default, preview/dry-run and audit. Live explicit focus start may request approved phone profile only if paired locally authorized; lecture play alone never starts block. End linked verified lecture only if owner opts end-on-lecture, pause/buffer/seek not automatically end. Break/stop/manual revoke release only owned lease. Task complete updates plan outcome/suggest next, no silent task edits. Gentle off-plan reminder only explicit focus plan/high certainty >=30s, not private/conflict/unknown, quiet hours and current context; candidate cooldown 10min max 3 per focus session. End-of-day review/startup snapshot, disconnect unavailable. No score-based enforcement or arbitrary shell/webhook. 
### Reliable effects
Current commit -> evaluate eligible fresh fact + scope/plan/rule state -> transactionally persist decision and outbox -> commit -> dispatch revalidate current authorization/session/revision/expiry/context -> idempotent receiver receipt + actual reconciliation. Key stable rule/revision+causal event+action index+target+session/revision; exact retry same semantics, conflict reject. Commands desired state (apply named LifeOS profile/renew/release matching session), not toggles. At-least-once delivery; external effect not atomically in SQLite, uncertain ACK via query actual; safe retry only, finite backoff. Notification stable replacement tag where supported, avoid unsafe duplicates. Priority local manual stop/revoke > expiry/cleanup > owner plan > reminders. Serialize conflicting actions by target; no infinite loops (causation, allowed trigger, bounded chain). Historical analytics/reclassification no actions. Status pending/inflight/applied/rejected/expired/revoked/uncertain, display desired vs actual separately. Outbox cancellation/revocation terminal watermark, late ACK can't undo stop. 

## 9. Paired Android synchronization (Phase 8)
### Connectivity and trust
Laptop authoritative analytics; phone local independent Room capture/outbox. Start normal-user opt-in separate HTTPS endpoint private interface and narrow firewall private subnet/app/port, no public port/UPnP or admin pipe over LAN. Manual route from QR then optional NSD mDNS (opaque ID, not trust); test Android local-network permission/target SDK, AP isolation, VPN/firewall/address change. Optional Tailscale with strict ACL reachability when both endpoints reachable; application mTLS still required. Forwarding relay does not make off laptop available; future encrypted mailbox only if need, telemetry commit ACK only from Core, no queued historical focus.
- TLS1.3 with standard certificate validation, expected stable logical DNS SAN separate from network route, per-install trust root scoped to LifeOS client, both certificates, no trust-all/hostname bypass, early data disabled for replay safety. No fallback insecure network. Local QR high-entropy one-use 2min invite plus full CA fingerprint/SAN+route; verify root and standard server TLS before token/CSR; phone key in Android Keystore via standard PKI signed CSR, explicit confirmation of exact device/key and scoped grants on both sides; atomically consume invitation, issue client cert only after approval; expiry, cancel, attempts, pending-reconcile. Windows CA/server keys protected under owner CNG/DPAPI/ACL. No cert secrets in URL/log or shared system CA. Verify certificate identity plus active registry grant every request, invalidate open sessions/revoke, rotation and loss/re-enroll new epoch. Actual QR/CSR/Keystore integration and adversarial testing required; lab TLS+enrollment state separate.
- Separate grants usage:write, snapshot:read, focus:receive for approved local profile, focus:status; independently opt-in and revoke. Phone and desktop both owners, device scopes only. Laptop offline no actual control. Key expiry/OS compromise limitations clear. 
### Sync protocol
Dedicated typed HTTPS endpoints enroll-only claim/confirm, hello version/epoch/grant/cursor, sync/operation and status, snapshot, live/status, focus/poll and receipt, time/sample. Narrow frame, deadlines, one history in-flight per peer + priority control lane, finite backoff+jitter. No authorized broad access to actual pipe or DB.
- Room atomic sanitized capture/cursor/ordered outbox; independent monotonically increasing operation seq across source generations per enrolled epoch; open/append_batch/close in order. Operation UUID/hash/epoch/revision+per-gen batch sequence. Core auth/epoch/current scope then Phase4 writer mutation + operation receipt+cursor in same commit. Lost ACK exact retry; modified payload conflict; NACK expected missing seq, no out-of-order generation open. Sender verifies exact receipt before prune. History server origin backfill no actions. Separate live freshness, no pretending late historical device available. 
- Queue proposed 2k ops /32MiB or 7d window; payload 256KiB/512 spans; tune. Full/aged-out/corrupt spool preserves known data, explicit gap + new epoch barrier/controlled recovery, not silent discard. Source retention limits; receipt expiry fence. Revoke/purge invalidates epoch and closes, old outbox cannot resurrect purged data, new epoch enroll; local offline phone erase not immediately guaranteed. Narrow date-range purge and queue recovery require implementation.
### Android collection
Use existing authorized usage history (UsageStatsManager queryEvents, permission grant, few days retention; locked user unavailable). Normal all-day best-effort history collection on app/open/eligible WorkManager, periodic min 15min/inexact Doze; no constant radio polling/always-on UI. Permission loss, killed app/expired history explicit unknown. Reconstruct events with source provenance, bounded overlap/dedupe including same timestamp multiplicity, no infer sole focus with multiwindow/PiP; monotonic direct vs reported UTC history distinct. Capture package key only permitted, filter exclusions locally before store, no accessibility text/screens/notification content. 
Explicit active focus mode: native appropriate permitted visible Foreground Service only if platform/service rules validated, no hidden service/background start bypass/root. Android 12+ start restrictions/Doze delay; if not reachable owner brings app forward; optional FCM later user-visible appropriate notifications, never authority. Phase8 design Android SDK 35 actual source, test current phone and Android 17 target local network changes. 
### Safe live focus
Current session + own grant + phone local arm and profile + no conflicting unrelated session. Phone requests nonce with its elapsedRealtime monotonic time; Core returns current desired ID/rev/target/grant/epoch and nonce-bound remaining lease; no stale queued start. Receiver subtract full poll age from capped remaining TTL, reject nonce reused/unknown/stale (candidate max age 15s) and ended/revoked/stale rev/session, nonce age not wall clock. TTL cap 120s, recommend renew 30–45s while running health/user-authorized, separately bounded session deadline. No cross-device monotonic comparison. Duplicate command no extension, renew new ID. Every local enforcement decision checks expiry; local manual stop invalidates nonce+session tombstone, local disarm, explicit new session/rearm after stop/boot; release only matching owned session. Permission/kill/Doze/suspend/expiry/reboot native validation must prove safety; no persistent OS restriction beyond process without demonstrated release, if not proven leave read-only. Offline remote revoke cannot instantly release, own lease expiry/local stop; cached ACK is earlier handling not current actual. Nonce-bound TLS and actual grant per request. Clock sample indicative only (NTP-style offset/delay with uncertainty and clock jump), no retroactive correction or setting clocks. 

## 10. Smart wallpaper and desktop (Phase 9)
Recommend native generated still image: Direct2D/DirectWrite/WIC bitmap or profiled CPU renderer, IDesktopWallpaper::SetWallpaper per attached selected monitor (supported Windows 8+ API), native user-session COM; no undocumented WorkerW shell injection or permanent animated WebView. Consult Rainmeter/Lively mechanisms, not copy UI/code. Native tray via Shell_NotifyIcon and Explorer taskbar recreation; separate Tauri dashboard. 
- Public-safe snapshot only. Explicit allow display of aggregates (even metrics can be personal), generic labels by default or owner-approved safe alias (not semantic PII detector), score hidden default, raw personal titles/browser URLs/notes/device package/filenames never enter wallpaper. Data as-of timestamp and last reported status not live guarantee. 
- Wide, compact portrait and minimal adaptive templates, blank reserved 25% configurable icon zone, monitor work area incl taskbar, negative monitor offsets/physical size/DPI, test actual 1366/1920 (screen not assumed). Modes daily/focus/break/review/rest/no plan/privacy/disconnected, unknown not zero. Sample design Midnight/Paper, 4 previews in reference bundle. Display study time/goal+coverage, outcomes, max 3 priorities, optional final score/range, source status. 
- Render on meaningful visible digest+layout, min 60s normal and coalesced, no heartbeat-only churn, optional fullscreen suppress; priority lock/privacy/offline/disable bypass. Native snapshot expiry 180s from as-of candidate and monotonic freshness, resync after unlock, invalidate old render before apply. No high-frequency frame loop. Generate bounded atomic staged image unique owned path, verify and apply only selected monitor, journal original compatibility/ownership; restore original ONLY if still owned, external user change relinquishes, no overrides if ambiguous cache/slideshow/span/policy or original missing. Test actual COM/readback/races. Windows might cache wallpaper; neutral replace best effort, never promise prior image erased. 
- Tray Open Today, focus start/end, break, pause/resume capture vs hide display separate, devices, settings, explicit exit; actual pending vs confirmed status; no fake buttons in static image. Dashboard pages Today, Timeline, Plan, Insights, Automations, Devices, Settings; bounded read-only queries plus scoped explicit mutations, accessibility/RTL and keyboard controls; no raw DB. 
- First-run progressive setup: consent/start selected local capture, inspect evidence, plan, optional browser+Student Tracker, preview/enable wallpaper, Android telemetry pair, opt-in focus only after safety. 
Native UI and hardware not implemented. Python renderer sample+tests, image creation only (did not change Windows). 1920×1080 median ~56.4ms render+encode original Linux microbench, not real native Shell or hardware.

## 11. Main defaults, configuration and invariants
All values are candidate starting parameters, NOT approved personal policy or measured guarantees; track in versioned config with validation.
| Parameter | Proposed |
|---|---|
| Native foreground reconciling | 2s (compare 1/2/5), callbacks immediate |
| Idle recency poll / qualification | 5s / 180s adjustable |
| Durable native steady-state checkpoint | up to 10s target; failure gap visible |
| Browser reconcile/stale | ~60s alarm best-effort / candidate ~90s if evidence |
| IPC frame / batch | 256KiB / 512 items, bounded payload 8KiB |
| Default physical runtime | one owner normal-user agent enabled at login only explicit; dashboard separate |
| DB | local WAL, one writer, full sync; current patched SQLite |
| Retention | user-selected detail; receipt at least replay horizon, 7d candidate local; optional daily local backup with 7 rotations |
| Off-plan sustained / reminder | >=30s explicit high-confidence action, 10min cooldown max 3/session |
| Score | default proposal 50/30/20, >=80% evidence gate, optional; final only |
| Phone pairing | 120s invite, 256-bit random token, approved key/scope |
| History spool | ~2k operations/32MiB; 7-day import candidate |
| Live phone poll age / lease / renew | 15s / max 120s / 30–45s healthy; native test before control |
| Wallpaper | 60s min normal, snapshot stale candidate 180s, 25% icon zone; explicit enable |
| Time | UTC integer ms, monotonic per generation, local Africa/Cairo IANA |
Invariants: no raw private/unknown payload; no source gap inference across hard boundary; no duplicate interval/outcome/automation; no sum overlapping devices/streams; durable ACK after commit; exact retry only and stale reject; actual auth scopes derive from transport; no automation on history/low uncertainty/score; no restriction overrides/restart after stop; no user wallpaper overwritten on relinquish; no arbitrary code execution.

## 12. Validation evidence, release gates and known limitations
Fresh extraction rerun records in archive validation_rerun/ (original packages unchanged). 
| Package | Rerun | Scope |
|---|---:|---|
| Phase 4 | 21/21 | SQL constraints, compress, transactions, receipt/backup, killed writer before/after COMMIT |
| Phase 5 | 42/42 | deterministic taxonomy/privacy/temporal joins, synthetic browser contexts |
| Phase 6 | 41/41 | duration unions, evidence ranges/gates, lecture metrics, synthetic integrated classifier |
| Phase 7 | 45/45 | durable modeled decisions/receipts, lease, cooldown, replay, stops, subscriber lag |
| Phase 8 | 67/67 | ordered spool on Phase4 schema, 17 modeled lease, 7 actual TLS loopback, 8 invitation state |
| Phase 9 | 66/66 | view projection, staleness, refresh, geometry/render/atomic PNG, mock ownership |
| **Total** | **282/282** | reference checks only |
Repeat validation on Linux Python 3.12.16 SQLite 3.53.1; dependencies Python IANA tzdata, cryptography (TLS lab), Pillow (PNG). Original phase benchmark notes: phase4 100k synthetic intervals ~19.7MB and basic indexed recent day query ~0.76ms original warm median; receipt overhead separately ~17.4MB for 60,480 rows; phase5 synthetic 10k slices original ~0.157s; phase9 render+encode 1920×1080 ~56ms. Illustrative environment-specific evidence; no native data integrity, battery or attention claims. No production code yet, no deployed or installed application. 
### Mandatory native release gates (detailed checklist in implementation plan)
- G0 OS/dep compatibility: pinned verified build, current patched SQLite, no default network; verify Windows target security patch/support (upgrade/ESU caveat). Review source licenses/NOTICE. 
- G1 capture truth: native sequence with rapid app changes, elevated/UWP, input idle, lock/sleep/resume/reboot/remote disconnect, multiple sessions, crash; no false activity/gap merge, no private title leak, p95 callback/2s reconciliation objectives measured.
- G2 durability and security: commit/replay conflict, kill/fail disk/migration/backup/restore, bound queues, purge fence, no direct DB writes. Pipe ACL/remote reject/other user/scopes/size/fuzz/invalid version, no sensitive logs or credentials. Mixed wall-clock/UTC/DST.
- G3 semantics: real Chrome/Edge worker restart, private modes, focus mismatch, different profiles/sites/route mappings, stale fallback; Electron sender auth, playback/rate/seek/visibility/completion distinction; test correct person union and confidence. 
- G4 analytics: plan version/scoping/rest/unknown/missing counts, formula fixture parity, no score before closed, no score enforcement, actual owner approves config, user can correct/pause. 
- G5 desktop: native monitor, DPI/taskbar/portrait/Explorer/lock race, offline/stale/neutral, external manual/restore ownership, no sensitive pixels/OS cache risk, zero UI core coupling. 
- G6 phone read-only: actual QR/PKI/key storage/ACL/cert checks and revoke existing connection; permission/OEM background/Doze, offline >window and full spool/lost ACK/delayed replay/epoch purge, network switch, no stale action; time calibration. 
- G7 actual focus safety: local manual stop/revoke, no other restriction, dropped/duplicate/reordered/expired/forged command, nonce/grant mismatch, permission loss, sleep/Doze/reboot/kill and release/expiry. No enable if native proof insufficient. 
- G8 packaging + pilot: deliberate opt-in auto-start/stop/uninstall preserving history, signed/verified update/migration/rollback, 24h then 7d read-only capture pilot, CPU/RAM/disk/battery and latency, inspect misclassifications and privacy reports. 
Suggested native targets: mean idle machine CPU <1%, core resident memory <100MB (record definition/working set/private bytes), immediate callback p95 <250ms typical, reconcile 2s nominal, steady-state durable commit 10s typical, query <200ms typical, wallpaper native render+apply p95 <1s, max 1 normal update/min, phone incremental daily battery <2% aspirational. All unverified, no guarantee, measure separately collector/engine/UI on actual user hardware. Track total overhead and uncertainty; if native implementation misses targets, profile and adjust cadence/features before shipping. 

## 13. Development roadmap (summary)
The original nine phases were research order, NOT mandatory coding order. Build dependencies and acceptance gates first, in smaller vertical slices. Detailed implementation plan and backlog are separate companion documents.
| ID | Development milestone | Output / dependency |
|---|---|---|
| M0 | Bootstrap & contracts | new Rust workspace, baseline build/CI, ADRs/security/fixtures, protocol shape |
| M1 | Storage and deterministic engine | SQL migration and single writer, receipts, gaps, time unions, query/backup, synthetic parity |
| M2 | Native Windows tracking MVP | login opt-in, foreground/idle/lock/power, CLI/IPC health, native validation, actual ActivityWatch/manual comparison |
| M3 | Browser + Student Tracker read-only intelligence | safe native messaging, active-tab matching, rule engine and semantic playback/tasks, timeline |
| M4 | Planning, analytics and snapshots | task references, revisioned plan, evidence score/range, daily overview; event bus state API |
| M5 | Desktop experience | tray, opt-in native wallpaper, dashboard minimal separate application |
| M6 | Secure Android read-only synchronization | QR/mTLS, Room queue, usage/backfill, cross-device union and coverage |
| M7 | Automation and live managed focus | rule/durable outbox, notifications, explicit shared intent, safe phone lease after native validation |
| M8 | Hardening and pilot release | installer/start/stop/restore/updates, recovery, security/privacy/performance soak; optional refinements |
V0 = M0–M2; V1 = M0–M5; V2 = M0–M8 (focus optional if gate unmet). No public or partner control. Milestones overlap only where dependencies permit; no fixed calendar promised. User can elect defer dashboard detail, phone controls or SCM without compromising core. 
**Begin implementation with M0/M1 + Windows-native vertical trace:** real repository/toolchain, protocol/schema fixture parity, one sanitized foreground fixture/native capture -> committed SQLite -> query/health. Demonstrate accuracy and user stop before adding other apps.

## 14. Risks and unresolved decisions
| Risk/decision | Mitigation / verification |
|---|---|
| Current Windows 10 EOL/ESU state, dependencies/toolchain | verify OS/patch/CI, choose secure supported builds, LAN opt-in gated; no public exposure |
| Foreground callbacks missing/clock/power edges | reconciliation, hard boundaries, native manual trace, gap honest |
| Browser privacy/active-tab ambiguous | exact grant, semantic route mapping, source auth/privacy filter, generic fallback |
| Native idle CPU/RAM goals or battery missed | instrument real hardware, tune and reduce cadence/optional modules; no always-on LLM/WebView |
| SQLite crash/migration/delete and receipt fences | actual patched runtime, atomic tx, bounded spool, backup restore, test partial purge/old replay |
| False study/focus claims | separate measurement layers, explicit goal and confidence, audit/correct, no action from score |
| Source app state divergence | one authority, stable IDs/revisions, reconcile, standalone works |
| LAN impersonation/key theft/pairing lifecycle | TLS standard identity + local opt-in scopes, key storage/rotation, threat model and fuzz; revoked ongoing connections tested |
| Phone Doze/OEM/permission loss and safety | best effort history, foreground legitimate, native proof before controls, local stop/deadline, leave off if unsafe |
| Static wallpaper cache/other monitors/manual changes | public-safe only explicit display, neutral best effort, ownership journal/restore, no privacy guarantee |
| Overengineering or self-imposed pressure | V0 small vertical release, inspect actual use before feature additions; rest and uncertainty not penalized |
Open decisions that do not block M0–M2: actual default scoring/goal/rules, display fields/theme/monitor, optional Android grants/remote route, retention/export/encryption, installer/distribution license, possible future SCM. Exact package versions pinned after compatibility/security checks, not blanket upstream version copying. Subject/site/project mappings configured by owner; no browsing history used. 

## 15. Full source research and artifact index
Complete original reports (unchanged) in archive research/:
1. LifeOS_Phase_01_ActivityWatch_Research.md
2. LifeOS_Phase_02_Windows_Architecture.md
3. LifeOS_Phase_03_Technology_Stack.md
4. LifeOS_Phase_04_Data_and_Events.md
5. LifeOS_Phase_05_Context_and_Browser_Intelligence.md
6. LifeOS_Phase_06_Analytics_and_Evaluation.md
7. LifeOS_Phase_07_Automation_and_Integration.md
8. LifeOS_Phase_08_Cross_Device_Sync.md
9. LifeOS_Phase_09_Smart_Wallpaper_and_Desktop.md
All 6 original ZIP validation packages in reference_packages/ (do not extract flat archives into same directory; runner instructions in README), current validation logs in validation_rerun/, wallpaper previews in previews/ (portrait/privacy also in Phase9 package). 
Representative primary sources, detailed references and inspected code paths/SHAs in respective unabridged reports:
- ActivityWatch: https://activitywatch.net/ , https://github.com/ActivityWatch/aw-watcher-window , https://github.com/ActivityWatch/aw-watcher-afk , https://github.com/ActivityWatch/aw-watcher-web , https://github.com/ActivityWatch/aw-server-rust , https://github.com/ActivityWatch/aw-client , https://github.com/ActivityWatch/aw-webui , https://github.com/ActivityWatch/aw-tauri , https://docs.activitywatch.net/en/latest/
- Win32 foreground/session/IPC: https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwineventhook , https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getlastinputinfo , https://learn.microsoft.com/en-us/windows/win32/termserv/wm-wtssession-change , https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights , https://learn.microsoft.com/en-us/windows/win32/services/interactive-services
- Rust toolchain/SQLite: https://doc.rust-lang.org/stable/rustc/platform-support/windows-msvc.html , https://github.com/microsoft/windows-rs , https://docs.rs/rusqlite/latest/rusqlite/ , https://www.sqlite.org/wal.html , https://sqlite.org/news.html , https://docs.rs/tokio/latest/tokio/sync/
- Browser: https://developer.chrome.com/docs/extensions/reference/api/tabs , https://developer.chrome.com/docs/extensions/develop/concepts/native-messaging , https://developer.chrome.com/docs/extensions/develop/concepts/service-workers/lifecycle/ , https://developer.mozilla.org/en-US/docs/Web/API/HTMLMediaElement
- Existing projects inspected read-only: https://github.com/OJJOTx/Student-Tracker (private), https://github.com/OJJOTx/ArrestMe , https://github.com/OJJOTx/ArrestMe-backend ; precise inspected source paths and snapshots in Phases 7/8. 
- Automation: https://www.home-assistant.io/docs/automation/modes/ , https://docs.aws.amazon.com/prescriptive-guidance/latest/cloud-design-patterns/transactional-outbox.html
- Android: https://developer.android.com/reference/android/app/usage/UsageStatsManager , https://developer.android.com/reference/androidx/work/PeriodicWorkRequest , https://developer.android.com/privacy-and-security/keystore , https://developer.android.com/develop/background-work/services/fgs/restrictions-bg-start , https://www.rfc-editor.org/rfc/rfc8446 , https://docs.syncthing.net/dev/device-ids.html , https://tailscale.com/docs/reference/connection-types , https://github.com/ActivityWatch/aw-server-rust/blob/master/aw-sync/README.md 
- Desktop: https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-idesktopwallpaper-setwallpaper , https://learn.microsoft.com/en-us/windows/win32/direct2d/direct2d-and-directwrite , https://learn.microsoft.com/en-us/windows/desktop/shell/taskbar , https://github.com/rainmeter/rainmeter , https://github.com/lively-community/lively .
Research date applies; source default branch not necessarily stable releases. ActivityWatch inspected files primarily MPL-2.0, Rainmeter GPL-2.0, Lively GPL-3.0, respect licenses/NOTICE if directly adopting files and assets; research independently implemented mechanisms, no wholesale code copy, no legal clearance. Check individual dependencies when implementing.
