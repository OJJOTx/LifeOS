# LifeOS V0 Threat Model & Consent Design (M0-05)

**Scope:** V0 local Windows core (`M0`–`M2`).

## Trust Boundaries & Assets

- **Assets:** Local activity database (`%LOCALAPPDATA%\LifeOS\lifeos.db`), redacted agent logs (`%LOCALAPPDATA%\LifeOS\logs\agent.log`), and control/status operations over the local named pipe (`\\.\pipe\LifeOS.<SID>`).
- **No Network Exposure:** V0 opens zero listening sockets and makes zero outbound network connections. This is mandatory given Windows 10 22H2 EOL status (see `docs/environment.md`).
- **Owner-Only Collection:** `lifeos-agent.exe` runs as the logged-in non-elevated owner user. It uses `NOTIFY_FOR_THIS_SESSION` and `WINEVENT_SKIPOWNPROCESS` and never reads input or windows from other Windows sessions.

## Privacy & Minimality

- **No titles, keystrokes, clipboard, or screen content:** V0 records only lowercased executable image filenames (`notepad.exe`), input recency (`input_seen` / `no_input`), desktop session state (`unlocked` / `locked` / `disconnected`), and power state (`ac` / `battery` / `unknown`).
- **Hard boundaries:** Screen lock, session disconnect/logoff, and system suspend close active `foreground`/`presence` generations immediately so no time is attributed across unavailable gaps.
- **Explicit consent controls:** `lifeos pause [--minutes N]`, `lifeos resume`, `lifeos stop`, and opt-in `lifeos autostart enable|disable`. Intentional `stop` exits cleanly and is not restarted.

## IPC Security & Known V0 Limitations

- **Named Pipe Security:**
  - Pipe path includes the owner's SID: `\\.\pipe\LifeOS.<SID>`.
  - First instance uses `FILE_FLAG_FIRST_PIPE_INSTANCE` to prevent pipe squatting.
  - Created with `PIPE_REJECT_REMOTE_CLIENTS` and an explicit SDDL DACL `D:P(A;;GA;;;<SID>)` granting access only to the owner SID.
  - On each connection, the server checks `GetNamedPipeClientSessionId` equals the agent's own Windows session ID and disconnects mismatches.
  - Messages are length-prefixed (`u32` LE, max 256 KiB), versioned (`v = 1`), and strictly typed (no arbitrary SQL, shell execution, or file writes outside explicit backup/export commands).
- **Known V0 Limitations:**
  1. **Same-user processes:** Any process running under the same owner SID and Windows session can connect to the V0 pipe (per-application grants and caller process verification are scheduled for M3).
  2. **Blocking read timeout:** V0 pipe handler threads use synchronous Win32 pipe reads without a per-read socket/pipe timeout (max 4 concurrent instances). A malicious same-user process holding 4 connections open could block new CLI connections until closed; mitigated by owner-only DACL and session check, and slated for overlapped/async I/O in M3.
  3. **Filesystem ACLs & Encryption:** `%LOCALAPPDATA%\LifeOS` inherits standard per-user `%LOCALAPPDATA%` Windows ACLs. At-rest database encryption is not implemented or claimed in V0.
  4. **Deletion:** Full online backup and JSONL export are implemented in V0; partial date/interval deletion with tombstone fences (`M1-07`) is deferred.
