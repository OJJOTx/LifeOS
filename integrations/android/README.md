# LifeOS Android Integration Reference Package (M6–M7)

This directory defines the **reference Kotlin contract, outbox, UsageStats collector, and lease adapter** for integrating **ArrestMe** with LifeOS V2 (`M6-05`..`M6-07`, `M7-05`..`M7-07`).

> **Scope note:** `d:\apps\ArrestMe-Project` is intentionally unmodified here. Copy/integrate these contracts into an isolated `lifeos-sync` module inside ArrestMe only when running physical Redmi Note 10S tests (`docs/tests/v2-manual-checklist.md`).

## Architecture & Invariants

1. **Disabled by default (`featureEnabled = false`, sync opt-in off):**
   - Existing ArrestMe sessions, profiles, and blocking timers remain authoritative when LifeOS sync is off.
   - If the phone has an active local ArrestMe session (`localOwnerConflictCheck() == true`), `LifeOsLeaseAdapter` returns `"conflict"` and refuses remote lease takeover.
2. **Transport & Pairing:**
   - Android Keystore EC P-256 keypair + CSR (`POST /v1/pair/claim` or out-of-band fingerprint approval) -> Windows LifeOS CA signs client cert -> pinned server CA & fingerprint verified on every TLS 1.3 mTLS request (`OkHttp` `SSLSocketFactory`).
   - Only private LAN (RFC1918), loopback (ADB reverse), or Tailscale (`100.64.0.0/10`) routes are used; no public ports.
3. **Isolated Outbox (`LifeOsOutboxStore`):**
   - Stored in a separate Room/SQLite DB (`lifeos_sync_queue.db`), bounded FIFO (default max 2000 ops / 32 MiB).
   - Never deletes items on send; deletes only after receiving an exact `SyncAck` (`peer`, `epoch`, `revision`, `seq`, `op_id`, `digest`).
   - Revoke/purge rotates `epoch` and resets local queue; old ops are rejected by Core (`revision` / `epoch` mismatch).
4. **UsageStats Collection (`UsageStatsCollector`):**
   - Checks `AppOpsManager` `PACKAGE_USAGE_STATS` first; emits explicit `"unavailable"` + `"permission"` spans when denied.
   - Emits `"pkg:<packageName>"` only — zero window titles, notification text, or keystrokes.
   - All ingested mobile spans carry `origin = "backfill"` and cannot trigger live desktop/phone automation actions.
5. **MIUI / Redmi Note 10S Hardening Notes:**
   - Document and test MIUI Battery Saver / Autostart / background execution limits cleanly as explicit `"missing"` or `"retention"` gaps rather than claiming continuous unobserved uptime.
   - Lease TTL (`MAX_LEASE_MS = 120_000`) always counts against `SystemClock.elapsedRealtime()` (monotonic) and expires safely offline if Windows sleeps, crashes, or disconnects.
