# ADR-0019: Opt-In At-Login Autostart via Task Scheduler with HKCU Run Fallback

**Status:** Accepted  
**Date:** 2026-12-10  
**Related:** ADR-01, M2-07

## Context

`lifeos-agent.exe` must support explicit, user-opt-in at-login startup without requiring administrator/UAC prompts, without duplicating running instances, and without defeating deliberate `lifeos stop`.

## Decision

- `lifeos autostart enable` creates a per-user Windows Task Scheduler task named `LifeOS-Agent` via `schtasks /Create /XML` using `LogonTrigger` (`<UserId>` current user), `<LogonType>InteractiveToken</LogonType>`, `<RunLevel>LeastPrivilege</RunLevel>`, `<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>`, and `<RestartOnFailure>` (3 retries at 1-minute intervals — triggered only on non-zero/crash exit, while deliberate `lifeos stop` and `WM_ENDSESSION` exit with code `0`).
- If `schtasks /Create` fails (e.g., restricted enterprise/local policy), `lifeos autostart enable` falls back to setting `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` value `LifeOS`.
- `lifeos autostart disable` removes only `LifeOS-Agent` (Task Scheduler) and `LifeOS` (`HKCU\...\Run`).

## Native Verification

Verified on Windows 10 Pro (non-elevated owner shell): `schtasks /Create /TN "LifeOS-Agent"` succeeded directly without UAC (`task_scheduler=true, hkcu_run=false`), and `lifeos autostart disable` removed it cleanly (`task_scheduler=false, hkcu_run=false`). Autostart was left disabled after verification so the owner controls opt-in.
