# Student Tracker Integration Contract (M3-06 / M3-07)

Typed, read-only observation contract (`contract.ts`) and Electron main/preload adapter reference (`electron-adapter.ts`).

- Authoritative study content, lecture IDs, and completion state remain owned by Student Tracker (`d:\apps\Student-tracker-V3`).
- Bridge fails open when `lifeos-agent` is stopped so Student Tracker functions 100% independently offline.
- Never sends raw filesystem paths, personal notes, or secrets across the named pipe.
