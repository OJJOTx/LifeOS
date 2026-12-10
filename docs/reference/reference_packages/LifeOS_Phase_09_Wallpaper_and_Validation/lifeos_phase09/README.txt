LifeOS Phase 9 original smart-wallpaper reference prototype.
Requires Python 3.10+ and Pillow (tested Python 3.12 / Pillow 13.0, system zoneinfo).
Run: python validate.py
Render: python render_wallpaper.py --width 1920 --height 1080 --theme midnight --mode focus --output wallpaper.png
Other modes: daily, break, review, rest, privacy, offline; theme paper. Optional LIFEOS_FONT_REGULAR / LIFEOS_FONT_BOLD environment values for fonts (not bundled).
Includes 4 synthetic PNG previews and actual 66-test log, warm-render benchmark log.
Files are image generation only; do NOT apply or change OS wallpaper. Mock ownership, full snapshots, synthetic data and offline rendering only. Native Win32 COM, real DPI/shell, IPC, crash journal, tray/dashboard binaries, privacy OS caching and user hardware testing not implemented. See engineering report.
