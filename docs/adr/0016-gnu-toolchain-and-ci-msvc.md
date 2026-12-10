# ADR-0016: Local GNU Toolchain with w64devkit and CI MSVC Builds

**Status:** Accepted  
**Date:** 2026-12-10  
**Related:** ADR-02, M0-01, M0-02

## Context

The development machine does not have Visual Studio C++ Build Tools or the Windows SDK libraries installed (~5 GB download, requires admin/UAC). The owner requested the minimal-download toolchain option, with GitHub Actions available for official MSVC builds.

## Decision

- Local development uses `rustup` with host `x86_64-pc-windows-gnu` (Rust `1.100.1`, minimal profile + `clippy` and `rustfmt`) paired with portable `w64devkit` `v2.12.0` (`gcc 16.2.0`, ~69.5 MB) for compiling bundled SQLite (`rusqlite`) and linking Win32 import libraries via `windows-sys`.
- Because `w64devkit` does not ship `libgcc_eh.a`, `.cargo/config.toml` sets `rustflags = ["-C", "link-self-contained=yes"]` under `[target.x86_64-pc-windows-gnu]` so `rustc` links using its own bundled `gcc-ld` and self-contained runtime libraries while `cc` still invokes `w64devkit`'s `gcc.exe` to compile SQLite.
- `rust-toolchain.toml` pins `channel = "1.100.1"` without pinning the target triple so CI (`.github/workflows/ci.yml`) can produce official `x86_64-pc-windows-msvc` release binaries and run `cargo-audit` / `cargo-deny`, alongside portable Linux tests for `lifeos-contracts`, `lifeos-storage`, and `lifeos-core`.

## Consequences

- Local builds and tests work without admin rights or multi-gigabyte SDK installs.
- Official release artifacts should come from the CI `x86_64-pc-windows-msvc` job when a remote is configured.
