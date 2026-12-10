# LifeOS — Implementation Plan and Engineering Backlog
**Baseline:** 10 December 2026 | **Development status:** not started | **Research:** 9/9 completed; 282/282 reference checks rerun

This is the execution companion to LifeOS_Master_Research_and_Plan.md. The nine earlier phases are research evidence, not completed implementation. This plan converts them into 9 dependent milestones and 70 concrete production tasks. All are **Not started**; Python/SQLite/TLS/Pillow reference packages serve as test fixtures only. Exact dates and estimates are not assigned until development capacity, environment and actual native results are known.

## 1. How to execute
- Work milestone by milestone and task ID in dependency order. Finish a small runnable vertical slice before layering new modules. Do not implement Android, animation, cloud, dashboard or plugin frameworks before local collection/durability is proven.
- P0 = acceptance-critical for included milestone. P1 = useful feature, optional where explicit safe fallback exists. P2 = defer unless need proven. If P1/P2 is deferred, record ADR and preserve safe fallback; for acceptance tests on a deferred capability, close as verified disabled/not applicable, not “implemented.” Example score optional, snapshot returns no score; richer dashboard optional if CLI/tray provide required controls.
- A hard release gate may close as “feature disabled” only for optional features (especially mobile focus); underlying history, security, privacy and explicit stop gates never waived. Phone control remains disabled if native release/expiry safety is unproven, read-only release remains viable. No automatic enforcement from any score.
- On each task: read linked research section and master ADR; define tests first; implement minimal native code; run portable and relevant Windows/Android tests; record results, failure/unknowns and changed contracts; update backlog status. Do not call tests passing if only simulated or missing target device.
- Work in new LifeOS repo/workspace, user-confirmed location/visibility; integrate existing Student Tracker/ArrestMe only on separate reviewed changes preserving standalone operation. No repository creation or changes performed by research.
- Use synthetic traces by default. When doing actual personal pilot, explicit consent, minimize payload and keep local. Do not upload actual activity/logs, paired certs, tokens or private metadata in test fixtures. Commit ADRs/schema/contracts/tests, not personal database, cache or keys.

## 2. Release roadmap
| Release | Milestones | A demonstrable deliverable | Do not add yet |
|---|---|---|---|
| V0 Windows core | M0–M2 | Normal-user agent records app/presence/power intervals to local SQLite; CLI reads timeline/health and stops or pauses; native trace verified. | Browser content, Android, cloud, wallpaper, scoring |
| V1 Study layer | M3–M5 after V0 | Browser active-tab context and lecture/task status, explicit daily plan, evidence-aware daily snapshot, tray, reversible generated wallpaper and on-demand UI. | Live remote control, full cloud sync, forced automation |
| V2 Ecosystem | M6–M8 after V1 | Paired Android history sync, coverage/overlap and explicit opt-in automation, only native-safe managed focus, packaging/pilot. | Arbitrary hooks, score enforcement, general relay or boot SCM until justified |

## 3. Milestones, exit criteria and artifacts

### M0 — Bootstrap, contracts and baseline
Deliver: exact toolchain/OS check and maintained Windows build host, new Rust workspace with modules and test CI, ADRs/NOTICE, typed versioned value model and auth/privacy threat model. 
Exit: pinned reproducible Windows x64 build plus portable test runner, explicit scope and no default network. Use actual support/patch info; previous Windows 10 Pro support ended, ESU status unknown. If Win10 insecure/unsupported, keep local-only and evaluate upgrade before LAN. Native service not MVP.

### M1 — Storage and deterministic engine
Deliver: reviewed initial schema on *new* DB, single writer, durable ACK, stream/generation/interval/marker/receipt domain and compression, bounded queue, timeline queries and UTC/DST, backup/export/deletion. 
Exit: native Rust fixture parity against Phase 4, exact 10-minute compression, no privacy or generation merge, conflicting/replayed/out-of-order cases, real process kill before/after commit, bounded failure and query/backup/restore. Test bundled SQLite current patched version; do not use arbitrary version by rusqlite manifest. Sanitized history and source scope checked in writer transaction.

