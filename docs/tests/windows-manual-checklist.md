# LifeOS V0 — Windows Manual Verification Checklist (M2-08 / M2-09)

Run these checks interactively on the target Windows machine using `target\release\lifeos.exe`.
Do **not** mark `M2-08` or `M2-09` as Done in `docs/STATUS.md` until these physical scenarios are verified.

| # | Scenario | Procedure | Expected Result | CLI Command to Verify |
|---|---|---|---|---|
| 1 | Lock / Unlock | Press `Win+L`, wait 15s, unlock and return to desktop. | `windows.foreground` and `windows.presence` close with `lock` (no time attributed while locked); `windows.desktop_session` records `locked`; unlock opens fresh generations. | `lifeos timeline --stream session` and `lifeos timeline --stream foreground` |
| 2 | Sleep / Resume | Put laptop to sleep for >=1 min, wake and unlock. | All 4 streams close with `suspend` at sleep time; sleep duration appears as an unattributed gap; fresh generations open on resume. | `lifeos timeline --stream power` and `lifeos health` |
| 3 | Hibernate | Hibernate laptop, power back on and unlock. | Same hard-boundary gap behavior as sleep (`suspend` / `restart` depending on fast startup). | `lifeos timeline --stream power` |
| 4 | RDP / Switch User Disconnect | Connect/disconnect via RDP or switch user, wait 15s, reconnect. | `foreground` and `presence` close with `disconnect`; `desktop_session` shows `disconnected`; no activity from another user session is captured. | `lifeos timeline --stream session` |
| 5 | Elevated App (Task Manager) | Focus Task Manager (`taskmgr.exe`) or an elevated PowerShell window for 10s. | Non-elevated agent handles access denial gracefully without privilege escalation or crash (`unknown` / `access_denied` or image query if allowed). | `lifeos timeline --stream foreground` |
| 6 | UWP App | Focus Windows Settings and Calculator for 10s each. | `ApplicationFrameHost.exe` resolves child UWP process image name (`systemsettings.exe`, `calculatorapp.exe`). | `lifeos timeline --stream foreground` |
| 7 | Rapid Window Switches | Rapidly `Alt+Tab` between 3+ windows over 15s, then wait 12s. | Transitions captured immediately via `SetWinEventHook` and reconciled cleanly without `queue_drops` growth. | `lifeos status` and `lifeos timeline --stream foreground` |
| 8 | Input Idle (>=180s) | Leave mouse/keyboard untouched for >190s while unlocked, then move mouse. | `windows.presence` transitions from `active` to `idle` and back to `active` upon input. | `lifeos timeline --stream presence` |
| 9 | Clock / Timezone Jump | Advance or shift Windows system clock by >=1 minute, wait 15s, restore clock. | `ClockJumpDetector` closes open generations with `clock_jump` and opens new generations with updated UTC anchors; zero negative durations. | `lifeos health` and `lifeos timeline --stream foreground` |
| 10 | Cancel Shutdown | Open an app with unsaved text, trigger Windows restart/shutdown, then click **Cancel**. | Agent handles `WM_QUERYENDSESSION` / `WM_ENDSESSION(FALSE)` cleanly and stays running (`status` still responds). | `lifeos status` |
| 11 | 24-Hour Soak | Run `lifeos start` (and optionally `lifeos autostart enable`) for 24h of normal laptop usage. | `integrity_ok=true`, `ingest_failures=0`, bounded RAM/CPU, no silent gaps while awake and unpaused. | `lifeos health --integrity` and `Get-Process lifeos-agent` |
| 12 | ActivityWatch Comparison (Optional) | Run ActivityWatch alongside `lifeos-agent` for 30 minutes of normal work. | Compare per-app foreground durations (accounting for AFK/lock differences and LifeOS's title-free privacy boundary). | `lifeos timeline --stream foreground` |
