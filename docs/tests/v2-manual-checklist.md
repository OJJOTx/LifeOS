# LifeOS V2 Manual & Hardware Acceptance Checklist (M6–M8)

Complete these physical checks on the target Windows 10 22H2 desktop and Redmi Note 10S before enabling optional remote focus control (`lifeos focus enable-remote-control --i-verified-device-safety`) or declaring a 7-day pilot complete.

## 1. Read-Only Mobile Sync & Pairing (`M6-09`)
- [ ] Enable opt-in sync strictly on private LAN or Tailscale IP (`lifeos sync enable --bind 192.168.x.x:18443` or `127.0.0.1:18443` via `adb reverse`).
- [ ] Confirm binding `0.0.0.0:18443` or a public IP fails cleanly with `SYNC_BIND_REJECTED`.
- [ ] Pair Redmi Note 10S (`ArrestMe` LifeOS module) via `lifeos pair create` -> QR scan/claim -> `lifeos pair approve`.
- [ ] Verify hostile/unenrolled client without valid cert fails TLS 1.3 handshake (`ERR`), and CA-signed unenrolled client receives `403 DENIED`.
- [ ] Verify Wi-Fi disconnect/reconnect preserves queued spans in `PhoneSpool` and resumes cleanly without duplicate intervals or lost ACKs.
- [ ] Verify MIUI Battery Saver / AppOps permission denial emits explicit `unavailable` (`permission` / `missing`) gaps without crashing or silently bridging time.
- [ ] Verify `lifeos sync revoke <peer-id>` immediately drops active TLS connections and blocks subsequent queued operations; `purge` wipes intervals without allowing old op resurrection.

## 2. Managed Focus Safety & Fault Gate (`M7-07`, `M8-04`)
- [ ] Confirm `focus_control_feature_enabled` defaults to `false` on upgrade (`lifeos automation status`).
- [ ] Enable feature flag in a controlled test (`lifeos focus enable-remote-control --i-verified-device-safety`), start a 2-minute session, verify TTL expires safely offline even if `lifeos-agent.exe` is terminated or Wi-Fi disabled.
- [ ] Verify local manual stop on Redmi Note 10S immediately releases the LifeOS lease (`manual_stop`) and denies subsequent renewal attempts.
- [ ] Verify starting an unrelated native `ArrestMe` block session is never overridden by LifeOS (`conflict`), and phone reboot clears/tombstones old LifeOS leases.
- [ ] If any emergency-stop, expiry, or MIUI OEM timing behavior is unreliable, run `lifeos focus disable-remote-control` and keep `M8-04` feature-flagged OFF.

## 3. Resource & Hardware Soak (`M8-03`, `M8-05`)
- [ ] Measure 30 min idle, active browsing/lecture playback/coding, lock/sleep/wake, AC vs battery, and 24h Desktop + 7d Read-Only Mobile soak.
- [ ] Verify `%LOCALAPPDATA%\LifeOS\bin` install/upgrade (`scripts/install-user.ps1`) and clean unregister (`scripts/uninstall-user.ps1`) preserve `lifeos.db` and backups.
