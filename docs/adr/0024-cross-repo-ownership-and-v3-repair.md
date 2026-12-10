# ADR-0024: Cross-Repository Architectural Ownership and V3 Runtime Repair

**Date:** 2026-12-10  
**Status:** Accepted  
**Supersedes / Extends:** Extends ADR-0020..0023; preserves historical research under `docs/reference/` as immutable historical baseline.

## Context

The `restart_necessary_features` branch of `Student-Tracker` intentionally removed its former built-in planner, task store, calendar, goals, focus timer, habits, gamification, AI assistant, and browser pane to return to a clean, calm, lecture-first study player. Meanwhile, the repository audit of LifeOS (`f3595f`) identified 11 runtime wiring, privacy, IPC scoping, enrollment, and automation gaps (`F01`–`F11`) where underlying parity models passed but production handlers were incomplete.

## Decisions

### 1. Non-Negotiable Cross-Repository Ownership Split

1. **LifeOS (`OJJOTx/LifeOS`)** is the single source of truth for:
   - LifeOS-native tasks (`tasks`, `task_status_journal` with CAS revisions and provenance), goals, daily plans with immutable revision history (`daily_plan_revisions`), priorities, deterministic context classification, plan evaluation, focus-session intent, cross-device analytics, rule configuration, declarative automation, and ecosystem state (`DailySnapshot` + `EventBus`).
   - LifeOS references only opaque stable lecture/media UUIDs (`lecture_ref`, `media_ref`), **never** local filesystem paths, raw filenames, PDF text, or personal notes.
2. **Student Tracker (`OJJOTx/Student-Tracker`, branch `restart_necessary_features` -> `feat/lifeos-integration`)** owns:
   - Lecture catalog & opaque per-media UUIDs (migrated safely from `session.meta.json` v1 -> v2 with backup `session.meta.json.v1.bak` and corrupt-file backup protection).
   - Media assets, shared playback measurement (`PlaybackMeasurementSession` across `PlayerPage`, `SplitScreenLayout`, floating window, and `audio-slides`), resume position, verified playback wall time, unique content coverage union, completion provenance (`none | verified_coverage | manual | legacy`), and local PDF/notes/marks/Calm Sanctuary UI.
   - Deleted planner/task/calendar/goals/focus/habits/gamification/AI/browser features are **not** restored.
   - Integration is opt-in (OFF by default), sends only sanitized opaque IDs and playback metrics over authenticated Windows named pipe IPC, and never blocks offline standalone playback.
3. **ArrestMe (`OJJOTx/ArrestMe`, branch `main` -> `feat/lifeos-integration`)** owns:
   - Android usage capture (`LifeOsUsageCollector`) and actual phone focus enforcement, including existing independent self/partner/mutual sessions, `ArrestDatabase`, and `ArrestMe-Backend` (left completely untouched).
   - Isolated `com.arrestme.benchmark.lifeos` package with dedicated Room database (`lifeos_sync.db`), transactional durable FIFO outbox (`2,000 ops / 32 MiB / 7d horizon`), Android Keystore non-exportable ECDSA P-256 identity, pinned local CA + logical hostname TLS 1.3 client, and an isolated focus lease receiver (`LifeOsLeaseReceiver`) that remains **feature-flagged OFF by default** until physical Redmi Note 10S native safety gates pass.
4. **Browser Companion (`integrations/browser` + `apps/lifeos-native-host`)** owns selected-tab observations only, with privacy-before-spool sanitization (stripping unapproved YouTube watch IDs and GitHub repos), persisted per-profile UUIDs, exact commit ACK deletion, `"incognito": "not_allowed"`, and approved-host YouTube media observation.
5. **Wallpaper, Tray, and Optional Dashboard** are projections/control clients only; no renderer writes directly to SQLite.

### 2. Schema Migration 004 (`SCHEMA_VERSION = 4`)

- Automatically backs up `lifeos.db` to `lifeos.db.pre_v3.bak` before migrating.
- Adds: `ipc_actors`, `external_sources`, `external_op_receipts`, `external_retired_epochs`, `deletion_fences`, `deletion_split_tx` (transaction-scoped guard permitting safe partial-interval split deletion while preserving append-only triggers at rest), `tasks`, `task_status_journal`, `daily_plan_revisions`, `lecture_progress`, `focus_poll_nonces`, plus wallpaper recovery columns (`pending_path`, `restore_error`), CSR/issued-cert enrollment columns on `pairing_invites`, and target-partitioning columns (`target`, `target_peer_id`) on `automation_outbox`.

### 3. Security & Reliability Repairs

- **Prioritized Boundaries:** `PrioritizedInbox` guarantees lock/suspend/stop/privacy events preempt saturated telemetry; telemetry overflow triggers `GapRecovery` (invalidates unverified spans, closes with `CloseReason::Gap`, re-queries OS state) rather than fabricating coverage.
- **IPC Scoping & Deadlines:** Overlapped Win32 named pipe I/O with 5s deadlines (`CancelIoEx`), DPAPI-protected scoped actor tokens (`owner`, `dashboard_readonly`, `browser_writer`, `student_tracker_writer`), and per-actor token-bucket rate limits.
- **Separate Short-Lived Enrollment TLS 1.3 Endpoint:** `/v1/pair/claim` and `/v1/pair/status` run on a dedicated short-lived server-authenticated TLS 1.3 listener started only while pairing invites are active; `/v1/sync/*`, `/v1/snapshot/*`, and `/v1/focus/*` stay strictly on the mTLS (`require_client_cert = true`) data listener. `PairApprove` signs real PKCS#10 CSRs with the local CA and binds the actual issued X.509 certificate SHA-256 fingerprint.
- **Target-Partitioned Automation & Nonce-Bound Focus:** `automation_outbox` is partitioned by `target` (`local_tray` vs `phone`) before claiming; local notifications are decoupled from `focus_control_feature_enabled`; `/v1/focus/poll` and `/v1/focus/ack` require single-use nonces persisted in `focus_poll_nonces` bound to `(peer_id, grant_epoch, grant_revision, command_id, lease_seconds <= 120)`.

## Consequences

- Clean ownership boundaries eliminate competing task/planner state across apps while preserving every app's offline standalone utility.
- Historical `docs/reference/` research remains intact; live tracking is maintained truthfully in `docs/STATUS.md`.
- Physical Windows and Redmi Note 10S native acceptance tests remain explicitly gated and documented rather than simulated.