### M2 — Windows native activity MVP
Deliver: native user-session agent and guarded Win32 adapter, foreground callbacks with reconciliation, last-input and WTS/power/session boundaries, per-user auth pipe and control CLI, opt-in Task Scheduler with bounded recovery.
Exit: actual HP laptop/Windows target recording truth comparison (manual and optional ActivityWatch); lock/sleep/remote/elevated/UWP/unknown/PID reuse/crash, explicit pause and stop, no unauthorized session, no private browser title. Time loss/gaps visible. Measured idle CPU/RAM, callback latency, checkpoint and basic query. 24h soak. V0 useful alone.

### M3 — Browser & Student Tracker context
Deliver: TypeScript browser companion Chrome/Edge and native messaging, sanitized selected context/freshness, optional approved-media, deterministic rules and canonical fusion/correction, Electron main/preload adapter.
Exit: installed-browser native tests privacy, MV3 suspend/restart, multi-window/profile and background fallback; actual app playback tests play/seek/buffer/rate/visibility and task revision/completion. Compare 42 fixture checks and person interval union. No fixed browser category or intrusive debug/history approach. Existing app functions independently.

### M4 — Daily plans, analytics and snapshots
Deliver: plans/outcomes and revision policy, classification version, optional self-report, task and lecture metrics; score range/withheld only if chosen; typed internal event bus, current snapshots and subscription reconciliation.
Exit: port 41 checks, evidence/coverage and correct outcomes/goal without double count, plan scope/break/rest/finalization, DST and late events; no future time scored; user accepts weights/policy or disables. Read-only snapshots consistent, subscriber lag resync, no durable actions yet.

### M5 — Desktop experience
Deliver: native tray controls, generated still-image wallpaper (public-safe opt-in, themes/layout, owner policy), read-only projection, COM application and restore ownership, minimal on-demand dashboard or CLI/tray fallback for deferred richer UI. 
Exit: 66 checks ported, actual Windows per monitor/DPI/workarea/Explorer/external changes/lock and restart safety, no private details in image, cache limitation acknowledged, normal min refresh and no frame loop, restore original only when owned. User chooses display. V1 release works with no phone.

### M6 — Secure Android history (read-only)
Deliver: separate private-interface mTLS endpoint, real pairing/CSR/key storage/consent, scoped typed Android client and Room durable outbox, usage-history intervals and no stale effects, epoch/receipt recovery and deletion, cross-device union/status.
Exit: actual owner device/OS/permissions tested, paired TLS vs wrong peer/root/name/grant revoked incl existing connection, lost ACK/duplicate/out-of-order and offline/cap/age/gaps, usage history retention/Doze/OEM behavior, 7-day read-only pilot. Local peer scopes independent, no control. Optional remote route only after private LAN.
 
### M7 — Automation & managed focus
Deliver: allowlisted rule configuration and preview, durable action outbox and stable receipts, local notification and next-task suggestion, explicitly started shared focus intent, nonce-bound live phone command and separate local-owned lease. 
Exit: replay/reclass/history/unknown cannot act, pending/actual shown, manual stop/revoke/expiry and disconnected phone behavior native-safe, no unrelated session touched. Native loss/reorder/kill/reboot/Doze/permission loss/tombstone tested; if control cannot meet safety, leave disabled, release sync/analytics and safe local functionality. No partner command authority or root/permission bypass.

### M8 — Hardening and pilot
Deliver: per-user install/update/uninstall, signed/verified package path, migration rollback, security/fuzz and end-to-end tests, documentation and health, real performance and personal calibration. 
Exit: completed gate checklist, actual data handling and user controls verified, known limits documented, 7-day native pilot and measured resources. V2 includes only capabilities that passed respective gates. Future SCM/relay gated by concrete need, not required for release.

