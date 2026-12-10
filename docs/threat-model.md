# LifeOS Threat Model & Consent Design (V0–V3)

**Scope:** V0 local Windows core (`M0`–`M2`), V1 browser/study/planning/desktop layer (`M3`–`M5`), V2 opt-in mobile sync & declarative automation (`M6`–`M8`), and V3 cross-repo repair & ownership hardening (`ADR-0024`).

## Trust Boundaries & Assets

- **Assets:**
  - Local activity/task/plan database (`%LOCALAPPDATA%\LifeOS\lifeos.db`) and verified online backups (`*.bak`, `*.pre_v*.bak`).
  - DPAPI-protected IPC actor tokens (`%LOCALAPPDATA%\LifeOS\ipc\*.token.dpapi`) encrypted via `CryptProtectData` (`CRYPTPROTECT_UI_FORBIDDEN`).
  - DPAPI-protected sync PKI CA/server keys (`%LOCALAPPDATA%\LifeOS\pki\*.dpapi`).
  - Redacted rotating agent logs (`%LOCALAPPDATA%\LifeOS\logs\agent.log`).
  - Owner-only Windows named pipe (`\\.\pipe\LifeOS.<SID>`).
- **Network Exposure Policy (Win10 22H2 EOL Mitigation):**
  - Windows 10 22H2 (build 19045) is past standard servicing EOL (`docs/environment.md`).
  - V0/V1 open **zero** listening sockets.
  - V2/V3 LAN sync (`lifeos-sync`) is **disabled by default (`sync.enabled = false`)**. When explicitly enabled, `is_allowed_private_bind` unconditionally refuses `0.0.0.0`, `::`, and all public IP addresses, allowing only loopback (`127.0.0.1`/`::1`), RFC1918 private LAN, Tailscale CGNAT (`100.64.0.0/10`), and IPv6 ULA (`fc00::/7`). Private LAN does not make an unsupported OS immune to local network attackers; owners should keep Windows firewall scoped to trusted private networks or use Tailscale.
- **Owner-Only Collection:** `lifeos-agent.exe` runs as the logged-in non-elevated owner user with `NOTIFY_FOR_THIS_SESSION` and `WINEVENT_SKIPOWNPROCESS`, never reading another user's desktop or elevating privileges.

## Privacy & Minimality

- **No titles, keystrokes, clipboard, or screen content:** Desktop streams record only lowercased executable filenames (`notepad.exe`), input recency, session state, and power state. Owner-configured `excluded_apps` are redacted (`Coverage::Redacted`, `"excluded_app"`) before SQLite persistence.
- **Browser Privacy-Before-Spool (`Stage B`):**
  - `integrations/browser/src/sanitizer.ts` sanitizes URLs **before** writing to IndexedDB or sending over native stdio: strips credentials, query params, fragments, unapproved YouTube watch IDs, and unapproved GitHub `owner/repo` paths.
  - Manifest sets `"incognito": "not_allowed"`, and both extension and `lifeos-native-host` defensively redact incognito tabs and excluded domains to neutral `redacted` records with zero domain leakage.
  - `lifeos-native-host` refreshes live `RuleConfig` from the agent and re-enforces newly excluded domains before IPC.
