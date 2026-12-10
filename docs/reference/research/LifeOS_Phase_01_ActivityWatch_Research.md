# LifeOS — Phase 01: ActivityWatch source-code research
**Research date:** 2026-12-10  
**Status:** Source inspection completed; design recommendations provisional pending Phase 02 and Windows tests.  
**Scope:** Windows-first personal activity tracking, local storage, event delivery, browser context, analytics, and supervision. No implementation or third-party code copied into LifeOS.

## Executive decision
Use ActivityWatch as a technical reference and optional baseline provider, not as the entire LifeOS backend. Reuse the ideas of independent watchers, interval heartbeats, typed streams, durable delivery, SQLite, and temporal joins. Implement a native Windows collector and LifeOS-specific interpretation layer. Start with an at-login agent; decide on the service/agent split in Phase 02. Keep UI independent of collection.

### Source scope
Inspected default-branch source from aw-watcher-window, aw-watcher-afk, aw-watcher-web, aw-client, aw-core, aw-server-rust, aw-webui, aw-qt, and aw-tauri, plus the activitywatch bundle README and an optional input watcher README. These findings are not a claim that all inspected changes are present in a particular stable release. No Windows execution, performance benchmark, exhaustive audit, or licensing clearance of individual dependencies was performed.

## 1. Foreground window acquisition
- [windows.py](https://github.com/ActivityWatch/aw-watcher-window/blob/master/aw_watcher_window/windows.py): GetForegroundWindow, GetWindowText, GetWindowThreadProcessId, OpenProcess, GetModuleFileNameEx, CloseHandle. Resolves UWP ApplicationFrameHost.exe child process windows. WMI fallback for inaccessible processes.
- [lib.py](https://github.com/ActivityWatch/aw-watcher-window/blob/master/aw_watcher_window/lib.py): foreground HWND 0 produces no observation; failures fall back to WMI or unknown. Native Windows observation is app/title, not a browser URL.
- [config.py](https://github.com/ActivityWatch/aw-watcher-window/blob/master/aw_watcher_window/config.py): default polling interval 1.0 seconds; configurable title/app exclusions.
- [main.py](https://github.com/ActivityWatch/aw-watcher-window/blob/master/aw_watcher_window/main.py): polling, privacy transformation, queued heartbeat, jitter tolerance max(1.5 × poll_time, poll_time + 1), bounded recurring error logs/backoff. App exclusion breaks heartbeat chain by setting next pulse to zero. Query-level gap reconstruction is separate; LifeOS must preserve hard boundaries through every transform. Debug logs include raw observation before filtering, so avoid logging unredacted data.

**LifeOS candidate:** event-driven foreground changes using SetWinEventHook (out-of-context) plus title changes and periodic reconciliation. Capture callback occurrence time, keep callbacks lightweight, serialize processing, cache identity metadata by process identity (PID + process creation time), handle PID reuse, close handles, use minimal access rights. No privilege escalation merely to read titles. Validate exact polling frequency and latency on HP ProBook 445R G6. A short interval can occur entirely between polling samples; callbacks are also not infallible.

## 2. AFK/presence
- [Windows implementation](https://github.com/ActivityWatch/aw-watcher-afk/blob/master/aw_watcher_afk/windows.py): GetLastInputInfo + GetTickCount64 with 32-bit wrap handling; input timestamp may slightly lead the current tick.
- [State machine](https://github.com/ActivityWatch/aw-watcher-afk/blob/master/aw_watcher_afk/afk.py): not-afk / afk events, backdated to last input when threshold reached, boundary timestamps +1 ms, active state anchored after changes; pulse interval timeout + poll interval.
- [Defaults](https://github.com/ActivityWatch/aw-watcher-afk/blob/master/aw_watcher_afk/config.py): timeout 180 s, poll interval 5 s.
- Crucial gap: Windows is_screen_locked() in inspected source returns False with TODO. Cross-platform state machine contains lock logic, but Windows cannot supply explicit lock from that function.
- GetLastInputInfo is session-specific. [Microsoft reference](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getlastinputinfo).
- [Session notifications](https://learn.microsoft.com/en-us/windows/win32/termserv/wm-wtssession-change), [power notifications](https://learn.microsoft.com/en-us/windows/win32/power/wm-powerbroadcast).

**LifeOS candidate:** preserve distinct dimensions for device state (awake/locked/suspended/unknown), input recency, and semantic engagement. Lock/suspend/logoff closes open intervals immediately; resume does not backfill sleep. Watching a lecture can be engaged despite low input activity; playback is evidence, not proof of attention. Preserve last-input observations and derive AFK with adjustable threshold. Capture no keystroke contents, screenshots, or clipboard.

## 3. Heartbeat model
- [AW REST API](https://docs.activitywatch.net/en/latest/api/rest.html), [model](https://docs.activitywatch.net/en/latest/buckets-and-events.html).
- Event API contains optional server-assigned ID, UTC timestamp, duration in seconds and JSON data. Bucket describes source, event schema, host.
- [Rust heartbeat merge](https://github.com/ActivityWatch/aw-server-rust/blob/master/aw-transform/src/heartbeat.rs): only merge equal data, chronological next timestamp within last end + pulse tolerance, keep max end, reject invalid/overflow duration. 
- [Python heartbeat merge](https://github.com/ActivityWatch/aw-core/blob/master/aw_transform/heartbeats.py) implements similar logic.
- [Python client](https://github.com/ActivityWatch/aw-client/blob/master/aw_client/client.py): per-bucket pending interval, merge before upload, flush at change/commit threshold; asynchronous FIFO SQLite queue; retry on server unavailable/transient status; bounded in-memory fallback on disk failure. [Config](https://github.com/ActivityWatch/aw-client/blob/master/aw_client/config.py): commit interval 10 s default, normal localhost port 5600, testing 5666.
- [Datastore](https://github.com/ActivityWatch/aw-server-rust/blob/master/aw-datastore/src/datastore.rs): server updates same row if merged or inserts new interval; per-bucket latest-event cache, validates timestamps.

**LifeOS candidate:** transition + heartbeat observations, periodic durable checkpoints, explicit stream/boot/session generation, stable record ID and producer sequence, dedupe by ID, observed UTC + monotonic elapsed time. Never merge across explicit lock, sleep, collection pause, privacy exclusion, or observation gaps. Keep recent live state separate from persisted intervals for wallpaper and automation. Mark uncertain gaps instead of inventing time. Introduce at-least-once delivery with idempotent ingest. Persist intervals rather than every 1 s sample; use health metrics for drops/queue backlog. Benchmark checkpoint trade-offs.

## 4. Browser
- [Event handlers](https://github.com/ActivityWatch/aw-watcher-web/blob/master/src/background/main.ts), [heartbeat implementation](https://github.com/ActivityWatch/aw-watcher-web/blob/master/src/background/heartbeat.ts), [config](https://github.com/ActivityWatch/aw-watcher-web/blob/master/src/config.ts), [client](https://github.com/ActivityWatch/aw-watcher-web/blob/master/src/background/client.ts).
- Browser tab activation and title/URL/group changes trigger observations; default 60 s periodic alarm, pulse tolerance 80 s; closes previous differing state just before new event. Captures tab title, URL, audible, incognito, tab count, optional profile/group. Serializes async heartbeats and snapshots tab data early to avoid queue-time misattribution.
- Browser client retries but does not demonstrate durable per-event queue equivalent to Python; failures may produce gaps. Chrome MV3 background uses offscreen keepalive. Browser focused-tab state is not necessarily OS foreground; query joins with browser-specific desktop window intervals.
- [Manifest](https://github.com/ActivityWatch/aw-watcher-web/blob/master/src/manifest.json): Chrome permissions/host permissions are broad. Incognito flag is recorded if exposed, not itself a guaranteed exclusion.

**LifeOS candidate:** narrowly scoped extension permissions; explicit private-tab exclusion and pause; domain-first default with optional sanitized URLs, remove credential/query/fragment fields where not required; avoid browsing history contents in logs. Collect window focus and tab activation, browser identity/profile/window ID, durable local queue and replay. Screen/media evidence and Student Tracker integrations are first-class; audible alone is not study. Do not blindly replicate all-URLs permissions or offscreen keepalive.

## 5. Storage and query
- [Event model](https://github.com/ActivityWatch/aw-server-rust/blob/master/aw-models/src/event.rs); [datastore](https://github.com/ActivityWatch/aw-server-rust/blob/master/aw-datastore/src/datastore.rs): buckets + events + settings, SQLite time and bucket indexes; stored start/end values use nanosecond timestamps in current Rust conversion. Generic JSON data.
- [Worker](https://github.com/ActivityWatch/aw-server-rust/blob/master/aw-datastore/src/worker.rs): writer thread, WAL mode, cache, batched transactions, clean shutdown checkpoint, recovery; separate read worker where applicable via [server state](https://github.com/ActivityWatch/aw-server-rust/blob/master/aw-server/src/endpoints/mod.rs).
- [Config](https://github.com/ActivityWatch/aw-server-rust/blob/master/aw-server/src/config.rs), [auth](https://github.com/ActivityWatch/aw-server-rust/blob/master/aw-server/src/endpoints/apikey.rs): loopback by default, API key is optional and absent by default in inspected code. LifeOS must not assume loopback alone constitutes authorization.

**LifeOS candidate:** single writer with bounded async queue, indexed intervals, typed event payloads schema version, stable device/user/session/producer identities, UTC timestamps, migrations, SQLite online backup, retention/redaction. Materialize daily aggregates only if needed; preserve replayable intervals with versioned derived results. Do not copy a live WAL database file to synchronize devices. IPC with user-specific ACLs and scoped authenticated API, no default LAN exposure. Keep secrets in OS credential facilities, log only redacted metadata. Detailed schema in Phase 04.

## 6. Canonical activity and classification
[Canonical queries](https://github.com/ActivityWatch/aw-webui/blob/master/src/queries.ts) combine windows, AFK, browser and optional manual stopwatch events:
1. Fetch window and AFK streams, normalize short gaps with flood.
2. Select not-afk time, optionally augment through always-active patterns/audible browser intervals.
3. Intersect browser samples with matching browser foreground.
4. Intersect both with active intervals where AFK filter is enabled.
5. Union manual sessions with precedence; apply classification and category filters.
6. Use non-overlapping unions across devices to avoid double counting according to host precedence.
- [flood.rs](https://github.com/ActivityWatch/aw-server-rust/blob/master/aw-transform/src/flood.rs): small gaps split at midpoint between different observations, same-state gaps merged; later differing overlapping event wins. This is inference, not exact evidence.
- [filter_period.rs](https://github.com/ActivityWatch/aw-server-rust/blob/master/aw-transform/src/filter_period.rs): interval intersections.
- [union_no_overlap.rs](https://github.com/ActivityWatch/aw-server-rust/blob/master/aw-transform/src/union_no_overlap.rs): non-overlap union prioritizes first stream.
- [merge_subwatcher_fields.rs](https://github.com/ActivityWatch/aw-server-rust/blob/master/aw-transform/src/merge_subwatcher_fields.rs): overlap-aligned subwatcher enrichment.
- [classify.rs](https://github.com/ActivityWatch/aw-server-rust/blob/master/aw-transform/src/classify.rs): hierarchy, deterministic matching and priorities, cached results, multiple tags.

**LifeOS candidate:** typed independently recorded streams; interval intersections and explicit precedence for contextual enrichment; separate input-active, foreground-active, lecture playback, estimated engagement and user-confirmed study intervals. Each timeline interval has source, classification reason, confidence/quality and rule version. Deduplicate person-level totals via interval union; keep each device's totals distinct. Do not sum overlapping app, browser and lecture durations. Manual corrections override classification without rewriting original evidence. Use rule-based classification initially; user corrections and advanced models later.

## 7. Module lifecycle
[Bundle README](https://github.com/ActivityWatch/activitywatch), [legacy manager](https://github.com/ActivityWatch/aw-qt/blob/master/aw_qt/manager.py), [aw-tauri README](https://github.com/ActivityWatch/aw-tauri), [native module manager](https://github.com/ActivityWatch/aw-tauri/blob/master/src-tauri/src/manager.rs), [autostart](https://github.com/ActivityWatch/aw-tauri/blob/master/src-tauri/src/autostart.rs).
Current inspected aw-tauri is a next-generation manager using Rust/Tauri, embedded Rust server, watcher processes, tray UI, autostart, single instance and bounded crash-restart logic. Windows Job Objects manage child lifetime. Do not assume this equals an SCM Windows service.
**LifeOS candidate:** single native background agent initially, logically independent collectors, visible pause, health/status reporting, restart with backoff, separate GUI lifecycle. Investigate service + user-session agent in Phase 02; tracking APIs depend on the user's session, so the boot service cannot substitute for that agent.

## 8. Adoption matrix
| Mechanism | Decision |
|---|---|
| Independent data collectors and typed streams | Adopt |
| Win32 foreground and idle APIs | Adopt; independently implement |
| Polling-only foreground detection | Adapt: events + reconciliation |
| Heartbeat and interval compression | Adopt with gap markers/idempotence |
| Durable request queue, retry/backoff | Adopt; improve shutdown, dead-letter and drop reporting |
| Browser watcher | Adapt or reuse only with reviewed consent, permissions and license |
| SQLite + single writer / indexed intervals | Adopt |
| Flood/interval join/union | Adapt: explicit hard boundaries and uncertainty |
| Regex classification rules | Adopt; augment with Student Tracker and goals |
| Binary AFK = not studying | Replace by multi-signal engagement |
| Windows AFK lock stub | Replace |
| Default optional API auth | Replace with least privilege and scoped authentication |
| Existing web dashboard, full query DSL | Defer; not baseline LifeOS purpose |
| Module supervisor | Adopt concept; Phase 02 selects architecture |

## 9. MVP baseline and verification
ActivityWatch can run separately as a reference source through its API; do not fork whole suite before benchmarking. Implement one Windows collector for app transitions, title/app identity, idle, lock/sleep state; queue snapshots and intervals; expose current state + history; compare to manual reference traces and ActivityWatch. Browser integration after native core works. Student Tracker emits lecture start, pause, seek, progress, end, session/lecture ID; keep playback time separate from inferred effective study. 
Acceptance tests:
1. Switch apps rapidly; measure missed/late transitions and exact interval boundaries.
2. Keep one app open for 10 min; check compression and duration.
3. Idle for 4 min then return; ensure correct original last-input time and configurable AFK policy.
4. Lock/unlock, sleep/resume, logoff, reboot and fast user/session switch; no false tracked time while unavailable.
5. Kill collector/core; recover queue without duplicate events; establish maximum data loss and visible gaps.
6. Protected/elevated and UWP applications, transient missing foreground window, PID reuse.
7. Chrome browser in background; foreground report must not count it. Denied permissions/private mode never leak.
8. Simultaneous lecture/browser/phone events; no duplicate person-level duration.
9. Stop tracking or exclude app; neither stored event payload nor logs contain excluded details; gap never inferred.
10. CPU/RAM/battery/disk writes benchmark under idle and heavy workload, excluding optional UI; engineering goal under 1% idle CPU and 100 MB core RAM, not measured.
11. Timestamp jumps/time zone changes and day boundaries (Africa/Cairo display with UTC persisted).
12. Full disk, corrupted/invalid input, failed write and long query; bounded memory and honest data loss status.

## 10. Licensing
Verified Mozilla Public License 2.0 text in aw-watcher-window, aw-watcher-afk, aw-watcher-web, aw-client, aw-core, aw-server-rust, aw-qt and aw-webui repository license files. See https://www.mozilla.org/en-US/MPL/2.0/FAQ/ and https://www.mozilla.org/en-US/MPL/2.0/. MPL is generally file-level copyleft when distributing covered files and changes; preserve notices, comply with source availability obligations, review each dependency and copied file. Independent implementations using general concepts and OS APIs are preferable where straightforward. Specific distribution/license choices are not yet made.

## 11. Phase 02 handoff
Resolve Windows background host architecture: login-start agent vs Windows Service + per-session agent; SCM recovery, session notifications, safe IPC, single-instance model, permissions, shutdown and installer/updater behavior. Then compare C#/.NET, Rust and Go in Phase 03 using actual performance and maintenance criteria. No stack selection finalized.

## Snapshot references
GitHub default-branch per-file blob SHAs observed during study (not release tags):
- aw-watcher-window/aw_watcher_window/windows.py: 7c0dd68b420b72b14a7ae903fc64440411b56bb6
- aw-watcher-window/aw_watcher_window/main.py: d7787c2dee7751c0f0c1eee3bb7bdd54bdad07bc
- aw-watcher-afk/aw_watcher_afk/windows.py: 358ee204e6ee096522879aeffb60f38a42fec082
- aw-watcher-afk/aw_watcher_afk/afk.py: 8e722fc1dc1c646c02c5d898217e1d3e6645919e
- aw-watcher-web/src/background/heartbeat.ts: f56cc87b1e3ae30d3432ee30536f91bb11998d47
- aw-watcher-web/src/background/client.ts: 05ea6751c4d9d824f71000665e7ebda5b44a81a5
- aw-client/aw_client/client.py: 44d11a822e428f823b9d1f412b96d9701a1c2da3
- aw-server-rust/aw-transform/src/heartbeat.rs: 67f67a3910627b35734d65f08da313ce1b643d66
- aw-server-rust/aw-datastore/src/datastore.rs: fcca840d12af19eab1dc359d347c0601669c9b50
- aw-server-rust/aw-datastore/src/worker.rs: 41dd760ebbad89ea89779b572ecd539d56121801
- aw-webui/src/queries.ts: 5d8a3bf21107b773cc5f224155db2d8f22e06561
- aw-server-rust/aw-transform/src/flood.rs: d25100fcd7c26a40ae913d8143697258395a5f7f
- aw-server-rust/aw-transform/src/classify.rs: 3c904101362777a34750ceb3f97aa5672ba50139
- aw-tauri/src-tauri/src/manager.rs: fb6e782a381a91b8ed2a213cf86019b5a5e60b58