## 4. Complete native verification matrix
| Group | Scenario(s) | Must demonstrate |
|---|---|---|
| Build/support | Win10 target and Win11 supported test; actual toolchain, SQLite version/source_id, dependency scanning, clean new install | reproducible native build/runtime, current security; no LAN on unsafe environment |
| Collector | native rapid foreground, title privacy, UWP, access denied, PID reuse, callback missed/reconcile, switch owner/remote, startup locked | bounded reliable acquisition, honest unknown and no unauthorized capture |
| Availability | actual screen lock, sleep/hibernate, unlock/resume, fast startup/logoff/cancel shutdown, clock jumps/timezone | no attributed time through hard boundaries; no negative durations; restart generation |
| Persistence | writer killed before/after commit, duplicate exact vs changed, missing sequence, full disk, long query, migration failure, backup restore, retention and partial purge | commit-before-ACK, no duplicate/resurrection, bounded resources, visible gaps, integrity |
| Security IPC | remote/other SID/session, ungranted app, token expiry, oversized/malformed/version replay, arbitrary command | deny independently of claimed payload, no sensitive logs/settings/digests, audit scopes |
| Browser | site nav/title switch, tab close, multiple windows/profiles, inactive browser, incognito, permission revocation, MV3 restart | matched context only, no private raw metadata, unknown fallback and no double count |
| Study | playback 2x/rewatch/seek/wait/hidden/unavailable, source completion and task revision | wall elapsed vs content union vs task outcomes distinct; offline app autonomy |
| Analytics | 23/25h day, partial/unknown data, no plan/rest, approved break, overlapping device evidence, plan revision/early closure, self-report | scope and provenance, no fake zero or live grade, logical range/withhold, user opt-out |
| Tray/wallpaper | 1366/1920/4K, portrait/mixed DPI/multiple monitors/negative coords, left/right taskbar, Explorer restart, lock/race/IPC stale, manual change and restore fail | correct owner only, neutral best effort, no sensitive cached content, no fake success, bounded rendering |
| Pairing/TLS | stolen/expired/cancelled QR, wrong identity/cert/hostname/untrusted CA, enrolled wrong scope/active connection revocation, new device key | verified real bootstrap + CSR, grant revalidation, no trust-all, scoped key storage and renewal, no public port |
| Mobile history | phone offline/reboot, permission denied/force stop, history expiry/background Doze/OEM, spool full/lost/corrupt, delayed batch old epoch, network/AP isolation/Tailscale | exact resume/cursor and no resurrection, explicit coverage gap, no background guarantee, no stale automation |
| Local rules | disable/re-enable, cooldown/cap, replay/reclassification, context clear, conflict, quiet hours, notification ack loss | rule opt-in and current evidence, bounded effects/receipts with no backfill or score enforcement |
| Phone controls | local emergency stop, already active unrelated session, forged/stale/duplicate/reordered/late apply, nonce replay, lost ACK/expiry, sleep/reboot/Doze/kill, revoke offline | actual bounded managed restriction, no reopening, unrelated untouched, local stop always wins; control off unless validated |
| Updates/privacy | install login off/on, deliberate stop, upgrade migration and rollback, uninstall keep/delete scope, data export, retention, local photo/cache sharing | user controls persist, safe restore and explicit delete, no raw metadata/credential export or blanket erase promise |
| Performance | 30 min idle, 60min lecture, coding/browser/rapid switches, locked/sleep, battery/AC, 24h and 7d | log native baseline and per-module p50/p95 CPU/RAM/private/WS/disk/I/O/wakeups/battery/latency/accuracy; compare ActivityWatch where available |

### Proposed performance gates (not measured on user device)
- Core + agent idle mean under 1% total machine CPU; core resident aim <100MB with working set and private bytes separately recorded.
- Native foreground callback typical p95 under 250ms; reconciliation nominal 2s; steady-state durable checkpoint around 10s; query typical under 200ms. Actual missed events and gaps measured.
- Wallpaper ordinary refresh <=1/min, no changed content no render, render+apply p95 under 1s; measure actual Windows Shell and cache IO; no permanent web process.
- Mobile normal best-effort background no always-on poll, incremental daily battery <2% aspirational under reproducible comparison; tune.
- Resource targets are engineering hypotheses; gate evaluation records measured results and necessary decisions, never marks untested targets passed. Security, privacy and safe control are non-negotiable. No coercive productivity controls.

