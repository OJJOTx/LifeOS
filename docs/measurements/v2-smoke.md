# LifeOS V2 Native Smoke & Baseline Verification (Windows)

**Date:** 2026-12-10  
**Environment:** Windows 10 Pro 22H2 (build 19045), Rust 1.100.1 (`x86_64-pc-windows-gnu`), w64devkit 2.12.0 (`gcc 16.2.0`), SQLite `3.51.3` (`3051003`)

## Automated Checks (Pre-smoke)

- `cargo fmt --all --check` — passed (0 diffs)
- `cargo clippy --workspace --all-targets -- -D warnings` — passed (0 warnings across all 10 workspace packages)
- `cargo test --workspace` — passed cleanly (0 failures, 0 ignored):
  - `lifeos-contracts`: 5 unit tests (including `v2_requests_and_responses_round_trip`)
  - `lifeos-storage`: 22 `phase04_parity` tests (21 Phase 4 checks + `v1_upgrade_from_v0` + `v2_upgrade_from_v1_creates_backup_and_preserves_data`)
  - `lifeos-core`: 4 unit tests + 3 `phase05_parity` (42 checks) + 2 `phase06_parity` (41 checks) + 2 `phase07_parity` (45 checks + rule validation)
  - `lifeos-desktop`: 3 `phase09_parity` (66 checks)
  - `lifeos-sync`: 3 `phase08_parity` (67 checks including loopback TLS 1.3 mTLS, private-bind fence, Windows DPAPI round-trip)
  - `lifeos-ipc`: 1 unit test; `lifeos-native-host`: 3 unit tests
- `cargo build --release` — built `lifeos-agent.exe`, `lifeos.exe`, `lifeos-native-host.exe`

## Live Native Smoke Session (`lifeos.exe` + `lifeos-agent.exe`)

1. **Agent Start, V1 -> V2 Migration & Integrity:**
   - `.\target\release\lifeos.exe start` -> `lifeos-agent started (pid 7092)`
   - `.\target\release\lifeos.exe health --integrity` -> `schema_user_version: 3`, `sqlite: 3.51.3`, `db_size_bytes: 380928`, `integrity_ok: true`
   - Pre-upgrade backup verified: `%LOCALAPPDATA%\LifeOS\lifeos.db.pre_v2.bak` (`380928` bytes), preserving V0+V1 intervals (`foreground=45`, `presence=8`, `desktop_session=5`, `power=5`, `browser=2`).
2. **Safe Defaults Verified:**
   - `sync status` -> `enabled=false bind_addr=- server_fingerprint=- active_devices=0 focus_control_feature_enabled=false`
   - `automation status` -> `consent=false halted=false policy_gen=0 focus_session=- focus_control_feature_enabled=false pending_outbox=0`
3. **Private-Bind Fence & Loopback mTLS + DPAPI Keys:**
   - `sync enable --bind 0.0.0.0:8443` -> rejected with exit code `1`: `agent error [SYNC_BIND_REJECTED]: refusing non-private bind address '0.0.0.0' (must be loopback, RFC1918 LAN, or Tailscale CGNAT)`
   - `sync enable --bind 127.0.0.1:18443` -> succeeded (`enabled=true`, `server_fingerprint=f0ebd231eacdcfa5aa194d1fd7cf08582107ca8a2c12e3651fd71281485a5a1a`)
   - Verified DPAPI-protected keys created: `%LOCALAPPDATA%\LifeOS\pki\ca.key.dpapi` and `server.key.dpapi` (`ca=True, srv=True`).
4. **QR Pairing Invite Lifecycle:**
   - `pair create` -> `invite 444295b2-3a11-4f4c-a82e-eced6144997d state=open` with 256-bit token and pinned `server_fingerprint`
   - `pair list` -> listed `state=open`
   - `pair cancel <invite_id>` -> `ok=true: cancelled`
   - `pair list` -> confirmed `state=cancelled`
5. **Automation & Focus Lifecycle:**
   - `automation dry-run --event-type focus.start --session-id smoke-s1` -> `would_fire=false reason=disabled (consent off or halted)`
   - `automation consent` -> `consent=true halted=false policy_gen=1`
   - `automation dry-run --event-type focus.start --session-id smoke-s1` -> `would_fire=true actions=["session.start", "focus.apply (blocked: remote focus feature flag OFF)"]`
   - `focus start smoke-s1 --duration-min 5` -> `focus_session=smoke-s1 focus_rev=1 pending_outbox=1`
   - `automation outbox` -> `action=focus.apply session=smoke-s1 status=pending`
   - `focus stop smoke-s1` -> `focus_rev=2`, cancelled `focus.apply`, enqueued `focus.release status=pending`
   - `automation revoke` -> `consent=false halted=true policy_gen=2`
   - `sync disable` -> `sync enabled=false`
6. **Memory Footprint Baseline (`lifeos-agent.exe` release process):**
   - `WorkingSet64`: `12.55 MiB`
   - `PrivateMemorySize64`: `3.39 MiB`
   - `HandleCount`: `160`
7. **Snapshot & Clean Stop:**
   - `snapshot --date 2026-12-10 --show-score` -> `seq=1 status=in_progress plan_rev=2 android=unavailable`
   - `stop` -> `ok=true: stopping`
