# LifeOS Implementation Status

**Last updated:** 2026-12-10  
**Scope completed:** V0 first iteration (`M0`–`M2` software vertical slice; physical manual checklist `M2-08`/`M2-09` open).  
Only tasks proven by automated tests or direct native verification are marked `Done`.

## M0 — Bootstrap, contracts and baseline

| ID | Priority | Status | Evidence / Notes |
|---|---|---|---|
| M0-01 | P0 | Done | `docs/environment.md`: OS build 19045 (Win10 22H2 EOL noted, local-only enforced), CPU/RAM/display, Rust 1.100.1 GNU + w64devkit 2.12.0 recorded. |
| M0-02 | P0 | Done | Local git repo, `Cargo.toml`, `rust-toolchain.toml`, `.cargo/config.toml`, `.github/workflows/ci.yml` (Linux portable + Windows MSVC CI), release binaries built. |
| M0-03 | P0 | Partial | Research archive imported in `docs/reference/`, `NOTICE`, `docs/adr/` (`0000`–`0021`), `cargo fmt`/`clippy`/`test` passing locally; `cargo-audit`/`cargo-deny` configured in CI only. |
| M0-04 | P0 | Done | `crates/lifeos-contracts`: versioned DTOs, enums, `Batch::validate`/`digest`, `IngestError`, IPC `Envelope`/`Request`/`Response`, golden fixtures in `tests/fixtures/contracts/`. |
| M0-05 | P0 | Done | `docs/threat-model.md`: owner-only local use, no network, no window titles, SDDL DACL + session check, pause/stop, known V0 limits documented. |
| M0-06 | P0 | Partial | Phase 4 `validate.py` 21 checks ported to `phase04_parity.rs` and `windows-manual-checklist.md` authored; Phases 5–9 fixtures archived for M3+. |

## M1 — Storage and deterministic engine

| ID | Priority | Status | Evidence / Notes |
|---|---|---|---|
| M1-01 | P0 | Done | `crates/lifeos-storage`: byte-for-byte `001_initial.sql`, bundled SQLite `3.51.3` (`>= 3051003`) verified, WAL + `synchronous=FULL` + `foreign_keys=ON`. |
| M1-02 | P0 | Done | Generations, clock basis, half-open offsets, UTC anchor mapping, one open gen per stream, gap coverage rules enforced in contracts, core, and SQL triggers. |
| M1-03 | P0 | Done | Single writer, contiguous interval compression (`check_02`: 60x10s -> 1 interval), split on state/privacy/generation transitions. |
| M1-04 | P0 | Done | Atomic batch/span/marker/receipt ingest, exact duplicate ACK, conflict/stale/out-of-order rejection, `kill_writer` before/after commit tests pass. |
| M1-05 | P0 | Partial | Bounded `sync_channel(1024)` + drop-on-failure + `gap` close/reopen implemented in `lifeos-core`; durable external producer spool deferred until M3/M6. |
| M1-06 | P0 | Done | Half-open clipped `timeline` pagination + `algebra::{union, intersection, subtract}` + local-day Cairo midnight tests (`check_13`, `check_14`). |
| M1-07 | P0 | Partial | Online SQLite backup with `integrity_check` + JSONL export (no receipts/digests) implemented and tested (`check_19`, native smoke); retention/partial deletion fence deferred. |
| M1-08 | P0 | Partial | All 21 Phase 4 parity checks (20 Rust tests) + kill tests pass; full M1-05 spool / M1-07 partial deletion deferred. |

## M2 — Windows native activity MVP

| ID | Priority | Status | Evidence / Notes |
|---|---|---|---|
| M2-01 | P0 | Done | `lifeos-agent` singleton mutex, hidden top-level window loop, clean stop, `CloseReason::Restart` crash recovery verified natively. |
| M2-02 | P0 | Partial | `SetWinEventHook` + 2s reconcile + `(pid, created)` cache + `ApplicationFrameHost` child lookup + title-free privacy implemented; notepad smoke passed; elevated/UWP/rapid switch pending `M2-08`. |
| M2-03 | P0 | Partial | `GetLastInputInfo` wrap-safe presence, `WTSQuerySessionInformationW` + `WM_WTSSESSION_CHANGE`, `WM_POWERBROADCAST`, `WM_QUERYENDSESSION`/`WM_ENDSESSION` implemented; physical lock/sleep/RDP pending `M2-08`. |
| M2-04 | P0 | Done | All 4 Windows streams (`foreground`, `presence`, `desktop_session`, `power`) wired through `StreamRecorder` with 10s checkpoints and `ClockJumpDetector`. |
| M2-05 | P0 | Partial | `\\.\pipe\LifeOS.<SID>` with `FILE_FLAG_FIRST_PIPE_INSTANCE`, `PIPE_REJECT_REMOTE_CLIENTS`, SDDL `D:P(A;;GA;;;<SID>)`, `GetNamedPipeClientSessionId` check; read timeout & app grants deferred (documented in `docs/threat-model.md`). |
| M2-06 | P0 | Done | `lifeos` CLI (`start`, `status`, `health`, `timeline`, `pause`, `resume`, `stop`, `backup`, `export`) verified end-to-end against `lifeos-agent.exe`. |
| M2-07 | P0 | Partial | `lifeos autostart enable|disable|status` verified natively with Task Scheduler (`LifeOS-Agent`, ADR-0019); logon/crash-restart behavior not yet physically tested across reboot/crash. |
| M2-08 | P0 | Not started | Open — requires owner execution of `docs/tests/windows-manual-checklist.md` (lock/sleep/RDP/UWP/elevated/clock jump/ActivityWatch comparison). |
| M2-09 | P0 | Not started | Open — V0 release gate pending `M2-08` physical tests and 24h soak. |

