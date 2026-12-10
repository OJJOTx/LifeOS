# LifeOS — Phase 03: Technology stack selection
**Date:** 2026-12-10  
**Status:** Recommended architecture stack; selection provisional until equivalent Windows prototypes meet the acceptance gates.  
**Baselines:** [Phase 1](https://chatgpt.com/library?file_id=libfile_0756e6045c8c819194798214060b9b28&account_id=personal), [Phase 2](https://chatgpt.com/library?file_id=libfile_8a1b465cdf2c8191815ee4911269d21b&account_id=personal).  
**Known hardware:** HP ProBook 445R G6, Ryzen 5 3500U, four cores/eight threads, 16 GB dual-channel RAM (13.9 GB usable in prior report), Windows 10 Pro x64 build 19045 (22H2). Assumed unchanged; no live inspection of the user's machine. This research environment is Linux and was not suitable for a Windows performance benchmark; Rust and .NET toolchains were not present. No Windows measurements or feature-complete prototypes were produced.

## 1. Decision
Recommend **Rust for the LifeOS Core Engine and Windows Agent**, using Cargo workspace, a pinned stable Windows MSVC toolchain and a small native runtime. SQLite is the local authoritative storage; use rusqlite. The first version is a normal-user at-login agent with a headless core; later separate service host can use same core library. The dashboard may be a separate Tauri 2/TypeScript application, never a permanent WebView burden for tracking. Android remains Kotlin, browser extensions TypeScript, and existing Student Tracker uses its own existing stack through typed local APIs. Do not rewrite integrations in Rust or choose every UI framework now. Go is the fallback if native Rust complexity blocks delivery. C#/.NET is a strong contender if the target moves to a currently supported Windows version or OS support constraints change.

Why Rust: explicit Windows 10 toolchain compatibility; no tracing garbage collector; compile-time safety in safe code; direct native Windows bindings; mature SQLite and IPC ecosystem; substantial alignment with ActivityWatch's Rust implementation. This does not prove lower memory or CPU in a particular implementation. Workload-specific testing is required.

## 2. Compatibility and support
- Windows 10 Home/Pro 22H2 standard support ended 2025-10-14. ESU is a separate limited security update program; whether the user has any ESU coverage is unknown. A toolchain supporting Windows 10 does not make the OS itself supported or safe.
- Microsoft's modern .NET Windows support matrix as of research lists certain Windows 10 Enterprise/LTSC builds (21H2, 1809, 1607, etc.), not Windows 10 Pro 22H2. .NET 10 LTS can be technically runnable on 22H2 without being officially supported; do not imply it cannot run. Native AOT does not bypass the official support matrix. Do not select .NET Framework or unsupported older modern .NET merely to retain obsolete OS support.
- Rust x86_64-pc-windows-msvc is Tier 1 with host tools and Windows 10+ client requirement in current Rust platform docs. Windows MSVC linker/C++ build tools and SDK are development requirements; exact toolchain availability/support on the user's EOL OS must be checked. Prefer maintained Windows CI/build host if local tools fail. Don't assume Windows 10 supports every crate or SDK API; test real Win10 runtime. Use baseline x64 instructions, no target-cpu=native distribution assumption.
- Go official Windows minimum requirements list Windows 10+ / Windows Server 2016+. Current release history lists Go 1.27 released 2026-08-19; choose current patched supported release if evaluated (Go supports two current major branches, not multiyear LTS).
- Windows updates and OS migration are distinct decisions. Do not make LifeOS internet-facing by default.

Sources:
https://learn.microsoft.com/en-us/lifecycle/products/windows-10-home-and-pro
https://learn.microsoft.com/en-us/dotnet/core/install/windows
https://github.com/dotnet/core/blob/main/release-notes/10.0/supported-os.md
https://doc.rust-lang.org/stable/rustc/platform-support/windows-msvc.html
https://go.dev/wiki/MinimumRequirements
https://go.dev/doc/devel/release

## 3. Comparative evaluation
Ratings are qualitative engineering judgments, not measurements.
| Criterion | Rust | C# / modern .NET | Go |
|---|---|---|---|
| Windows 10 x64 platform status | Supported toolchain target | 22H2 Pro missing from official OS matrix | Supported toolchain target |
| Native Win32 | Excellent breadth via Microsoft bindings, unsafe FFI wrappers | Excellent CsWin32/PInvoke, SafeHandle, managed wrappers and COM | Good syscall bindings; desktop callback/thread management more manual |
| Service lifecycle | windows-service crate with SCM event handling or direct Windows bindings | Microsoft.Extensions.Hosting.WindowsServices and BackgroundService | golang.org/x/sys/windows/svc and mgr |
| IPC | Tokio Windows pipes plus explicit ACL/identity handling | System.IO.Pipes, NamedPipeServerStream/ACL API | microsoft/go-winio with Windows ACL support |
| Runtime footprint | Native, no tracing GC; allocator, async runtime and dependencies still cost memory | JIT + CLR or Native AOT; GC still present in Native AOT | Static-ish native Go binary includes runtime, scheduler, GC |
| Concurrency | Strong ownership/Send/Sync, explicit channels, cancellation | async/await, channels, mature worker abstractions | Goroutines, contexts, channels; pin Win32 callback/message-loop OS thread |
| Persistence | rusqlite native bundled SQLite, dedicated blocking DB worker | Microsoft.Data.Sqlite lightweight provider, managed/runtime and native SQLite dependencies | modernc.org/sqlite (transpiled, no cgo) or mattn/go-sqlite3 (cgo, C toolchain) |
| APIs | Axum/Tokio, optional, not required for MVP | ASP.NET Core or minimal IPC only | net/http, stdlib strong |
| Reliability | Compile-time memory and concurrency checks; unsafe/FFI, panics, leaks and logic errors remain risks | Managed safety, convenient diagnostics; GC and interop lifetime risks | Managed/GC safety, race detector, simple concurrency; races and OS callback hazards remain |
| Developer productivity | Steeper learning curve and compile time; small safe abstraction layer and tests reduce burden | Best mature Windows support library ergonomics | Fast iterative dev, simple network services |
| UI optional | Separate Tauri, native tray; no WebView in core | WPF/WinForms/tray or separate web UI | Fewer convenient native Windows GUI integrations |
| Phase 1 code alignment | Highest aw-server-rust and aw-tauri | Port algorithms independently | Port algorithms independently |
| Portability | Core crates portable, adapter platform-specific | Modern .NET portable except Windows APIs | Core portable; target adapter Windows |

For this user, compatibility, low idle overhead and native Windows API access are decisive. Developer simplicity is meaningful too, so do not split the core into multiple languages in MVP. C# can be more convenient if the OS support issue is resolved. Go remains viable, especially for a headless sync server, but keeping one Rust backend is preferred over adding a separate language without reason. C++ has excellent native access and deterministic resources but more manual memory safety and build/dependency burden; no compelling reason to choose it over Rust for this personal project. Python/Node.js are excellent for experiments/UI/integrations, not the chosen resident core; no claims that they are inherently incapable.

### Resource mechanics
Rust safe ownership and RAII provide deterministic destructor execution under ordinary control flow but do not prevent memory growth (e.g. retained caches, Arc cycles, leaks via unsafe, unbounded event queue). No GC does not guarantee zero pauses. Go GC explicitly trades memory and CPU; GOMEMLIMIT is soft. .NET workstation GC is more appropriate to small desktop loads than assuming server GC; Native AOT eliminates JIT but not GC. AOT has trimming/dynamic-code/COM limitations; validate every dependency and publish artifact. Avoid .NET as deployment choice solely on microbenchmark numbers. 
Sources: https://doc.rust-lang.org/book/ch04-00-understanding-ownership.html ; https://go.dev/doc/gc-guide ; https://learn.microsoft.com/dotnet/standard/garbage-collection/workstation-server-gc ; https://learn.microsoft.com/en-us/dotnet/core/deploying/native-aot/ ; https://learn.microsoft.com/en-us/dotnet/core/extensions/windows-service ; https://github.com/microsoft/CsWin32 ; https://learn.microsoft.com/en-us/dotnet/standard/data/sqlite/ ; https://pkg.go.dev/golang.org/x/sys/windows/svc ; https://github.com/microsoft/go-winio ; https://pkg.go.dev/modernc.org/sqlite .

## 4. ActivityWatch technical evidence
Re-inspected actual manifests:
- https://github.com/ActivityWatch/aw-server-rust/blob/master/aw-server/Cargo.toml uses Rocket 0.5, serde, serde_json, chrono, regex, UUID and shared aw-datastore/aw-transform/aw-query.
- https://github.com/ActivityWatch/aw-server-rust/blob/master/aw-datastore/Cargo.toml uses rusqlite 0.37 with chrono/serde_json/backup, bundled SQLite by default, crossbeam-channel. SQLCipher feature is optional and adds build/dependency overhead; not selected for LifeOS yet.
- https://github.com/ActivityWatch/aw-server-rust/blob/master/Cargo.toml organizes the components in a Cargo workspace.
- https://github.com/ActivityWatch/aw-tauri/blob/master/src-tauri/Cargo.toml uses Rust + Tauri 2, Tokio, serde, Windows-specific winapi 0.3.9 and project Rust server embedded. It is an architecture reference, not a reason to load a GUI in our engine.
- https://github.com/ActivityWatch/aw-tauri/blob/master/src-tauri/src/manager.rs uses Windows Job Objects for subprocess lifecycle.
Snapshot blob SHAs: server manifest 81e0c4f787087c8cac7f4004c127b59148c09a8a; datastore manifest d5231f6478ffebc6b066a253531f12d912e4130f; workspace 28d8a7c77acb3a15b8a85303c40e01ec9d54fdbd; Tauri manifest fcab3b4102cd05f88f1da18e25f98683e6656f67; manager fb6e782a381a91b8ed2a213cf86019b5a5e60b58. Default-branch source, not necessarily same stable release, no direct code copied. Independently implement simple algorithms; if copying/adapting files from ActivityWatch, follow MPL 2.0 and dependency-specific licenses, tracked in notices/source provenance. No requirement to use exact upstream dependency versions or Rocket.

## 5. Recommended stack
| Responsibility | Choice | Notes |
|---|---|---|
| Core and native host | Rust stable, edition 2024, x86_64-pc-windows-msvc | Pin exact tested toolchain in rust-toolchain.toml, Cargo.lock committed |
| Windows FFI | windows-rs (windows or windows-sys as needed) | Prefer one binding family for own Windows module, feature-gate required namespaces; small RAII wrappers, security descriptors and API errors |
| Event loop | Dedicated native Win32 message-loop thread | SetWinEventHook out-of-context, WTS + power + shutdown messages, bounded event handoff |
| Async orchestration | Tokio, limited features | Start lean (rt, sync, time, net, io-util, macros as needed); multi-thread runtime only if justified. No blocking DB/WMI work on async/Win32 callbacks |
| Bounded event pipeline | tokio::sync::mpsc and oneshot; watch for live state | Separate durable queue, idempotent ingest, bounded subscribers; sync channel/dedicated DB worker when appropriate, explicit backpressure |
| Storage | SQLite via rusqlite bundled + backup | One writer, WAL, indexes, prepared statements, migrations, backup; no large ORM; Phase 4 schema |
| Serialization/contracts | serde + serde_json | Versioned typed DTOs, validate sizes; no plaintext sensitive fields in logs |
| IDs + time | uuid, chrono | Stable ordered IDs/sequence and UTC, independent monotonic Windows times, don't conflate event order with wall time |
| Rule matching | regex | Compile once/cache; explicit rule precedence, later phases |
| Logging | tracing + tracing-subscriber (rotation strategy optional) | Structured redacted logs; no infinite log growth or automatic telemetry |
| Errors | thiserror (library), anyhow where suitable in hosts | Typed recovery/health errors; avoid unwrap on live event paths |
| Local IPC | tokio::net::windows::named_pipe / explicit Windows ACL | Authenticate Windows owner and session, reject remote, framed size-bounded protocol, durable commits before ACK |
| CLI | Minimal commands; clap if justified | status, pause/resume, query, diagnostics; visible user controls |
| Service host | windows-service, later | SCM dispatch/control status, low-privilege account, not MVP alone |
| Local HTTP | Axum/Tokio (optional) | Only when Student Tracker/browser specifically needs HTTP; loopback scoped auth, no wildcard CORS |
| Tray | Small Win32 tray or tray-icon crate candidate | No permanent WebView |
| Dashboard | Tauri 2 + TypeScript, optional later | Separate process; Windows WebView2 requirement. UI framework deferred; reuse existing front-end skills |
| Browser | TypeScript WebExtension + native messaging candidate | Permission/consent and durable queue; no browser content/screenshot collection |
| Android | Kotlin existing Arrest Me/companion | Separate app, typed device protocol |
| Installer | Native per-user package, appropriate later installer (MSI/WiX etc.) | No privileged persistent installation before explicit opt-in; sign releases if feasible, uninstall preserves history unless requested |

MS docs and crate references:
https://github.com/microsoft/windows-rs
https://github.com/microsoft/windows-rs/issues/5445 (Nov 2026 note: binding crate generation direction/version changes; pin compatible releases, don't chase unreleased master)
https://docs.rs/windows-service/latest/windows_service/
https://docs.rs/rusqlite/latest/rusqlite/
https://docs.rs/tokio/latest/tokio/net/windows/named_pipe/struct.ServerOptions.html
https://docs.rs/axum/latest/axum/
https://doc.rust-lang.org/cargo/reference/workspaces.html
https://doc.rust-lang.org/cargo/reference/profiles.html
https://v2.tauri.app/start/prerequisites/

## 6. Logical Rust layout (not yet code)
lifeos/
  Cargo.toml                 workspace and package version/profile settings
  Cargo.lock                 locked resolved dependencies
  rust-toolchain.toml        pinned qualified stable compiler
  crates/
    lifeos-core/             domain, event handling, interval merge, context hooks
    lifeos-storage/          SQLite repository, migrations, transactions
    lifeos-windows/          Win32 adapters, session/power/message loop, safe wrappers
    lifeos-contracts/        typed IPC/API payloads and version negotiation
    lifeos-ipc/              local transport, access control, clients
  apps/
    lifeos-agent/            main MVP host (uses all needed libraries)
    lifeos-service/          later SCM host (without interactive collectors)
    lifeos-cli/              diagnostics and controls; optional separate executable
    lifeos-dashboard/        optional Tauri UI much later
  integrations/
    browser/                 TypeScript
    android/                 adapter/contract, not rewrite Arrest Me
  tests/
    fixtures/                synthetic event traces, no personal browsing data
    windows/                 real session/OS tests
  docs/                      engineering decisions, API contract, deployment

Host composition: thread A Windows message loop -> bounded event channel -> ingestion pipeline -> single DB writer thread -> optional read workers + live snapshots -> IPC clients. One core owning DB; no shared DB writes from GUI. Core modules stay platform agnostic with no direct Win32 symbols; adapters are cfg(windows). Don't overengineer too many processes/crates; grouping small modules is acceptable as long as bounds/interfaces are clear.
Dependency policy: prefer stable crates with active maintenance and acceptable licenses, constrained feature flags, cargo audit/deny + clippy, pin known-good versions and update intentionally. Unsafe code localized to FFI and justified in comments/test, don't assert Rust eliminates all risk. Controlled release build profiles; test default optimizations first, profile binary size/LTO only when needed. Preserve symbols separately for diagnostics.

## 7. Performance gates and equivalent benchmark plan
No real Windows performance numbers are available. The underlying task is low-throughput and often idle, so language microbenchmarks or web-server rankings are not predictive enough. Compare equivalent executable prototypes only if the Rust-first implementation fails gates or selection needs validation. Use Rust, Go and C# normal worker / Native AOT where supported; identical workload+storage semantics. C# on Win10 22H2 technically testable only if it runs but remains unsupported; use supported OS for official comparison. 
Test environment: actual HP laptop with same Windows build, same AC/battery power plan, no unrelated foreground load, same SQLite engine version where possible, same WAL/synchronous policy, equivalent commit boundaries, same logging level, same synthetic input trace and DB size, release binaries, no browser/WebView or UI. Note OS security/Defender, hot/cold start and CPU power profile. Record build sizes including dependencies, compile times separately.
Workloads:
1. Start and health-ready latency (fresh/cold and warm process; repeat 5). 
2. 30 min parked idle/normal awake, same callback/poll/checkpoint rates (foreground polling 2s, idle 5s, checkpoint 10s). 30 min locked, 10 min suspended/resume check.
3. Synthetic fixed trace: alternate apps every 2s, steady app/title repeats, 10-minute idle, lock/resume, forced clock jumps, controlled rapid app switches; compare against exact expected timeline.
4. Preseed 100,000 synthetic event intervals, run same daily/weekly stats queries while ingesting events and request/reply named pipes. Compare same query/SQLite plan and durability. 
5. Controlled crash after checkpoints and before/after ACK; durable queue/replay, no duplicate credited time. Kill test only own prototype.
6. 24h soak, report private bytes trend, missed transitions, queue depth and errors. Battery test separately.
Metrics/gates (targets only, not guarantees):
- Total core+agent average normalized machine CPU <1% while idle; compute delta total process CPU seconds /(wall seconds × logical CPUs)×100. HP prior report 8 threads; log actual logical count. Report p95 sampled CPU too.
- Combined private bytes and working set separately; aim <100 MB for resident core/agent, excluding explicitly optional UI/browser. Primary goal low peak and no persistent growth, not just small binary. Note shared working set overlap.
- Event-driven foreground transition p95 latency <250 ms; reconciliation target 2 s under normal conditions, missed-switch rate from ground truth; do not accrue unknown time.
- Durable checkpoint <=10 s in healthy steady state; return ACK only after commit as applicable. Actual crash data-loss bound depends on commit success/disk.
- Startup under 3 s target on normal SSD; capture startup/ready latency separately.
- Query p95 target <200 ms on seeded typical day/weekly query if indexed, validate separately in Phase 4.
- No invalid interval (negative duration, crossing lock/sleep/exclusion), no cross-user data, correct clean shutdown, no forced wake. Log dropped events and health.
- Still respect all 15 Phase 2 acceptance criteria. Windows APIs and timing behavior cannot be validly benchmarked by substituting Linux binaries or by cross-compiling only. 
Decision rule: prioritize correctness and compatibility gates first; if Rust implementation satisfies footprint, latency, reliability and maintainability, lock it. If Windows bindings/unsafe FFI cause high recurring complexity, reassess Go vs C# on an applicable supported OS; no unnecessary dual-language core.

## 8. Phase 4 handoff
Design exact event schema, sources/streams, typed fields, device/session/process generation identifiers, event ID+sequence/deduplication, raw observation/interval model, privacy boundaries, monotonic+UTC timestamps, SQLite indexed tables and retention/backup; single-writer ingestion and query APIs. Phase 1 compression and Phase 2 lifecycle must become testable invariants. No actual code implementation initiated, no remote access or public repo creation requested.