## 5. First implementation iteration: what to do immediately
1. Inspect Windows target/permissions/tools and choose new LifeOS private or local workspace; add report+ADRs/contracts/tests to docs, no secrets. Start Rust workspace with contracts/core/storage and agent/CLI host stubs. Pin maintained stable Windows toolchain, current dependencies.
2. Port the Phase 4 schema fixture and batch value types into migration and validation, only new local test DB. Build Rust commit-before-ACK with strict ordered generation, trace fixture and exact retry; run portable tests and native Windows CLI test. 
3. Deliver single native vertical trace: start/stop foreground collector in current owner user session, one simple app transition -> bounded channel -> durable compressed interval -> CLI read timeline and engine health. Then add WTS/idle/power and privacy boundaries before broad tracking.
4. Measure actual device and correctness, compare against manual expected trace and ActivityWatch separately. Fix gaps/CPU/FFI/protocol before introducing extension/analytics.
5. Mark only tasks proven done. A working V0 is the first goal; not a UI redesign or all-app integration. 

## 6. Task backlog (dependency order)
The CSV companion is machine-readable and can be imported into an issue tracker. Dependencies are task IDs and have been checked for topological order. Source tags P01–P09 refer to the full phase research reports; all production tasks are Not started. 

### M0 — 6 tasks

| ID | Priority | Depends on | Work / research | Acceptance |
|---|---|---|---|---|
| M0-01 | P0 | — | Inspect actual Windows and developer toolchain; choose supported build host (P02,P03) | Record OS/patch/ESU status, CPU/RAM/display, Rust MSVC/SDK availability, Win10 runtime compatibility; no LAN before security review. |
| M0-02 | P0 | M0-01 | Initialize new private/local LifeOS Rust workspace after authorization (P03) | Pin toolchain, Cargo.lock, module boundaries, CI Linux logic + Windows build, minimal release binary; no changes to existing integration repositories. |
| M0-03 | P0 | M0-02 | Establish ADRs, licensing and dependency policy (P01,P03) | Research archive imported as docs/reference, NOTICE provenance, cargo fmt/clippy/test/audit/deny and reproducible builds. |
| M0-04 | P0 | M0-02 | Define versioned protocol and domain value types (P04,P07) | Schema version, UUID/UTC-ms/offset/sequence, bounded messages, explicit null/unknown, stable enum/error codes; golden fixtures and cross-language contract strategy. |
| M0-05 | P0 | M0-04 | Threat model and consent design (P02,P04,P07,P08) | Owner-only local use, source/role scopes, private filter, IPC attacker, lost device, no default LAN; explicit pause/stop/deletion, security gates recorded. |
| M0-06 | P0 | M0-03,M0-04 | Port fixture test strategy to Rust and native harness (P04–P09) | Original six packages archived; fixture IDs and test matrix mapped to implementation; CI can run portable checks, native tests explicitly tracked. |

### M1 — 8 tasks

| ID | Priority | Depends on | Work / research | Acceptance |
|---|---|---|---|---|
| M1-01 | P0 | M0-04,M0-05 | Implement initial SQLite storage and migrations (P04) | New DB uses reviewed STRICT schema with constraints/FKs; verify bundled patched SQLite runtime, WAL/full sync, migration backup/rollback; no migration against existing data. |
| M1-02 | P0 | M1-01 | Implement generation, span and marker model (P04) | Clock basis, half-open offsets, UTC anchor, one open per stream, explicit privacy/unavailable gaps, invalid spans rejected. |
| M1-03 | P0 | M1-02 | Build single writer and contiguous interval compression (P04) | 10-minute observation fixture compresses to one compatible interval; split semantic/privacy/generation transitions, no measurement extrapolation. |
| M1-04 | P0 | M1-03 | Implement durable batch receipt/idempotent ingest (P04) | Atomic span/marker/cursor/receipt, exact duplicate ACK, conflicting/stale/out-of-order rejects, kill before/after commit tests. |
| M1-05 | P0 | M1-04 | Bound ingestion queues and failure policy (P01,P04) | Backpressure, durable producer spool contract, disk-full/read-only failure, explicit missing coverage, no unbounded buffer. |
| M1-06 | P0 | M1-02,M1-04 | Range queries and interval union/intersection (P04,P05) | Clip half-open intervals, not sum overlapping streams; local civil day DST/clock regressions; bounded readers and pagination. |
| M1-07 | P0 | M1-04,M1-06 | Retention, export, backup/restore and deletion fence (P04,P08) | Online backup/restores integrity; delete whole/partial spans controlled preserving cursor and preventing old replay; no raw secrets in exports/logs. |
| M1-08 | P0 | M1-05,M1-06,M1-07,M0-06 | Storage and trace acceptance gate (P04) | Port 21 reference checks, fault injection, reader concurrency and schema snapshots; exact, gap and durable ACK shown from synthetic trace. |

