# LifeOS Build & Target Environment (M0-01)

**Recorded:** 2026-12-10

## Target / Development Machine

- **Hardware:** HP ProBook 445R G6
- **CPU:** AMD Ryzen 5 3500U with Radeon Vega Mobile Gfx (4 cores / 8 logical processors)
- **RAM:** 14,928,916,480 bytes (~13.9 GiB usable / 16 GB installed)
- **Display:** AMD Radeon(TM) Vega 8 Graphics, 1920×1080
- **OS:** Microsoft Windows 10 Pro, Version `10.0.19045` (22H2), Build `19045`, 64-bit
- **OS Support Status:** Standard support for Windows 10 22H2 ended 14 October 2025; ESU status unknown/unverified. Per M0-01 / ADR baseline, LifeOS stays strictly local-only with no LAN or network listeners.

## Toolchain

- **Local Dev Host Target:** `x86_64-pc-windows-gnu` (chosen for minimal download size without requiring ~5 GB MSVC Build Tools / Windows SDK; see [ADR-0016](adr/0016-gnu-toolchain-and-ci-msvc.md))
- **Rust:** `rustc 1.100.1 (20ddd0171 2026-11-25)` / `cargo 1.100.1 (3acc79c0c 2026-11-05)`
- **Clippy / Rustfmt:** `clippy 0.1.100`, `rustfmt 1.11.0-stable`
- **C Compiler (for bundled SQLite):** `w64devkit` (`v2.12.0`, x64) at `D:\tools\w64devkit`
- **Git:** `2.55.0.windows.2`
- **CI Official Windows MSVC Builds:** Configured in `.github/workflows/ci.yml` (`windows-latest` with `x86_64-pc-windows-msvc`).
