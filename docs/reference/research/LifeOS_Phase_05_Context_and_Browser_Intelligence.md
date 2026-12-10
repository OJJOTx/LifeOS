# LifeOS — Phase 05: Context recognition, browser intelligence and activity classification
**Date:** 2026-12-10  
**Status:** Architecture and deterministic reference classifier validated (42 synthetic checks). Not production Rust, installed browser extension, live-browser integration, inferred-attention validation or Windows benchmark.  
**Baseline:** [Phase 04 — data and events](https://chatgpt.com/library?file_id=libfile_41f930028fe08191a4729190f894610b&account_id=personal), [Phase 03](https://chatgpt.com/library?file_id=libfile_6c58b369c728819195ff743221b218c6&account_id=personal).  
**User decision:** The browser must NOT have one fixed productivity category; obtain active-tab context using an extension or equivalent supported API. Browser Companion is a first-class LifeOS collector.  
**Companion package:** context_engine.py, rules.json, validate.py, validation_results.txt, unchanged Phase 4 schema fixture, README.txt. All examples use invented content/identifiers, not the user's browsing history.

## 1. Executive decision
Create a rule-based Context Engine as a platform-independent Rust library over Phase 4's recorded intervals. Separate observed application/device/media facts from inferred categories, intended project, engagement and current-plan alignment. Browser activity is classified per selected tab in the focused browser window, matched to OS foreground and availability. Use consented TypeScript WebExtension + Rust Native Messaging Host + scoped named-pipe Core IPC. Chrome/Edge first, Firefox compatibility later; UI automation/window title only conservative fallback. No CDP on the user's normal profile, browser history DB scraping, arbitrary page injection or browser data export. Direct Student Tracker semantic integration provides stronger evidence for lecture activity. Avoid continuous local LLM inference on Ryzen 5 3500U / 16 GB; rules, explicit mappings and user corrections first. Optional assistive categorization later (local and opt-in, never silently send private metadata).

## 2. Browser methods comparison
| Mechanism | Evidence | Limitations / decision |
|---|---|---|
| WebExtension Tabs + Windows APIs | Selected tab, navigation, tab title/URL permission, browser window focus, audible, optional group | Primary; browser-specific packaging, permission/consent, window focus must be matched to OS foreground |
| Native Messaging | Extension-to-local application transport | Preferred; exact allowed extension IDs; no loopback HTTP server or debug port required |
| Browser extension local HTTP | Same tab evidence if extension sends to Core | Fallback where needed; explicit host permission, exact origin/host/auth, separate read/write scopes |
| Windows Accessibility (UI Automation) | Sometimes window/address bar and accessibility structure | Browser update-dependent; grants sensitive UI access; optional fallback after testing, no unrestricted scraping |
| Foreground window title | Application identity and possibly page title | Limited/inaccurate; default generic browser category and no private browser title in storage |
| DevTools Protocol | Debugging target data | Excessive privileges, invasive/inconsistent; Chrome 136 restricts debugging of default data dir; reject for normal profile |
| History SQLite files | Past navigations | Not foreground duration/current tab; protected/locked/private concerns; do not access directly |

Sources:
https://developer.chrome.com/docs/extensions/reference/api/tabs
https://developer.chrome.com/docs/extensions/reference/api/windows
https://developer.mozilla.org/en-US/docs/Mozilla/Add-ons/WebExtensions/API/tabs/Tab
https://developer.chrome.com/docs/extensions/develop/concepts/native-messaging
https://developer.mozilla.org/en-US/docs/Mozilla/Add-ons/WebExtensions/Native_messaging
https://learn.microsoft.com/en-us/microsoft-edge/extensions-chromium/developer-guide/native-messaging
https://developer.chrome.com/blog/remote-debugging-port
Phase 1 already inspected ActivityWatch web watcher and canonical filtering: https://github.com/ActivityWatch/aw-watcher-web/blob/master/src/background/heartbeat.ts and https://github.com/ActivityWatch/aw-webui/blob/master/src/queries.ts. Use the same idea of intersecting browser activity with matching foreground, improve browser focus correlation and privacy.

## 3. Browser Companion — architecture
Browser extension (TypeScript/WebExtension APIs) -> versioned native messaging host (Rust, per owner/browser install) -> scoped Core IPC named pipe -> browser streams and Context Engine. Host is a lightweight bridge, not second tracker/database and not a general command shell.
- User explicitly installs/opts into extension. Native host registered through appropriate per-user browser registry location, exact allowlisted extension IDs (Chrome/Edge allowed_origins; Firefox allowed_extensions), validated sender and frame payload; only submit approved observations and fetch permitted rules/health. Browser context cannot execute arbitrary native commands. Scope credentials/IPC to enrolled owner; host verifies protocol, message size, source binding, handles errors. Platform-specific extension manifests need separate testing. 
- Metadata permissions: tabs (URL/title fields; activeTab alone is temporary/user-gesture-bound and not sufficient for consented continuous classification), storage, alarms, nativeMessaging. Only request optional host permissions and scripting on approved websites for richer media evidence. No generic all_urls host access, browser history, cookies, passwords, page bodies, form values, clipboard, screenshots or full conversations.
- Private mode: declare incognito not_allowed where supported; filter private tabs defensively; explicit pause/exclusion immediately breaks evidence chain. If private session is not visible to extension, OS-only browser observation must remain unknown; do not guess from its window title. Browser foreground titles disabled by default, avoiding privacy bypass via Windows fallback.

### Event collection
Register listeners at service worker top level and bootstrap from persisted state:
- tabs.onActivated: previous state ends at boundary; capture selected tab/window; URL may not yet be available.
- tabs.onUpdated: update only selected tab in focused relevant window; handle navigation/title/audible/options that matter; discard stale response by observation generation/revision; no full-history scan.
- windows.onFocusChanged: WINDOW_ID_NONE ends active browser attribution; new focused window query active tab in that window (tabs.query active true + windowId), not merely lastFocusedWindow. tabs.onRemoved/window removed/extension disable/pause -> close active context.
- Startup, reconnect, OS foreground browser enter -> request fresh snapshot. Use event time rather than time when asynchronous delivery eventually arrives; serialize events; monotonic/UTC mapping through Core with bounded clock uncertainty, separate source epoch on worker restart/clock jump.
- Browser extension activity is independent of OS foreground: active tab is only selected within a browser window, not proof browser is foreground. Identify browser family, local profile UUID (not account/email), ephemeral window/tab instances. Match to OS foreground browser family AND unique recently focused compatible profile/window and time overlap. No claim that extension window ID is the native HWND. If multiple profiles/windows conflict or matching evidence is stale/absent, abstain and show generic browser. For stronger correlation use Windows event + fresh extension snapshot, optional local title comparison only when authorized, never persist raw private details. Private/excluded context never inferred from surrounding observations.
- Browser MV3 workers can suspend; alarms aren't precise (may be delayed or skip missed periods during sleep). Start with 60 s reconciliation alarm and immediate changes, configurable stale evidence bounds (e.g. 90 s only as candidate; do not project it as confirmed activity). Persist compact sanitized pending batches/identity and sequence transactionally (IndexedDB or equivalent); replay exact batches on reconnect; new generation if continuity cannot be trusted; mark unknown gaps rather than extending across restarts. Browser alarms cannot promise Phase 4's native 10s durability target. Measure event latency, battery and data loss with actual installed extension. Avoid permanent service-worker keepalive hacks; reconnect native port when needed. 
- Idle foreground collector/native core remains independently available even if no browser extension is installed; missing browser context yields digital.browser/unknown intent, not entertainment or work.

Sources:
https://developer.chrome.com/docs/extensions/develop/concepts/declare-permissions
https://developer.mozilla.org/en-US/docs/Mozilla/Add-ons/WebExtensions/API/tabs
https://developer.mozilla.org/en-US/docs/Mozilla/Add-ons/WebExtensions/manifest.json/incognito
https://developer.chrome.com/docs/extensions/develop/concepts/service-workers/lifecycle/
https://developer.chrome.com/docs/extensions/reference/api/alarms/

### Data minimization and browser payload v2
Process URL and title locally on selected tab metadata in the extension. Only export normalized host (domain-first, subject to exclusion), category-relevant allowlisted route key, browser-family/profile source identity, sanitized optional title only per consent, media/visibility signals on approved hosts, focus and timestamps. For URL comparison parse with standard URL parser, canonical host case/IDNA, explicit exact domain or subdomain boundary, not substring. Strip credentials, query, fragment, raw file path, token and chat IDs. A path may also be sensitive: default do not export it, derive safe route token locally from approved templates (e.g. youtube.shorts, youtube.watch, github.project.urt). User-approved known lecture/video/repository mappings remain local; exported route token contains no arbitrary full URL. If rules revision stale, fall back to domain or generic. Core validates allowed route+domain combination, revision and trusted sender; hints are not authority to grant privileges. Do not send full tab list every poll or record background tab usage; optional open-tab count on demand is separate from usage.
 
Phase 4 SQLite intervals already permit versioned JSON payloads. Propose browser payload_version=2 with sanitized domain, route_key, rule_version, optional approved resource_key, media state/visibility/progress evidence; browser family/profile via validated source binding, ephemeral window/tab keys via in-memory correlation/markers where required. Store stable semantic identity; avoid fragmentation from changing progress/tab IDs. Actual typed decoder/validator must be upgraded from Phase 4 v1 allowlist before accepting these fields. Reference fixture tests SQL compatibility, not native decoder/security implementation. Browser focus match_status, authentication flags, input_anchor_known and corroborated progress in the prototype are TRUSTED derived fixture fields, not arbitrary client-supplied facts in production.
Example normalized derived browser evidence:
```json
{
  "browser_app":"app:chrome",
  "domain":"youtube.com",
  "route_key":"youtube.course.biochemistry",
  "rule_version":1,
  "window_focused":true,
  "match_status":"matched",
  "media_playing":true,
  "progress_observed":true,
  "page_visible":true
}
```
In prototype route mapping uses invented BIO_TEST_01 and demo repositories; the user will configure their actual study resources/project mappings. 

### Media and direct Student Tracker
On approved websites only, optional content script observes coarse HTMLMediaElement playing/pause, waiting/buffering, seeking/seeked, ended, playback rate and progress, Page Visibility; only throttle meaningful state/bounded progress samples. No content capture/transcription. Validate sender/tab/frame and bind media evidence to same selected context. Audible alone doesn't prove playing video/attention. Progress delta must represent advancing media time (not seek or autoplay alone); use wall duration for activity and distinct content progress; no double-credit at 2× speed. Hidden/other window, background audio, picture-in-picture and multi-frame contexts need explicit policy; absent reliable visibility evidence, no automatic passive study credit. Page visibility is only evidence of exposure, not actual human attention. 
Student Tracker sends authorized stable lecture_id/course/section, player surface (app or browser resource binding), playing/paused/buffering state plus progress and seek markers, visibility. Correlate with awake/unlocked foreground and bound surface. Lecture paused/seek/buffering and locked/away never count as automatically supported engagement. Mere playback of unknown video identifies media but not studying; recording a study session or manual confirmation is an independent evidence type. Reading PDF without input can be categorized as academic reading if approved document mapping, but idle period remains unverified unless manual check-in or corroboration; don't assume all PDFs study.
Sources: https://developer.mozilla.org/en-US/docs/Web/API/HTMLMediaElement/playing_event ; https://developer.mozilla.org/en-US/docs/Web/API/HTMLMediaElement/playbackRate ; https://developer.mozilla.org/en-US/docs/Web/API/Page_Visibility_API .

## 4. Multi-dimensional classification (category ≠ engagement ≠ productivity)
Activity taxonomy, with stable immutable IDs and editable labels; nested names for querying:
- study.lecture, study.reading, study.practice, study.course_materials, study.research, study.revision
- development.coding, development.resources, development.project_research, development.design, development.documentation
- work.admin, communication.social, communication.messaging, personal.admin
- entertainment.short_form, entertainment.gaming, entertainment.video, entertainment.leisure
- media.video (purpose unspecified), digital.ai_assistant, digital.document, digital.browser (generic)
- rest.break (explicit/self-reported or planned context); unknown, mixed, private, unavailable are coverage/attribution states rather than meaningful work classifications.
Category is what content/task appears to be. Project/subject optional stable key (biochemistry, physiology, urt-tool, lifeos etc.). No forced productivity label by app.
 
Engagement:
- interactive_evidence: qualifying input within sampling window, not proof of continuous participation.
- recent_input: explicit known preceding input boundary and no-input gap shorter than configurable threshold; unknown initial boundary cannot be assumed active.
- passive_supported: qualified visible media playback with progress, awake/unlocked and correct foreground association; evidence supports exposure/engagement but not guaranteed attention.
- idle_unverified: no input for threshold (default 180s, full stored interval including lookback); can be studying, reading, meditating, or away; not automatically distracted.
- unknown: insufficient/conflicting evidence.
- unavailable/private: unavailable state or intentional exclusion prevents observed attribution.
- self_reported (separate manual activity metric, later contract; do not silently convert to observed engagement).
Keep raw observed app/browser/Android screen-use and raw playback time separate from person-level evidence-qualified engagement. Android UsageStats may have screen-use evidence but not input/attention; do not fabricate input from Android foreground. The prototype uses synthetic input evidence on phone for testing conflict behavior; actual Android adapter must use honest coverage. Optional self-reported participation is explicit, no inference of attention.

Alignment:
- aligned: evidence-qualified activity matches expressly planned target/project or allowed category.
- unplanned: known not expressly aligned, but not explicitly blocked; not inherently wasted.
- unknown: multifunctional/generic content or ambiguous evidence and no explicit relevant matching plan.
- break: user chooses planned break (not punished; independent metric).
- off_plan_candidate: user-configured blocked category under active focus plan, medium/high category certainty and continuous qualification >=30s (initial threshold configurable). Not definitive distraction. No focus plan => not_evaluated. Short transient switch => unplanned. Explicit project allow can override broader block; document conflict resolution. Unknown/low-confidence activity never triggers enforcement.
- conflict: overlapping qualified devices give distinct incompatible categories/project, abstain.
- not_attributed: no qualifying engagement.
 
Confidence: category evidence ordinal high/medium/low/unknown, not a numerical calibrated probability; separate engagement and alignment status. Exact explicit local resource mapping/direct integration and correction high for label, domain category medium, generic application/browser fallback low/unknown; estimated source coverage weakens certainty. Confidence in category doesn't prove purpose (generic YouTube, ChatGPT, PDF). Provide explanations/evidence IDs and revision, not arbitrary 95% confidence. Score formulas Phase 6; no negative default for rest/unknown.

## 5. Rule engine
Rules stored as versioned validated data, compile into deterministic matching:
1. Availability and privacy first (hard boundaries cannot be overridden by inferred classification).
2. Explicit activity override within selected historical interval (manual label does not invent observed duration; separate self-report when there is no evidence).
3. Authenticated semantic integration with exact surface/resource binding, e.g. Student Tracker foreground course/playback.
4. User-approved exact resource or project context mapping. 
5. Safe recognized route (e.g. YouTube shorts format).
6. Domain (e.g. Google Classroom course material, generic YouTube media, GitHub dev resources, ChatGPT digital.ai_assistant).
7. App identity (e.g. VS Code coding, PDF generic document).
8. Unknown; browser fallback no fixed productivity classification.
 
User rules priority > starter rules, exact specific > broad; in fixture rule priorities and specificity deterministic, equal-rank conflicting category/project => abstain rather than arbitrary assignment. Tie same result has stable rule ID for explanation. Validate known IDs/domain/route/allowed match fields, prevent broad accidental regex; Rust regex or safe compiled exact/prefix rules when appropriate. No user plan used as evidence that an open multifunctional app is automatically productive. 
Examples:
| Source | Classification |
|---|---|
| youtube.com/watch, unrecognized video | media.video / purpose unknown |
| recognized approved video or explicit course mapping + progress | study.lecture / biochemistry / passive_supported |
| youtube.com/shorts | entertainment.short_form (format, not definitive distraction) |
| github.com generic | development.resources, no project assumption |
| approved repo URL mapped locally | development.resources / urt-tool or lifeos |
| ChatGPT generic | digital.ai_assistant / unknown intent unless planned rule |
| explicitly selected ChatGPT project mapping | project research or academic research, no conversation export |
| VS Code project context only if explicitly known | development.coding; project unknown otherwise |
| PDF reader | digital.document; subject/course mapping optional |
| actual Student Tracker foreground validated course playback | study.lecture / course; exposure supported with progress |
 
Manual corrections: "this interval only", "this resource always", "this domain/category", "only during this project" options; explicit approval for permanent rules. Version rules and override revision, original Phase 4 source untouched. Correct source misclassification and replay historical derived timeline if user chooses, invalidate affected cache by rule version, source range/revision, privacy/retention settings, and plan version. Historical live interventions not replayed by past reclassification. User can inspect "why" and edit rule. For unknown resources suggest possible rule (local, sanitized metadata), no automatic permanent learning or inference from private data. Manual correction doesn't turn unknown evidence into confirmed engagement.
 
## 6. Temporal fusion
Use sweep-line per query: split into atomic half-open time cells at all overlapping source boundaries, override/focus plan, generation and hard privacy edges. Query with needed lookback (full no_input interval and off-plan continuity; not only clipped start). Active evidence set per device; gate power+desktop session, classify foreground then enrich with unique matching browser tab and authorized integration. 
- Browser has independent stream coverage; only combine its interval with current matching native foreground/browser profile; stale, ambiguous, background or private context is never assigned. Mismatched browser family rejected.
- No overlap within recorded generation by Phase 4 constraints, multiple old/new UTC projections after clock jump can still conflict; abstain if conflicting foreground states, never double count. Hard boundaries preserved; no interpolation across lost coverage or generation boundary. 
- Eligibility for default person evidence-qualified time: interactive_evidence, recent_input (known recent), passive_supported. Distinguish these in UI and expose uncertain periods. Raw per-device usage metrics still separate. No credit if no qualifying evidence, unknown is not a claim of zero activity.
- Multi-device: physical wall-time union, not sum. If same category/project concurrently, count once + parallel tag. If one clearly interactive and another passive, select interactive primary by provisional policy, retain per-device passive evidence + parallel tag. If multiple equally eligible different activities, mixed/conflict; don't assume phone automatically distraction. Optional explicit user primary-device/focus policy later, no covert tracking. Person-level labels manual override can resolve category without granting duration; privacy/unavailable cannot be recovered. No qualifying evidence -> person unknown/private; individual device can be unavailable, not guess entire person's state.
- Apply plan alignment after attribution, including explicit blocked categories and sustained threshold; never bridge a hard generation boundary. Derived live state provisional until stable, historical rules replayable. Merge adjacent equal derived attributes only if compatible/no hard boundary. Production must preserve source interval IDs, rule indices, reason codes, coverage boundaries and source revision. Prototype reason codes illustrative, no full persistence/cache.
 
Derived interval contract proposed: start_utc_ms, end_utc_ms, device_scope/person_scope, category_key, project_key, category_confidence, engagement, plan_alignment, reason_codes, contributing_interval_ids, rule_version, plan_version, source_revision; keep source IDs internal/authorized. Output through query API in Phase 7. Input normalization is not merely trusting JSON hints. No new physical tables required in Phase 04 schema; future rule set versioning/preferences can use dedicated table/migrations if needed, not decided here.

## 7. Validation — actual synthetic checks
Reference engine (Python standard library) and starter rule file implemented; ran in Linux, no real browser data and no native Windows collectors. 42/42 checks passed. Includes known and unknown YouTube, exact GitHub and explicit ChatGPT resource mapping, URL redaction and lookalike-domain attacks, private/excluded gaps, tab/window ambiguity, stale rule version, mismatched browser family, audio/visible media, lectures playing/paused/buffering/locked/surface binding, PDF ambiguity, rule conflict, explicit focus/off-plan/break, multi-device conflict and union, manual labels never fabricating engagement, clock epoch/barrier, midnight-independent input lookback, confidence, unchanged Phase 4 SQL schema compatibility and 100 randomized discrete traces for time-union invariants. 
10,000 alternating synthetic browser slices classified in 0.157 s in one illustrative Python/Linux run; not Windows or Rust benchmark or model accuracy. No fabricated accuracy percentage. See validation_results.txt.
 
Synthetic 60-minute scenario (person-level):
- 20 minutes Student Tracker lecture with supported passive engagement.
- 10 minutes recognized browser lecture, interactive evidence.
- 3 minutes URT project research (unplanned relative to academic focus).
- 5 minutes conflicting simultaneous Windows and phone activity (mixed).
- 4 minutes explicitly blocked short-form viewing (off-plan candidate).
- 3 minutes explicitly designated academic ChatGPT research.
- 5 minutes idle/unverified PDF, 5 minutes locked device (person unattributed; device state preserved).
- 5 minutes coding unplanned relative to focus.
Totals: 33 min aligned, 8 unplanned, 5 conflict/mixed, 4 off-plan candidate, 10 not attributed. Full hour conserved. Not the user's actual day, not a score.
 
Limitations/gates: no installation or granted real browser access; no privacy/security audit, authentication/extension outbox, actual UI/browser foreground correlation, full content-script media progress adapter, Android activity source, persistent rules migration/override engine, schedule-based focus modes, ML calibration or Rust/native benchmark. Map approved resources through user setup. Tests cover intended deterministic behavior, not classification accuracy in real life. Require real Windows/browser acceptance: fast tab switches/navigation/URL delays, multi-window/profile focus, browser closed, manifest permission revoked, private tab, browser title privacy fallback, popup/DevTools focus, sleep/MV3 resume/worker crash and outbox, page visibility/seek/ads/iframe/PiP, precise Student Tracker lecture binding, Android availability and multiple devices, user override/retention, no false attribution across gaps, CPU/battery on HP. Test actual browser editions, release versions and extension consent first. 
   
## 8. Phase 6 handoff
Develop daily analytics and personal evaluation using the separate dimensions: raw observed device use; input evidence; estimated passive study; self-reported study (distinct); explicitly aligned/unplanned/off-plan/mixed/unknown/rest; lecture progress vs wall time; focus continuity and tasks completed vs planned. Design score only after defining coverage and confidence, avoid treating unknown/missing evidence as failure or all leisure as bad. Keep user-configurable goals/rules, explain metrics, no auto-enforcement from low-confidence label. Browser Companion prioritized immediately after stable Windows + SQLite baseline; special media adapters and richer context after basic metadata works.