## M3 — Browser & Student Tracker context (Not started — deferred to V1)

| ID | Priority | Status | Deliverable |
|---|---|---|---|
| M3-01 | P0 | Not started | Versioned deterministic classifier and taxonomy |
| M3-02 | P0 | Not started | Build TypeScript Chromium extension and Rust Native Messaging bridge |
| M3-03 | P0 | Not started | Browser decoder v2 and privacy sanitizer |
| M3-04 | P0 | Not started | Temporal OS-browser correlation and unknown fallback |
| M3-05 | P1 | Not started | Optional approved-host media evidence |
| M3-06 | P0 | Not started | Student Tracker narrow Electron integration |
| M3-07 | P0 | Not started | Playback/lecture/task semantics |
| M3-08 | P0 | Not started | Canonical evidence fusion and corrections |
| M3-09 | P0 | Not started | Native browser/app conformance gate |

## M4 — Daily plans, analytics and snapshots (Not started — deferred to V1)

| ID | Priority | Status | Deliverable |
|---|---|---|---|
| M4-01 | P0 | Not started | Daily plan schema and expected-revision edits |
| M4-02 | P0 | Not started | Outcome state and lecture metrics |
| M4-03 | P0 | Not started | Evidence-aware analytics and study summaries |
| M4-04 | P1 | Not started | Optional versioned Plan Execution Score |
| M4-05 | P0 | Not started | Typed bus, latest snapshot and subscriptions |
| M4-06 | P0 | Not started | Daily snapshot and bounded query contract |
| M4-07 | P0 | Not started | Analytics acceptance and owner calibration |

## M5 — Desktop experience (Not started — deferred to V1)

| ID | Priority | Status | Deliverable |
|---|---|---|---|
| M5-01 | P0 | Not started | Native tray and explicit controls |
| M5-02 | P0 | Not started | Public-safe wallpaper projection and opt-in preview |
| M5-03 | P0 | Not started | Implement native still-image renderer and layout |
| M5-04 | P0 | Not started | Wallpaper apply ownership/recovery journal |
| M5-05 | P0 | Not started | Render scheduling and privacy barrier |
| M5-06 | P1 | Not started | Separate on-demand dashboard MVP |
| M5-07 | P0 | Not started | V1 desktop gate |

## M6 — Secure Android history, read-only (Not started — deferred to V2)

| ID | Priority | Status | Deliverable |
|---|---|---|---|
| M6-01 | P0 | Not started | Confirm actual mobile/Windows security and transport threat model |
| M6-02 | P0 | Not started | Dedicated mTLS server and device registry |
| M6-03 | P0 | Not started | QR pairing and secure key lifecycle |
| M6-04 | P0 | Not started | Ordered mobile sync endpoint and receipt cursor |
| M6-05 | P0 | Not started | ArrestMe LifeOS opt-in settings and isolated Room queue |
| M6-06 | P0 | Not started | Authorized best-effort Android usage collector |
| M6-07 | P0 | Not started | Offline replay and recovery, clock quality |
| M6-08 | P0 | Not started | Cross-device analytics and device status |
| M6-09 | P0 | Not started | Read-only mobile release gate |
| M6-10 | P2 | Not started | Optional remote route via Tailscale |

## M7 — Automation & managed focus (Not started — deferred to V2)

| ID | Priority | Status | Deliverable |
|---|---|---|---|
| M7-01 | P0 | Not started | Typed declarative rule engine and consent revisions |
| M7-02 | P0 | Not started | Durable decision and action outbox |
| M7-03 | P1 | Not started | Gentle local notifications and task suggestion |
| M7-04 | P0 | Not started | Shared explicit focus intent and local stop |
| M7-05 | P0 | Not started | Nonce-bound command transport and live status |
| M7-06 | P0 | Not started | Implement distinct LifeOS Android lease adapter |
| M7-07 | P0 | Not started | Native safety/fault gate before enabling focus |
| M7-08 | P1 | Not started | Automation/device dashboard and owner pilot |

## M8 — Hardening and pilot (Not started — deferred to V2)

| ID | Priority | Status | Deliverable |
|---|---|---|---|
| M8-01 | P0 | Not started | Per-user install/update/uninstall strategy |
| M8-02 | P0 | Not started | End-to-end regression and threat testing |
| M8-03 | P0 | Not started | Measure actual hardware acceptance |
| M8-04 | P0 | Not started | Release safety decision |
| M8-05 | P0 | Not started | User pilot, correction review and stable v2 handoff |
| M8-06 | P2 | Not started | Evaluate future SCM and encrypted mailbox needs |
