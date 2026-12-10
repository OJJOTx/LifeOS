# ADR-0022: Defer V1 GUI Dashboard (M5-06) and Use Pure-Rust PNG Wallpaper Renderer

**Status:** Accepted  
**Date:** 2026-12-10  
**Related:** ADR-12, M5-03, M5-06

## Context

`M5-06` (on-demand Tauri/WebView2 dashboard) is `P1` optional in the implementation plan when CLI + native tray provide the required controls. Additionally, the owner prefers lightweight local dependencies without installing heavy GUI toolchains on Windows 10.

## Decision

- **Defer `M5-06` dashboard UI:** V1 provides full daily plan, snapshot, override, rule inspection, and wallpaper control through `lifeos.exe` CLI plus the native `Shell_NotifyIconW` system tray menu (`Pause 15m` / `Resume`, `Toggle Wallpaper Privacy`, `Quit LifeOS`).
- **Pure-Rust still-image renderer (`M5-03`):** `lifeos-desktop` renders static PNG wallpapers using `png` + `ab_glyph` (loading `C:\Windows\Fonts\segoeui.ttf` / `segoeuib.ttf` when present, with a deterministic built-in bitmap glyph fallback for headless/Linux tests), written atomically via temp file + rename.
- **No permanent WebView process:** Zero background browser/WebView runtime in `lifeos-agent.exe`.

## Consequences

- `lifeos-desktop` compiles and passes all 66 Phase 9 parity tests on both Windows and Linux CI without COM or Direct2D test dependencies.
- `IDesktopWallpaper` COM integration remains strictly isolated under `#[cfg(windows)]` and opt-in disabled by default.
