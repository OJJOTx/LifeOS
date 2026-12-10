# LifeOS V1 Native Smoke Verification (Windows)

**Date:** 2026-12-10  
**Environment:** Windows 10 Pro 22H2 (build 19045), Rust 1.100.1 (`x86_64-pc-windows-gnu`), w64devkit 2.12.0 (`gcc 16.2.0`), SQLite `3.51.3` (`3051003`)

## Automated Checks (Pre-smoke)

- `cargo fmt --all --check` — passed (0 diffs)
- `cargo clippy --workspace --all-targets -- -D warnings` — passed (0 warnings)
- `cargo test --workspace` — passed cleanly across all crates:
  - `lifeos-contracts`: 4 unit tests (including `response_plan_none_and_some_round_trip`)
  - `lifeos-core`: 4 unit tests (`bus::tests::lagging_subscriber_triggers_full_snapshot_resync` etc.) + 3 `phase05_parity` integration tests (42 Phase 5 checks) + 2 `phase06_parity` integration tests (41 Phase 6 checks)
  - `lifeos-desktop`: 3 `phase09_parity` integration tests (66 Phase 9 checks)
  - `lifeos-ipc`: 1 unit test
  - `lifeos-native-host`: 3 unit tests
  - `lifeos-storage`: 21 `phase04_parity` integration tests (including `v1_upgrade_from_v0_creates_backup_and_preserves_data`)
- `integrations/browser`: `npm run build` (`tsc`) built `dist/background.js`, `dist/sanitizer.js`, `dist/spool.js`
- `cargo build --release` — built `lifeos-agent.exe`, `lifeos.exe`, and `lifeos-native-host.exe`

## Live Native Smoke Session (`lifeos.exe` + `lifeos-native-host.exe`)

1. **Agent Start & Status:**
   - `.\target\release\lifeos.exe start` -> `lifeos-agent started (pid 18868)`
   - `.\target\release\lifeos.exe status` -> `running: true (pid 18868)`, `paused: false`, `queue_drops: 0, ingest_failures: 0`, all 6 streams listed (`windows.foreground`, `windows.presence`, `windows.desktop_session`, `windows.power`, `windows.browser`, `windows.lecture_playback`)
2. **V0 -> V1 Migration & Integrity (`health --integrity`):**
   - `schema_user_version: 2`, `sqlite: 3.51.3 (3051003)`, `db_size_bytes: 380928`, `integrity_ok: true`
   - Pre-upgrade backup verified: `%LOCALAPPDATA%\LifeOS\lifeos.db.pre_v1.bak` (`331776` bytes), preserving existing V0 intervals (`foreground=44`, `presence=7`, `desktop_session=4`, `power=4`).
3. **Rules & Daily Plan Lifecycle:**
   - `.\target\release\lifeos.exe rules show` -> returned revision `1` starter rules JSON (210 lines)
   - `.\target\release\lifeos.exe plan show --date 2026-12-10` (before set) -> `(no plan configured for date)`
   - `.\target\release\lifeos.exe plan set --date 2026-12-10 --target-minutes 120 --window 09:00-17:00 --break 13:00-14:00 --task "bio1:4:Lecture 04" --task "quiz1:1:Practice Quiz"` -> created `plan a6701e86-42fc-4303-8388-bfeb8d1e33c3`, `rev=1 finalized=false target_min=120 windows=1 breaks=1 outcomes=2`
   - `.\target\release\lifeos.exe snapshot --date 2026-12-10 --show-score` -> `seq=1 status=in_progress plan_rev=1 rule_ver=1 paused=false aligned_min=Some(0) target_min=Some(120) outcomes=Some(0)/Some(2)`
   - `.\target\release\lifeos.exe plan finalize --date 2026-12-10 --expected-revision 1` -> `rev=2 finalized=true`
4. **Native Messaging Host & Sanitization (`lifeos-native-host.exe`):**
   - Frame 1 (`url=https://user:secret@www.youtube.com/watch?v=BIO_TEST_01&token=secret`, `incognito=false`) -> `{"ok":true,"protocol_version":1,"coverage":"observed","message":"browser_recorded"}`
   - Frame 2 (`url=https://private.example/secret`, `incognito=true`) -> `{"ok":true,"protocol_version":1,"coverage":"redacted","message":"browser_recorded"}`
   - `lifeos-native-host.exe` exit code: `0`
   - `.\target\release\lifeos.exe timeline --stream browser` -> `windows.browser observed state=focused_tab subject=-`; secret-leak check verified 0 occurrences of `"secret"`.
5. **Opt-in Wallpaper Preview (Desktop Untouched):**
   - `.\target\release\lifeos.exe wallpaper preview "$env:TEMP\lifeos-v1-preview.png" --theme midnight` -> rendered `1920x1080`, `181481` bytes, verified PNG header `89 50 4E 47 0D 0A 1A 0A`, temporary file deleted.
   - `.\target\release\lifeos.exe wallpaper status` -> `enabled=false privacy_hidden=false theme=midnight allow_aliases=false show_score=false`
6. **Clean Shutdown:**
   - `.\target\release\lifeos.exe stop` -> `ok=true: stopping`
