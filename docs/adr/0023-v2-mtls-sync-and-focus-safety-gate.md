# ADR 0023: V2 mTLS Mobile Sync, Private-Bind Fence & Focus Safety Gate

- **Status:** Accepted (2026-12-10)
- **Milestones:** M6, M7, M8

## Decision

1. **TLS 1.3-only mTLS via `rustls` + `ring` + `rcgen` (ECDSA P-256) with DPAPI key storage:**
   - Selected `rustls` (`TLS13` only, client authentication required, `send_tls13_tickets = 0`) backed by `ring` rather than OpenSSL so all binaries build self-contained on both `x86_64-pc-windows-gnu` (`w64devkit`) and `x86_64-pc-windows-msvc` CI.
   - Server & CA private keys are protected at rest via Windows DPAPI (`CryptProtectData` with `CRYPTPROTECT_UI_FORBIDDEN`) under `%LOCALAPPDATA%\LifeOS\pki\`.
2. **Private-Network Bind Fence & Default-Disabled Server:**
   - `sync.enabled` defaults to `false`.
   - `SyncEnable` strictly enforces `is_allowed_private_bind(ip)`: loopback (`127.0.0.1`, `::1`), RFC1918 LAN (`10/8`, `172.16/12`, `192.168/16`), Tailscale CGNAT (`100.64.0.0/10`), and IPv6 ULA (`fc00::/7`). Binding `0.0.0.0`, `::`, or public IPs is unconditionally rejected (mandatory on Windows 10 22H2 EOL hosts).
3. **Single SQLite Writer Preserved:**
   - `MtlsServerHandle` request threads forward HTTP/mTLS requests via `AgentMsg::SyncHttp` into `lifeos-agent`'s single writer loop (`Storage` at `user_version = 3`), preventing lock contention or invariant bypass.
4. **Two-Step Consent & Focus Control Safety Gate (M7-07 / M8-04):**
   - `automation_state.consent` defaults to `0` (disabled).
   - `automation_state.focus_control_feature_enabled` defaults to `0` (disabled) independently of general consent and requires an explicit safety acknowledgment (`--i-verified-device-safety`) only after owner verification on the target Redmi Note 10S.
   - Automated focus control never triggers from historical/`backfill` events, Plan Execution Score, or raw user scripts.
