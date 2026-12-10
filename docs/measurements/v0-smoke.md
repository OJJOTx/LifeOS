# LifeOS V0 — Native Release Smoke Test & Idle Measurements

**Date:** 2026-12-10  
**Target Host:** HP ProBook 445R G6 (AMD Ryzen 5 3500U, 4C/8T, ~13.9 GiB usable RAM, Windows 10 Pro 22H2 build 19045)  
**Binaries:** `target\release\lifeos.exe` (3,030,061 bytes) & `target\release\lifeos-agent.exe` (5,039,005 bytes)  
**Toolchain:** Rust `1.100.1` (`x86_64-pc-windows-gnu`) + `w64devkit` `v2.12.0` (`gcc 16.2.0`)

## 1. Functional Smoke Results

1. **Start & Status (`lifeos start`, `lifeos status`)**:
   - Agent started detached (`pid 13024`, exit `0`).
   - Status reported 4 active streams with open generations: `windows.foreground`, `windows.presence` (`active`), `windows.desktop_session` (`unlocked`), and `windows.power` (`ac`), `queue_drops: 0`, `ingest_failures: 0`.
2. **Foreground Trace (`Start-Process notepad`, 15s wait, `Stop-Process`, 12s wait, `lifeos timeline --stream foreground`)**:
   - Observed intervals:
     - `2026-12-10 10:44:12 -> 10:44:12 (0.2s) unknown subject=no_foreground`
     - `2026-12-10 10:44:12 -> 10:44:14 (1.8s) observed state=focused subject=notepad.exe`
     - `2026-12-10 10:44:14 -> 10:44:33 (19.1s) unknown subject=no_foreground`
   - Single-stream totals: `notepad.exe (observed) 1.8s`, `no_foreground (unknown) 19.2s`.
3. **Database Health (`lifeos health --integrity`)**:
   - `sqlite: 3.51.3 (3051003)`
   - `source_id: 2026-03-13 10:38:09 737ae4a34738ffa0c3ff7f9bb18df914dd1cad163f28fd6b6e114a344fe6d618`
   - `schema_user_version: 1`, `integrity_ok: true`
4. **Pause & Resume (`lifeos pause --minutes 1`, `lifeos resume`)**:
   - `pause` closed `windows.foreground` and `windows.presence` (`gen=closed`) while keeping `windows.desktop_session` and `windows.power` open.
   - `resume` opened fresh generations for `windows.foreground` and `windows.presence`.
5. **Online Backup (`lifeos backup`)**:
   - Written to `%TEMP%\lifeos-backup.db` with `integrity_ok=true`, then deleted after verification.
6. **Clean Stop (`lifeos stop`, then `lifeos status`)**:
   - `stop` returned `ok=true: stopping` (exit `0`).
   - Subsequent `lifeos status` returned `lifeos-agent is not running` with exit code `2`.
7. **Crash Recovery (`Stop-Process -Name lifeos-agent -Force`, then `lifeos start`)**:
   - On restart (`pid 14652`), `%LOCALAPPDATA%\LifeOS\logs\agent.log` recorded `closed 4 stale generations as restart` before opening new generations, followed by a clean `lifeos stop`.
8. **Opt-in Autostart (`lifeos autostart enable|status|disable`)**:
   - `enable` succeeded via Task Scheduler (`LifeOS-Agent`, `task_scheduler=true, hkcu_run=false`).
   - `disable` removed the scheduled task (`task_scheduler=false, hkcu_run=false`), leaving autostart disabled.

## 2. 60-Second Idle Resource Sampling

Sampled `Get-Process lifeos-agent` 12 times at 5-second intervals over `60.19s` wall time (agent idle with 10s DB checkpoints):
- **CPU time delta:** `0.0000s` (`0.0000%` machine CPU across 8 logical processors; below the Windows 15.6ms process CPU accounting quantum during this 60s window)
- **Working Set:** `11.05 MiB` min / `11.08 MiB` max
- **Private Bytes (`PrivateMemorySize64`):** `2.16 MiB` min / `2.22 MiB` max

*Note:* This is a 60-second idle smoke measurement only; 24-hour soak, rapid-switch callback p95 latency, lock/sleep/UWP/elevated-app scenarios, and disk I/O profiling remain open in `docs/tests/windows-manual-checklist.md` (`M2-08`, `M2-09`).
