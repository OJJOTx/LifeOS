# LifeOS — Phase 02: Windows background service and agent architecture
**Date:** 2026-12-10  
**Status:** Architecture recommendation and verification plan; no implementation/test on Windows yet.  
**Baseline:** [Phase 01 — ActivityWatch research](https://chatgpt.com/library?file_id=libfile_0756e6045c8c819194798214060b9b28&account_id=personal).  
**Target:** Personal Windows 10 Pro x64 laptop (HP ProBook 445R G6, Ryzen 5 3500U, 16 GB RAM), modular local-first engine, normal Windows user account, optional future Android integration.

## 1. Architectural decision
Windows service processes run in Session 0, not the interactive desktop. GetLastInputInfo returns input data for the calling session. Foreground windows, lock state, wallpaper, notification UI and tray operations belong to the actual user session. Do not configure an interactive LocalSystem service or attempt to bypass session isolation.

| Host | Pros | Cons | Decision |
|---|---|---|---|
| HKCU Run / startup folder | Simple login startup; no privileged service | No native failure recovery; launch timing not guaranteed; user may disable | Prototype only |
| Task Scheduler interactive at-login task | User-session APIs; restart policy; normal user; visible registered task | Exits on logout; no prelogin core operation | MVP host |
| SCM Windows service | Boot start; controlled state; recovery; survives user logout | Session 0; installation elevation; service security/data boundary | Service host for future core |
| Hybrid service + agent | Independent core with correct user-session access | IPC, separate privileges, migration, supervision complexity | Target architecture |

Implement one background agent containing platform-independent Core modules first, with modular interfaces for future process separation. Do not prematurely implement a Windows Service unless the need to run before login/after logout is established. The user's original always-running engine is the target hybrid, not permission to force the computer awake or monitor other users. The desktop view is optional; its exit does not stop recording.

## 2. Logical modules and physical processes
Logical boundaries (names illustrative, language undecided):
- Core.Domain: typed activity observations, intervals, identities, state machine.
- Core.Ingestion: validation, deduplication, queue, event bus, timeline compression.
- Core.Persistence: SQLite single-writer and read queries; owned by one Core host.
- Core.Analytics / Context / Automation: classification and rules, later implementation phases.
- Windows.Collectors: foreground/title metadata, input idle, session state, power state.
- Windows.Desktop: wallpaper, notifications, tray, UI commands.
- Contracts: versioned transport-independent commands, observations, responses.
- Hosts: AgentHost, future ServiceHost, UI.
- Integrations: Student Tracker, browser companion, Android device adapter.

MVP: LifeOS.Agent.exe (one normal-user background process with core+collectors) and optional dashboard process. User agent opens a hidden native top-level message window without showing a dashboard. Core is not coupled to a WindowProc or tray. Use bounded worker queues; Win32 callbacks capture small event data and return quickly. Database and analytics run outside message loop. For Windows Session 0 target: LifeOS.Core.exe (SCM service) owns data, API, analytics, background sync; LifeOS.Agent.exe collects only authorized user-session activity and handles desktop actions; optional UI and integrations use authorized APIs. No direct SQLite writes from GUI/collectors.

## 3. MVP startup
Register one clearly named task at the owner's logon (user-specific SID, interactive token, least run level; no password or elevated scheduler task). Proposed settings and rationale:
- Trigger: logon of owner; standard token (TASK_LOGON_INTERACTIVE_TOKEN / InteractiveToken, LeastPrivilege).
- ExecutionTimeLimit = PT0S (indefinite); scheduler default is 72h.
- DisallowStartIfOnBatteries = false; StopIfGoingOnBatteries = false (defaults true).
- RestartOnFailure: Count 3, Interval PT1M (verify scheduler handling of nonzero exit/forced termination).
- MultipleInstancesPolicy = IgnoreNew; named mutex also protects manual startup.
- RunOnlyIfNetworkAvailable = false; RunOnlyIfIdle = false; WakeToRun = false.
- AllowStartOnDemand, visible registered task; allow user to disable autostart and pause/exit. Clean deliberate stop returns success, never deliberately relaunch against user choice. Fail fatally with nonzero exit for applicable OS recovery.
- Full path, quoted arguments, fixed working directory; no passwords, API tokens, or user data in arguments.
- Start immediately after setup if the user enables it. Verify actual Windows power/battery/logon policy behavior. If task registration fails due to policy, report and offer visible per-user Startup fallback.

Windows 10 scheduler details: https://learn.microsoft.com/en-us/windows/win32/taskschd/tasksettings ; https://learn.microsoft.com/en-us/windows/win32/taskschd/taskschedulerschema-executiontimelimit-settingstype-element ; https://learn.microsoft.com/en-us/windows/win32/taskschd/principal-logontype ; https://learn.microsoft.com/en-us/windows/win32/taskschd/taskschedulerschema-restartonfailure-settingstype-element ; https://learn.microsoft.com/en-us/windows/desktop/taskschd/task-scheduler-schema .

## 4. Native event collection
| Mechanism | Purpose |
|---|---|
| SetWinEventHook WINEVENT_OUTOFCONTEXT, EVENT_SYSTEM_FOREGROUND | foreground transition callbacks without injecting DLLs |
| EVENT_OBJECT_NAMECHANGE | track relevant changes only on current top-level window; debounce, ignore child-control noise |
| GetForegroundWindow, GetWindowText, GetWindowThreadProcessId | reconciliation and identity |
| QueryFullProcessImageNameW / least necessary process-query permission, cached process identity | executable identity; inaccessible process => unknown, not admin escalation |
| GetLastInputInfo (+ GetTickCount64 wrap-safe calculation) | idle input recency only, no captured keys |
| WTSRegisterSessionNotification with NOTIFY_FOR_THIS_SESSION + WM_WTSSESSION_CHANGE | lock/unlock, console/RDP connect/disconnect, session logoff |
| WTSQuerySessionInformation (WTSInfoEx) | initial session-state snapshot and reconciliation; unknown on failure |
| WM_POWERBROADCAST incl. PBT_APMSUSPEND / PBT_APMRESUMEAUTOMATIC | close/reopen awake state's collection |
| WM_QUERYENDSESSION / WM_ENDSESSION | prepare then finalize only on confirmed logout/shutdown |
| Native monotonic times + UTC | detect wall-clock discontinuity, avoid negative/doubled durations |

Important details:
- Use dedicated message-loop thread. Out-of-context WinEvent callback delivery requires it. Filter events, capture occurrence timestamp and identity promptly, enqueue bounded work; no WMI, disk writes, HTTP or heavy logging in callback. Reconcile polling in case callbacks are missed.
- Hidden top-level window (not HWND_MESSAGE only), because message-only windows do not receive broadcasts. Register and unregister session notification when appropriate; retry startup race if Remote Desktop Services not ready. Use appropriate power notification registration if necessary and verify actual delivery on laptop.
- When starting after a lock, query existing session state BEFORE opening activity intervals. WTSInfoEx SessionFlags supports locked/unlocked/unknown on Windows 10; never assume active from missing data.
- Proposed initial intervals: foreground reconcile 2 s while available (test 1/2/5 s); idle poll 5 s; transition event immediately; durable heartbeat checkpoint at most 10 s of steady observed activity. Use cancellation-aware timers and slow/stop unnecessary polling when locked/suspended/paused. Low battery changes work priority, not capture consent.
- AFK threshold 180 s configurable; Phase 01 confirmed Windows lock stub in ActivityWatch; LifeOS closes immediately at actual lock notification. Input idle and meaningful engagement stay separate.
- GetTickCount64 includes sleep; QueryUnbiasedInterruptTime excludes sleep/hibernate. Use both or appropriate suspend-aware timestamps as a reconciliation check, not as proof of exact sleep boundary after missed events. Store UTC + monotonic timestamp/session generation. Compare wall-time and monotonic deltas to identify clock jumps; close and re-anchor stream. Don't use wall clock alone for durations.

Source links:
https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwineventhook
https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getlastinputinfo
https://learn.microsoft.com/en-us/windows/win32/api/wtsapi32/nf-wtsapi32-wtsregistersessionnotification
https://learn.microsoft.com/en-us/windows/win32/termserv/wm-wtssession-change
https://learn.microsoft.com/en-us/windows/win32/api/wtsapi32/ns-wtsapi32-wtsinfoex_level1_w
https://learn.microsoft.com/en-us/windows/win32/power/wm-powerbroadcast
https://learn.microsoft.com/en-us/windows/win32/shutdown/shutting-down
https://learn.microsoft.com/en-us/windows/desktop/winmsg/window-features
https://learn.microsoft.com/en-us/windows/win32/sysinfo/windows-time

## 5. Lifecycle and activity state
Keep service/agent health separate from user-input status and semantic activity. Host lifecycle: Starting -> Initializing -> Running/Degraded -> Stopping -> Stopped; independent per-collector status with last-success time and errors. Presence state: Unknown -> Unlocked (active/idle) -> Locked or Disconnected -> Unlocked; power state: Awake -> Suspended -> Awake. Tracking paused is an independent user choice. No activity attributed when locked, disconnected, suspended, no interactive session, explicit pause/exclusion, or missing collector evidence. A lecture's playback event may be recorded separately but is not automatically person-engagement while locked or absent.

| Transition | Required behavior |
|---|---|
| Laptop boot, no user | MVP not running; future service runs, no interactive tracking |
| Owner logs on | acquire singleton, initialize config and DB, register events, snapshot session, start collectors |
| Lock | close active windows/engagement interval, record lock state, stop reading titles, reduce polls |
| Unlock | fresh state query, begin new interval; no lock-time backfill |
| Suspend | close interval + best-effort bounded flush before sleep; don't block power state |
| Resume | reconcile clock/session, barrier even if same app; reconnect, start observation only if authorized and unlocked |
| RDP disconnect / fast user switch | suspend that session's observation; no data belonging to other accounts; resume only when valid |
| Explorer/dashboard crash | continue core collection; recreate tray UI if necessary |
| Network unavailable | local core unaffected, later device sync retries |
| Confirmed logoff/shutdown | stop ingress, close at known boundary, flush within short time budget, release resources; no shutdown blocking |
| Forced power loss / crash | recover durable data, mark unknown time after last confirmed checkpoint; don't extend last app to restart |
| Privacy pause/exclusion | close interval, strip sensitive payload before logs/queue/store; do not bridge gap |
| User stop | clean stop; task/SCM must not treat as crash; preserve data, no forced restart |

Startup order: check authorized account/instance -> read user config -> initialize logging & persistence -> migrations/recovery -> start ingestion/transport -> register observation notifications -> query initial state -> start collecting -> publish health. Do not require UI or network to become ready.
Shutdown: stop accepting new recording, close known intervals, bounded queue drain and checkpoint; close IPC/DB and release mutex. Frequent durable commits make shutdown path non-critical. WM_QUERYENDSESSION should return promptly; WM_ENDSESSION only finalizes on confirmed end-session; cancellation restores normal state.

## 6. Reliability and process supervision
Use OS supervision for process crash and bounded internal supervision for collector failures.
- For MVP, scheduler restart policy; internal worker retries with exponential backoff (1, 2, 5, 15, max 60 seconds proposed) on recoverable errors and degraded status after repeated failures. Reset after stable run. Do not continuously spin, log-spam or restart disabled modules.
- Optional subprocesses supervised only if needed; Windows Job Objects may tie owned child lifetimes to supervisor (KILL_ON_JOB_CLOSE), but not unrelated Student Tracker/UI. ActivityWatch aw-tauri is a source reference for module discovery, bounded recovery, and Windows Job Objects: https://github.com/ActivityWatch/aw-tauri/blob/master/src-tauri/src/manager.rs ; https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects .
- Single session agent via `Local\LifeOS.Agent.<owner>` mutex (ACL). For MVP support one owner desktop session and prevent a second Core from writing the same database even across sessions; use database owner lock or correctly scoped cross-session singleton + ACL. Core host has separate singleton. Fail safely on lock collision; no cross-session title collection. Future hybrid supports explicitly authorized per-session agent identities.
- Publish health: host and collector state, last event/last checkpoint, queue depth, dropped count, DB errors, CPU/memory, version and restart count; user can pause/stop/diagnose. Rotate redacted logs. Never log raw excluded titles/URLs or credentials.
- Persist transitions promptly and steady-state checkpoints within ~10 s target; prove under real conditions (e.g., crash immediately before/after ACK). For a database write failure keep bounded data, report loss/unknown intervals explicitly; no unbounded memory. No claim yet of 10 s maximum under disk failure or forced power loss.

## 7. IPC and access control
Native components: Windows named pipes are the preferred transport (MVP single-process collectors can call same domain interface internally).
- Create pipe with explicit security descriptor, restrict to enrolled owner SID and relevant service/agent identity; default DACL grants broader access than intended. Reject remote pipe clients using PIPE_REJECT_REMOTE_CLIENTS; prevent accidental duplicate server using first-instance logic. Use bounded asynchronous framed messages, size limits, timeouts/cancellation, version checks and validation.
- Service authenticates client identity from Windows credentials/session, not user-supplied user ID or process name alone. If impersonating for token inspection, revert promptly, fail closed on error. Distinguish read-only dashboard, collector event writer, and authorized settings/control clients. ACL alone does not distinguish all programs under same account: scoped application permissions and secrets where needed. Never provide arbitrary shell execution or privileged file-write IPC.
- Handshake: protocol version, collector identity, owner/session binding validated independently, boot/process generation; then events with globally unique ID, sequence, timestamp, payload schema version. Acknowledge only after durable commit and dedupe retries. Event order must be preserved per producer, stale/invalid boundaries explicitly handled.
- GUI and Student Tracker can use pipe if native. If web frontend needs HTTP, use explicit loopback-only listener with scoped token, exact allowed origin/host, CSRF defense where relevant, rate limits; no unauthenticated wildcard CORS or LAN by default. Browser extension native messaging bridge is a candidate (allowlisted extension ID, per-user installation, no broad HTTP host access). Device sync is a separate authenticated transport; no direct open port before design.
- Commands are typed allowlist: record observation, subscribe live state, read stats, update permitted preferences, acknowledge notification, request focus action. Least privilege and clear user consent for controls.
- Service should own authoritative DB. MVP per-user state in `%LOCALAPPDATA%\LifeOS`; hybrid service data in restricted `%PROGRAMDATA%\LifeOS\<owner>` (service SID and owner access as needed; no broad ACL). Installer controls executable/config trust, no writable executable path for ordinary users when elevated service runs. Back up before migrating. Per-user DPAPI protects secrets but service account cannot normally decrypt user-scoped blobs; migrate through authenticated provisioning, not machine-wide DPAPI as a blanket shortcut.

Sources: https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights ; https://learn.microsoft.com/en-us/windows/win32/api/namedpipeapi/nf-namedpipeapi-createnamedpipew ; https://learn.microsoft.com/en-us/windows/win32/ipc/impersonating-a-named-pipe-client ; https://developer.chrome.com/docs/extensions/develop/concepts/native-messaging ; https://learn.microsoft.com/en-us/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata ; https://learn.microsoft.com/windows/win32/termserv/kernel-object-namespaces .

## 8. Long-term ServiceHost
Promote core to SCM service only when boot-time automation/phone sync while logged out, stronger independent process recovery, or background tasks truly need it. Installer registers authorized service; no request for UAC during routine tracking. Prefer low-privilege LocalService with dedicated service SID and explicitly ACLed data; evaluate virtual service account if needed. No LocalSystem by default and no service launching untrusted user-editable code. Agent starts separately via login task; no CreateProcessAsUser privileges required just to start the agent.
- Service registered automatic delayed start (or standard auto start if proven needed). Agent can start before service, spool locally, reconnect with backoff. Service starts with no dependency on GUI/user.
- SCM START_PENDING -> RUNNING once core ready -> STOP_PENDING -> STOPPED; accurate wait hints/checkpoints, non-blocking control handler enqueues commands. Service reports session/power events if appropriate; no desktop access.
- Proposed SCM recovery: 5 s then 30 s then 120 s, subsequent failures stop/alert (include explicit no-action final failure entry); reset after 24 h stable. Correctly configure non-crash failure behavior if desired. No reboot-on-failure and no watchdog that circumvents user deliberate stop.
- Handle SERVICE_CONTROL_STOP, SHUTDOWN / PRESHUTDOWN only where justified, SESSIONCHANGE and POWEREVENT; bounded flush, no unnecessary long preshutdown timeout. Service handles its own credentials, not agent's.
- On hybrid migration stop agent Core owner, take consistent backup (SQLite safe backup API rather than copying live WAL), migrate data and verify integrity/schema, provision IPC/auth, restart collection; rollback with old DB compatibility/backup if required. No two writers during migration. Preserve user startup and pause settings. Updater should use verified/signed packages, atomic replacement or upgrade, quiesce components, migrate DB, verify health, rollback if needed; separate updater authority from runtime. Uninstall stops only own task/service, removes registrations, asks before deleting user's historical data.

Sources: https://learn.microsoft.com/en-us/windows/win32/services/interactive-services ; https://learn.microsoft.com/en-us/windows/win32/services/service-changes-for-windows-vista ; https://learn.microsoft.com/en-us/windows/win32/services/localservice-account ; https://learn.microsoft.com/en-us/windows/win32/api/winsvc/ns-winsvc-service_failure_actionsw ; https://learn.microsoft.com/en-us/windows/win32/api/winsvc/ns-winsvc-service_failure_actions_flag ; https://learn.microsoft.com/en-us/windows/win32/services/service-status-transitions ; https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nc-winsvc-lphandler_function_ex .

## 9. Performance and validation
Engineering targets for native core+agent without optional UI/browser: idle CPU mean <1% total machine CPU; working set/private memory definitions recorded, aim <100 MB for core MVP; no periodic wake to run during sleep; aim foreground transition p95 under 250 ms with callback path, recovery polling within 2 s under typical load; steady-state durable checkpoint within 10 s; real crash loss bounded by latest successful commit not absolute guarantee. No measured results. Record 30 min idle/unlocked, locked, 60 min lecture, coding/browsing, battery/AC, and 24h soak. Compare total writes, processor time, energy, memory, missed switches and error logs with ActivityWatch reference. No permanent high-resolution timer or prevent-sleep request. Use Windows Performance Monitor / WPR / Task Manager where useful; benchmark same scenario repeatedly.
Acceptance criteria:
1. Reboot and login, agent autostarts without admin prompt; sleep and launch on battery; 72+ h scheduler configuration verified.
2. Close dashboard / Explorer restarts; core persists independently; no duplicate agent on manual launch.
3. Switch between native, UWP and elevated apps rapidly; no injection or admin escalation; unknown handled. Compare expected timeline.
4. Lock immediately during active use; no post-lock attribution; startup while locked yields no active interval.
5. Unlock without HID (if supported), idle recency remains distinct from unlock; resume correct state.
6. Sleep, hibernate, automatic resume, resume locked, fast startup/reboot; never count sleep as active.
7. Logoff/shutdown cancelled vs confirmed; no blocked shutdown, no fabricated data.
8. Forced agent termination and server outage; recover durable events and idempotent replay, show gaps. Intentional stop and pause remain stopped.
9. Inject wall-clock jumps/time-zone change; no negative durations/merged crossed boundaries.
10. Second user/remote session; no data for unapproved users and no cross-user IPC. Verify pipe ACL, remote clients rejected, malformed and oversized request rejected.
11. Disk full and migration failure; no silent loss, bounded memory, safe backup/restore.
12. Stress dashboard query while recording; no collector stall; test logs for redacted data.
13. Performance targets on actual HP laptop; report mean and p95, private bytes and working set, I/O/battery.
14. Hybrid-only: service starts while logged out, zero interactive activity; agent starts before core and buffers; service recovery + deliberate stop; user-scoped secret migration.
15. Upgrade/uninstall: preserve history and preferences, remove own autostart registration, rollback and consent before deletion.

## 10. Phase 03 handoff
Compare C#/.NET (Windows interop + service/agent ecosystem), Rust (native footprint, robust concurrency), Go (simple deployment/concurrency), optionally C++ as reference. Evaluate each against actual equivalent small host/collector/checkpoint/pipe behavior, runtime/distribution, startup, resource use, developer maintenance, Windows 10 compatibility, database/query bindings, installer/updater and future portability. No final language selected.

