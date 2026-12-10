# ADR-0018: No Window Title Capture in V0

**Status:** Accepted  
**Date:** 2026-12-10  
**Related:** ADR-06, ADR-14, M2-02

## Context

Window titles frequently contain sensitive personal data (browser URLs/page titles, document names, chat recipients, private notes). Browser context intelligence and explicit privacy filters arrive in M3.

## Decision

In V0, `lifeos-windows` never calls `GetWindowTextW` or captures window titles for any application. Observed `foreground` intervals record only the lowercased process image file name (e.g., `notepad.exe`) as `subject_key` with `state_key = "focused"`.

## Consequences

- Zero risk of accidental title/URL/private text leakage in V0 storage or logs.
- Sub-application differentiation (e.g. browser tabs) awaits M3.
