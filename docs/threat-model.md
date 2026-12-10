# LifeOS Threat Model & Consent Design (V0–V2)

**Scope:** V0 local Windows core (`M0`–`M2`), V1 browser/study layer (`M3`–`M5`), V2 opt-in mobile sync & declarative automation (`M6`–`M8`).

## Trust Boundaries & Assets

- **Assets:** Local activity database (`%LOCALAPPDATA%\LifeOS\lifeos.db`), pre-migration/manual backups (`*.bak`), Windows sync PKI CA/server keys (`%LOCALAPPDATA%\LifeOS\pki\*.dpapi` encrypted with Windows DPAPI), redacted agent logs (`%LOCALAPPDATA%\LifeOS\logs\agent.log`), and owner-only IPC (`\\.\pipe\LifeOS.<SID>`).
- **Network Exposure Policy (Win10 22H2 EOL Mitigation):**
  - Windows 10 22H2 (build 19045) is past standard servicing EOL (`docs/environment.md`).
  - V0/V1 open zero listening sockets.
  - V2 mTLS sync server (`lifeos-sync`) is **disabled by default (`sync.enabled = false`)**. When explicitly enabled by the user, `is_allowed_private_bind` unconditionally refuses `0.0.0.0`, `::`, and all public IP addresses, permitting only loopback (`127.0.0.1`/`::1`), RFC1918 LAN, Tailscale CGNAT (`100.64.0.0/10`), and IPv6 ULA (`fc00::/7`).
- **Owner-Only Collection:** `lifeos-agent.exe` runs as the logged-in non-elevated owner user. It uses `NOTIFY_FOR_THIS_SESSION` and `WINEVENT_SKIPOWNPROCESS` and never reads input or windows from other Windows sessions.

## Privacy & Minimality

- **No titles, keystrokes, clipboard, or screen content:** Desktop streams record only lowercased executable filenames (`notepad.exe`), input recency (`input_seen` / `no_input`), session state, and power state.
- **Browser Sanitizer (`M3-03`):** `lifeos-native-host.exe` sanitizes URLs locally before IPC (`scheme://userinfo`, query parameters, fragments stripped; only allowlisted domain / coarse approved route keys retained; incognito and excluded domains stored as neutral `redacted` gaps).
- **Wallpaper Redaction (`M5-02`):** `lifeos-desktop::model::project` suppresses raw paths, URLs, notes, unapproved task titles, and bidi control characters.
- **Android Minimality (`M6-06`):** Synced mobile spans accept only `pkg:<package>` ASCII subjects (no notification text, Accessibility content, or titles) and record `origin = "backfill"`.
- **Hard boundaries:** Screen lock, session disconnect/logoff, and system suspend close active desktop generations immediately so no time is attributed across unavailable gaps.
- **Explicit consent controls:** `lifeos pause`, `lifeos resume`, `lifeos stop`, opt-in `lifeos autostart enable|disable`, opt-in `lifeos sync enable|disable`, opt-in `lifeos automation consent|revoke`, and separate `lifeos focus enable-remote-control --i-verified-device-safety` (OFF by default).

## IPC, mTLS & Automation Security

- **Named Pipe Security (Windows IPC):**
  - Pipe path includes owner SID (`\\.\pipe\LifeOS.<SID>`), `FILE_FLAG_FIRST_PIPE_INSTANCE`, `PIPE_REJECT_REMOTE_CLIENTS`, explicit SDDL DACL `D:P(A;;GA;;;<SID>)`, and `GetNamedPipeClientSessionId` verification.
  - Typed length-prefixed (`u32` LE, max 256 KiB) JSON envelopes (`v = 1`), single-writer SQLite transactions (`WAL`, `synchronous=FULL`, `foreign_keys=ON`).
- **Mutual TLS 1.3 (`lifeos-sync`):**
  - TLS 1.3 only (`TLS13`), `WebPkiClientVerifier` requiring ECDSA P-256 client certs signed by LifeOS local CA, zero session tickets (`send_tls13_tickets = 0`), 5s socket timeouts, max 8 concurrent connections, max 256 KiB frame.
  - Every HTTP route checks BOTH client certificate fingerprint AND active scoped grant (`usage:write`, `snapshot:read`, `focus:receive`, `focus:status`). Revoking a peer (`lifeos sync revoke`) drops active TCP sockets immediately and rotates the grant epoch.
  - Pairing invites are 256-bit random tokens with 120s TTL, 5 wrong-attempt lockout, CSR fingerprint binding, and anti-scope-escalation enforcement.
- **Automation & Focus Lease Safety (`M7` / `M8-04`):**
  - Consent and `focus_control_feature_enabled` both default to `0`.
  - Allowlisted declarative triggers/actions only (no raw scripting, no enforcement from Plan Execution Score).
  - Historical/`backfill`/`replay`/`reclass` events never execute live actions.
  - Remote focus commands use nonce-bound fresh polls (`<= 15s` RTT window), capped monotonic TTL (`<= 120s`), and local emergency stop tombstones on Android.

## Known Limitations

1. **Same-user Windows processes:** Any process under the same owner SID and Windows session can call the named pipe.
2. **At-rest DB encryption:** `lifeos.db` relies on per-user `%LOCALAPPDATA%` Windows ACLs rather than SQLCipher; sync private keys *are* DPAPI-encrypted (`CryptProtectData`).
3. **Partial interval deletion:** Full online backup, JSONL export, and peer-scoped sync `revoke --purge` are implemented; arbitrary local-desktop time-range tombstone deletion remains open.
4. **Physical hardware verification:** Physical lock/sleep, mixed-DPI wallpaper, Chromium store loading, and Redmi Note 10S 7-day pilot require owner execution per `docs/tests/windows-manual-checklist.md`, `v1-manual-checklist.md`, and `v2-manual-checklist.md`.

