# ADR-0017: Std Threads and Bounded `sync_channel` for V0

**Status:** Accepted  
**Date:** 2026-12-10  
**Related:** ADR-02, M2-01, M2-04

## Context

V0 (`lifeos-agent`) only needs a Win32 message loop thread, a single core/SQLite writer thread, and a bounded per-user named-pipe listener spawning short-lived per-request handler threads.

## Decision

V0 uses standard OS threads (`std::thread`) and a bounded `std::sync::mpsc::sync_channel(1024)` instead of pulling in Tokio. Async runtime adoption (`tokio`) is deferred until M3+ (browser bridge / concurrent IPC / mobile TLS).

## Consequences

- Smaller binary size, faster compile times, and zero async runtime overhead in V0.
- The core loop remains cleanly decoupled behind channels and `StreamRecorder`, making a future move to Tokio straightforward.