### M2 — 9 tasks

| ID | Priority | Depends on | Work / research | Acceptance |
|---|---|---|---|---|
| M2-01 | P0 | M1-08 | Native user agent lifecycle and singleton (P02) | One owner writer, hidden native message loop, start/clean stop/crash recovery; no forced startup, no other user's collection. |
| M2-02 | P0 | M2-01 | Win32 foreground collector with safe FFI (P01,P02) | Foreground/title hook bounded callback and 2s reconciliation, minimal process rights/PID reuse/UWP/access-denied handling, timestamp occurrence; browser raw title disabled. |
| M2-03 | P0 | M2-01 | Presence, session and power collectors (P01,P02,P04) | GetLastInputInfo wrap-safe, WTS initial + lock/unlock/disconnect, sleep/resume/end-session, clock jump and startup locked; hard boundaries. |
| M2-04 | P0 | M2-02,M2-03,M1-04 | Wire native events into stream generations (P04) | Observed data reaches durable SQL and live watermark; no post-lock/sleep/other-user attribution; 10s checkpoint target and honest missing time. |
| M2-05 | P0 | M0-05,M2-01 | Authenticated per-user named-pipe server (P02,P07) | Explicit ACL/remote rejection/role binding/session, frame/version/timeouts, deny cross-owner and arbitrary operation, scoped health/read/record/control. |
| M2-06 | P0 | M2-04,M2-05 | CLI health, history, pause and stop controls (P02,P07) | Owner status/pause/resume/exit with truthful ACK, query bounded; failed collectors degrade not kill unrelated modules. |
| M2-07 | P0 | M2-06 | User opt-in at-login task and bounded recovery (P02) | No admin prompt routine, no duplicate host, crash retry finite, intentional stop stays stopped, graceful shutdown/uninstall removes own registrations. |
| M2-08 | P0 | M2-04,M2-06 | Physical Windows truth and performance pilot (P01,P02,P03) | Rapid switches, elevated/UWP, idle/lock/sleep/remote/cancel shutdown/clock changes, compare manual truth and optional AW; log actual latency/CPU/RAM/I/O and gaps. |
| M2-09 | P0 | M2-05,M2-07,M2-08 | V0 release gate (P02,P04) | Verify local auth, privacy, disk failure, crash replay, 24h capture soak, query correctness and deliberate stop. Native build works on actual target; no LAN server. |

### M3 — 9 tasks