- **Student Tracker Privacy (`Stage C`):**
  - Integration is OFF by default. Payloads carry only opaque stable `lecture_id` / `media_id` UUIDs and verified playback wall/coverage metrics — strictly rejecting any path separators (`/`, `\`, `:`), raw filenames, PDF text, notes, or mark text.
- **Wallpaper Redaction (`Stage E`):**
  - `lifeos-desktop::model::project` + `SnapshotController` suppress raw paths, URLs, notes, unapproved task aliases, and bidi control characters, switching immediately to a neutral privacy frame on lock/pause/privacy hide. Windows may retain cached wallpaper thumbnails; sensitive data is never rendered into a wallpaper PNG.
- **Android Minimality (`Stage F2`):**
  - Isolated `LifeOsUsageCollector` accepts only `pkg:<package>` ASCII subjects (filtering owner-excluded packages before Room enqueue) and explicit gap reasons; never collects accessibility text or notifications.
- **Deletion & Resurrection Fences (`Stage A3`):**
  - Owner `delete-range` splits partial intervals atomically under `deletion_split_tx` and records `deletion_fences` so stale retries or backfills cannot resurrect deleted ranges. Note: SQLite deletion does not promise forensic physical-sector erasure.

## IPC, mTLS & Automation Security

- **Windows Named Pipe IPC (`Stage A2`):**
  - Path `\\.\pipe\LifeOS.<SID>`, `FILE_FLAG_FIRST_PIPE_INSTANCE`, `PIPE_REJECT_REMOTE_CLIENTS`, explicit SDDL DACL `D:P(A;;GA;;;<SID>)`, `GetNamedPipeClientSessionId` check, overlapped `TimedPipeStream` (5s I/O deadline with `CancelIoEx`, max 16 concurrent instances), max 256 KiB framed JSON.
  - Scoped actor authentication (`owner`, `dashboard_readonly`, `browser_writer`, `student_tracker_writer`) with per-actor token-bucket rate limits; source identity is bound to the authenticated IPC actor role rather than payload flags.
  - **Honest same-user compromise boundary:** Because DPAPI `CryptProtectData` protects tokens at the Windows user-account level, any malicious code already running as the same Windows user SID in the same logon session can read `%LOCALAPPDATA%\LifeOS\ipc\owner.token.dpapi` and act as the owner. IPC actor scoping defends against accidental cross-client overreach, buggy integrations, and unauthorized renderer/web-page calls, not against full same-user OS compromise.
- **Separated Enrollment & Strict mTLS Data Routes (`Stage F1`):**
  - First-time enrollment (`/v1/pair/claim`, `/v1/pair/status`) runs on a **separate, short-lived, server-authenticated TLS 1.3 listener** spawned only while an active invite exists and automatically stopped once expired, cancelled, or delivered.
  - Normal data routes (`/v1/health`, `/v1/time`, `/v1/sync/op`, `/v1/snapshot/today`, `/v1/focus/poll`, `/v1/focus/ack`) run strictly on `MtlsServerHandle` (`TLS13`, `WebPkiClientVerifier` requiring CA-signed ECDSA P-256 client certs, zero session tickets, 5s timeouts, max 8 concurrent connections).
  - Pairing uses 256-bit one-time tokens (120s TTL, 5-attempt lockout), verified PKCS#10 CSR proof-of-possession, explicit owner approval of exact CSR fingerprint and scope subset, real CA CSR signing binding the **actual issued X.509 cert SHA-256 fingerprint**, and one-time certificate pickup. Revoking a peer closes active sockets immediately.
  - Android never installs any system CA, never uses trust-all, pins the LifeOS local CA fingerprint, and verifies logical hostname `lifeos.local` separately from LAN IP.
- **Automation & Safe Focus Lease (`Stage G`):**
  - Consent and `focus_control_feature_enabled` both default to `0` (OFF).
  - Outbox is partitioned by `target` (`local_tray` vs `phone`) before claiming; local nudges are decoupled from remote focus control.
  - `backfill`/`replay`/`reclass` origins never trigger live actions; score-based enforcement is rejected.
  - `/v1/focus/poll` and `/v1/focus/ack` require single-use nonces stored in `focus_poll_nonces` bound to `(peer_id, grant_epoch, grant_revision, command_id, lease_seconds <= 120)`. On Android, `LifeOsLeaseReceiver` uses `elapsedRealtime()`, rejects RTT > 15s, persists terminal tombstones in Room across reboots, never modifies unrelated ArrestMe sessions, and honors immediate local Emergency Stop.

## Remaining Known Limitations & Native Gates

1. **Same-user OS compromise:** Same-user Windows malware has access to per-user files and DPAPI user keys (OS security boundary).
2. **At-rest SQLite encryption:** `lifeos.db` relies on per-user Windows ACLs (private keys and IPC tokens are DPAPI-protected).
3. **Local Android SDK missing on this workstation:** ArrestMe Gradle compile/unit-test execution requires an Android SDK (`ANDROID_HOME`) and could not be executed locally here.
4. **Physical hardware native verification pending:** Physical Windows lock/sleep/RDP/mixed-DPI/24h+7d soak and physical Redmi Note 10S pairing, 7-day read-only pilot, and focus lease safety gate must be executed on owner hardware before enabling remote phone focus (`M2-08`, `M3-09`, `M5-07`, `M6-09`, `M7-07`, `M8-03`).
