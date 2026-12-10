# LifeOS (V0)

**Status:** V0 local Windows core (M0–M2 in progress). All rights reserved.

LifeOS is a local-first personal operating layer. V0 provides a normal-user Windows background agent (`lifeos-agent.exe`) that records foreground application image names, input presence, desktop session state, and power state into a local SQLite database (`%LOCALAPPDATA%\LifeOS\lifeos.db`), controlled via a CLI (`lifeos.exe`) over an owner-scoped Windows named pipe.

## Privacy & Scope (V0)

- **Local-only:** No network listeners, no cloud sync, no LAN endpoint.
- **No content capture:** V0 never reads window titles, URLs, keystrokes, clipboard, or screenshots. Only lowercase process image file names (e.g. `notepad.exe`) are recorded for observed foreground intervals.
- **Explicit user control:** Pause, resume, stop, backup, and export via `lifeos.exe`. Opt-in autostart only.

## Building (Windows GNU + w64devkit or CI MSVC)

```powershell
cargo build --release
```

## CLI Usage

```powershell
# Start the background agent (detached)
lifeos start

# Check agent status and active streams
lifeos status

# Check database health and SQLite version
lifeos health --integrity

# Inspect timeline for a single stream (never sums across streams)
lifeos timeline --stream foreground --date 2026-12-10

# Pause / resume / stop capture
lifeos pause --minutes 15
lifeos resume
lifeos stop

# Backup or export
lifeos backup C:\path\to\backup.db
lifeos export --from 2026-12-10T00:00:00 --to 2026-12-10T23:59:59 C:\path\to\export.jsonl

# Opt-in autostart at logon
lifeos autostart enable
lifeos autostart status
lifeos autostart disable
```