| ID | Priority | Depends on | Work / research | Acceptance |
|---|---|---|---|---|
| M3-01 | P0 | M2-09 | Versioned deterministic classifier and taxonomy (P05) | Category/project/engagement/alignment/confidence independent, precedence & equal conflicts abstain, rule revisions and explanations, no browser fixed category. |
| M3-02 | P0 | M3-01,M2-05 | Build TypeScript Chromium extension and Rust Native Messaging bridge (P05) | Exact extension origins, typed scoped pipe; selected tab/focused window only, no broad content scraping, bounded sanitized IndexedDB spool and worker lifecycle. |
| M3-03 | P0 | M3-02 | Browser decoder v2 and privacy sanitizer (P04,P05) | Normalized host/safe route, no credentials/query/fragment/private paths, private/excluded stop; exact host boundary; native fallback generic. |
| M3-04 | P0 | M3-03,M2-04 | Temporal OS-browser correlation and unknown fallback (P05) | Foreground family + unique recent profile/window/time match, stale/multi-profile/background no attribution, no duplicate duration. |
| M3-05 | P1 | M3-04 | Optional approved-host media evidence (P05) | Opt-in permission, playback/visibility/progress/seek/rate binding; no audio-as-study/hidden autoplay, no page contents. |
| M3-06 | P0 | M2-05,M0-04 | Student Tracker narrow Electron integration (P05,P07) | Read-only semantic observation via main/preload sender validation, stable app-owned IDs/revisions, no raw path/notes/secrets, offline standalone. |
| M3-07 | P0 | M3-06 | Playback/lecture/task semantics (P05,P06,P07) | Separate wall time and unique content progress, buffering/seek/rate/visibility and manual completion provenance; no duplicate XP/tasks, reconcile app snapshot. |
| M3-08 | P0 | M3-01,M3-04,M3-07 | Canonical evidence fusion and corrections (P04,P05,P06) | Disjoint person cells, device totals separately, semantic context confidence, mixed conflict unknown, hard boundaries, user overrides versioned. |
| M3-09 | P0 | M3-08 | Native browser/app conformance gate (P05) | Chrome/Edge active tab, private, worker restarts, disconnect, profiles, media if enabled; actual Student Tracker fixture/permissions, port 42 checks; verify no leak or overcount. |

### M4 — 7 tasks

| ID | Priority | Depends on | Work / research | Acceptance |
|---|---|---|---|---|
| M4-01 | P0 | M3-09 | Daily plan schema and expected-revision edits (P06,P07) | Plan ID/date/zone/revision/windows/breaks/outcomes/target/policy, source references, explicit scope and rest, revision conflict not silent overwrite. |
| M4-02 | P0 | M4-01,M3-07 | Outcome state and lecture metrics (P06) | Stable source status/milestones, unique content coverage vs verified wall exposure, actual completion provenance, missing status null. |
| M4-03 | P0 | M4-01,M3-08 | Evidence-aware analytics and study summaries (P06) | Aligned/known unplanned/unknown/coverage, rest/break/no plan, device union, self-report opt-in with provenance, focus bouts/recovery censor. |
| M4-04 | P1 | M4-02,M4-03 | Optional versioned Plan Execution Score (P06) | Proposed weights and gate, explicit user settings/closure, known vs unknown outcome, bounded ranges, no live final, no automatic enforcement. |
| M4-05 | P0 | M1-04,M4-03 | Typed bus, latest snapshot and subscriptions (P07) | Commit facts, bounded mpsc/watch/broadcast, source identity and version, lag/epoch full resync; durable effects later, history origin not action. |
| M4-06 | P0 | M4-02,M4-04,M4-05 | Daily snapshot and bounded query contract (P06,P07) | Same plan/rule revision and as-of/watermark, query/read scope, typed health/actual/pending, default score hidden, role projections. |
| M4-07 | P0 | M4-06 | Analytics acceptance and owner calibration (P06) | Port 41 checks, verify overnight/DST/revisions/missing/corrections/overlap and media semantics; owner decides score weights/coverage or no score. |

### M5 — 7 tasks

| ID | Priority | Depends on | Work / research | Acceptance |
|---|---|---|---|---|
| M5-01 | P0 | M4-05,M2-06 | Native tray and explicit controls (P09) | Shell_NotifyIcon, Explorer restart, open dashboard/health, pause vs hide separate, quit explicit; no focus steal, no unconfirmed success. |
| M5-02 | P0 | M4-06 | Public-safe wallpaper projection and opt-in preview (P09) | No raw titles, URLs, notes, files or tokens; user approved fields/aliases, score optional final only, stale/privacy neutral, no actual claim of cached erasure. |
| M5-03 | P0 | M5-02 | Implement native still-image renderer and layout (P09) | Native monitor rect/work area/DPI/icon zone, themes/minimal/portrait, safe small layout, atomic bounded PNG; no WebView/frame loop. |
| M5-04 | P0 | M5-03,M5-01 | Wallpaper apply ownership/recovery journal (P09) | IDesktopWallpaper targeted monitor, explicit enable, save compatible prior state, external change relinquish, restore owned only, native HRESULT/readback. |
| M5-05 | P0 | M5-04,M4-05 | Render scheduling and privacy barrier (P09) | Visible hash debounce/60s normal, privacy/offline priority, superseded frame rejected, lock/display/resume/fullscreen changes, no stale detail flash. |
| M5-06 | P1 | M4-06,M5-01 | Separate on-demand dashboard MVP (P09) | Today/Timeline/Plan/Settings, scoped pipe and validated mutations; accessible and no permanent WebView, no raw DB. |
| M5-07 | P0 | M5-05,M5-06,M4-07 | V1 desktop gate (P09) | Port 66 checks, native mixed DPI/multi-monitor/Windows cache/manual/restore/lock race, actual user readability and performance test; no personal detail by default. |

