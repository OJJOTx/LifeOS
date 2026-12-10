# LifeOS Per-User Packaging, Upgrade & Uninstall Guide (M8-01)

## Install / Update

LifeOS deploys per-user into `%LOCALAPPDATA%\LifeOS\bin` with zero Administrator privileges required:

1. Build release binaries:
   ```powershell
   cargo build --release
   ```
2. Install or upgrade safely (automatically stops any running agent, creates an online backup `lifeos.db.pre_install_<timestamp>.bak`, and updates binaries):
   ```powershell
   powershell -ExecutionPolicy Bypass -File .\scripts\install-user.ps1
   # Optional opt-in logon autostart:
   powershell -ExecutionPolicy Bypass -File .\scripts\install-user.ps1 -EnableAutostart
   ```
3. Schema upgrades (`V0 -> V1 -> V2`, `user_version 1 -> 2 -> 3`) run automatically on agent start after creating `.pre_v1.bak` and `.pre_v2.bak` verified with `PRAGMA integrity_check` and `PRAGMA foreign_key_check`.

## Uninstall

- **Remove binaries & OS registrations while preserving history/database:**
  ```powershell
  powershell -ExecutionPolicy Bypass -File .\scripts\uninstall-user.ps1
  ```
  This stops `lifeos-agent.exe`, removes the `LifeOS-Agent` scheduled task / HKCU Run fallback, deletes Chrome/Edge native messaging registry keys & manifests, and deletes `%LOCALAPPDATA%\LifeOS\bin`, leaving `lifeos.db` and backups untouched.
- **Full removal including all local history, PKI, and backups:**
  ```powershell
  powershell -ExecutionPolicy Bypass -File .\scripts\uninstall-user.ps1 -DeleteData
  ```
- You can also unregister autostart and browser native-host keys directly from the CLI without removing binaries:
  ```powershell
  .\target\release\lifeos.exe uninstall-registration
  ```