### M6 — 10 tasks

| ID | Priority | Depends on | Work / research | Acceptance |
|---|---|---|---|---|
| M6-01 | P0 | M5-07,M0-05 | Confirm actual mobile/Windows security and transport threat model (P08) | Android permission/API and owner device review, current Windows security status and firewall/interface; only opt-in private LAN, no public ports. |
| M6-02 | P0 | M6-01,M2-05 | Dedicated mTLS server and device registry (P08) | Pinned paired root and hostname, client cert plus active scoped grant per request, no early data/public admin, rate/size/time limits, revoke closes active connections. |
| M6-03 | P0 | M6-02 | QR pairing and secure key lifecycle (P08) | High-entropy one-use expiry local confirm exact key/CSR/scopes, Android Keystore, Windows CNG/DPAPI, cancel/attempt cap, renewal/revoke/re-enroll; no trust-all. |
| M6-04 | P0 | M6-03,M1-04 | Ordered mobile sync endpoint and receipt cursor (P08) | Open/batch/close operation order per epoch, exact commit ACK, lost ACK/out-of-order/conflict, source grant/privacy checks, historical events cannot act. |
| M6-05 | P0 | M6-03,M0-04 | ArrestMe LifeOS opt-in settings and isolated Room queue (P07,P08) | Separate integration ownership and scopes, typed OkHttp/Retrofit client, new DB/tested migration, atomic capture cursor + outbox, existing sessions unaffected. |
| M6-06 | P0 | M6-05 | Authorized best-effort Android usage collector (P08) | UsageStats event reconstruct, lock/permission/retention/Doze explicit gaps, bounded overlap/same-ms dedupe, no private content, no perpetual service. |
| M6-07 | P0 | M6-04,M6-06 | Offline replay and recovery, clock quality (P08) | Durable FIFO, cap/age/full/corruption recovery barrier, prune only exact ACK, purge/revoke epoch tombstone; UTC quality and no cross-monotonic. |
| M6-08 | P0 | M6-07,M4-06 | Cross-device analytics and device status (P05,P06,P08) | Person union no double counting, parallel study/phone context conflict unknown, last collected/synced/live distinct, no stale applied claim. |
| M6-09 | P0 | M6-08,M6-03 | Read-only mobile release gate (P08) | Port 67 checks appropriate to history/TLS/invite; genuine pairing hostile LAN, cert/hostname/revoked connection, permission/OEM/Doze/network/sleep and offline history, 7-day read-only pilot. |
| M6-10 | P2 | M6-09 | Optional remote route via Tailscale (P08) | Explicit owner configuration ACL; same mTLS/grants, no public forwarding, both endpoints reachability and offline queue unchanged. |

### M7 — 8 tasks

| ID | Priority | Depends on | Work / research | Acceptance |
|---|---|---|---|---|
| M7-01 | P0 | M4-05,M4-07 | Typed declarative rule engine and consent revisions (P07) | Disabled default, allowlisted trigger/conditions/actions, dry run/quiet/cooldown/priority/cap, no raw scripts/score enforcement. |
| M7-02 | P0 | M7-01,M1-04 | Durable decision and action outbox (P07) | Atomic event decision/outbox, exact idempotent stable command ID, retries bounded and revalidate grant/revision/context immediately before dispatch, replay no effect. |
| M7-03 | P1 | M7-02,M5-01 | Gentle local notifications and task suggestion (P07) | Only explicit sustained high-confidence current off-plan, quiet hours/cap/cooldown, no low/unknown/private/conflict or historical duplicate, stable notice tag. |
| M7-04 | P0 | M7-02,M4-06 | Shared explicit focus intent and local stop (P07) | Core desired ID/revision/deadline, standalone app authority, no duplicate timers; local stop/manual break/revoke priority, cleanup only owned. |
| M7-05 | P0 | M7-04,M6-09 | Nonce-bound command transport and live status (P07,P08) | Phone fresh poll matching grant/epoch/target revision, conservative remaining TTL using own elapsedRealtime, actual receipt/health not accepted=applied. |
| M7-06 | P0 | M7-05 | Implement distinct LifeOS Android lease adapter (P07,P08) | Locally approved profile/arm, conflict unrelated ArrestMe session, local stop/release/tombstone persisted, expiry checked before each enforcement decision; no persistent unchecked block. |
| M7-07 | P0 | M7-06 | Native safety/fault gate before enabling focus (P07,P08) | Port 45 + relevant 17 lease checks, real sleep/Doze/kill/reboot/permission/revoke/late ACK/duplicate/reorder/stale; prove owned lease cleanup and manual stop; if not proven keep disabled. |
| M7-08 | P1 | M7-03,M7-07 | Automation/device dashboard and owner pilot (P07,P09) | Explicit rule settings/preview/action history and requested vs actual; owner chooses grants, no enforcement from score, local emergency stop always possible. |

### M8 — 6 tasks

| ID | Priority | Depends on | Work / research | Acceptance |
|---|---|---|---|---|
| M8-01 | P0 | M2-09,M5-07 | Per-user install/update/uninstall strategy (P02,P03,P04) | Verified package/signing plan, opt-in login, stop/migrate/backup/rollback, remove own registration, preserve history unless owner deletes. |
| M8-02 | P0 | M6-09,M8-01 | End-to-end regression and threat testing (P04,P07,P08,P09) | Pipe/TLS scopes, fuzz, clock/replay/disk, privacy/export/delete incl backups, signed update, no stale control; native user data migration verified. |
| M8-03 | P0 | M8-02 | Measure actual hardware acceptance (P02,P03,P09) | 30min idle, active browsing/lecture/coding, locked/sleep, AC/battery, 24h+7d; record process CPU/private/WS/I/O/latency/disk/phone battery and baseline. |
| M8-04 | P0 | M8-03,M7-07 | Release safety decision (P07,P08) | Do not enable optional phone control if native deadline or emergency stop uncertain; explicit feature flag disabled path, document unmet targets. |
| M8-05 | P0 | M8-04 | User pilot, correction review and stable v2 handoff (P01–P09) | Owner validates activity and privacy, revise mappings/scoring without reclass actions, docs/readme/settings/recovery and known limitations; release notes. |
| M8-06 | P2 | M8-05 | Evaluate future SCM and encrypted mailbox needs (P02,P08) | Only if real boot/logged-out/remote offline need; separate ADR/threat model, not needed for current core and optional features. |

## 7. Deferred scope and decision register
- Future boot SCM service: only if user needs true logged-out background tasks, always keep owner-session agent; separate privileges and data migration.
- Remote encrypted store-and-forward mailbox: only if local queue/VPN does not meet real use. Never use relay ACK as Core commit.
- Firefox support, approved site media expansion, local AI-assisted classification, animated desktop widgets, extensive dashboard features: optional after reliable core.
- Exact scoring weights/goal, categories, personal permissions, retention/encryption, aesthetic choice, monitor geometry and release license: owner chooses before enabling; do not confuse sample values with approved preferences.
- If native Android focus safety cannot be guaranteed, ship only telemetry and local controls. If native performance targets fail, profile and simplify; preserve correctness and privacy.

**Implementation boundary:** this is a plan, not a claim that any native tasks have been implemented or accepted. The complete original research and tests remain in the archive.
