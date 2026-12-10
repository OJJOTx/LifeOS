# ADR-0020: Adopt Phase 4 `001_initial.sql` Verbatim

**Status:** Accepted  
**Date:** 2026-12-10  
**Related:** ADR-03, M1-01

## Decision

`docs/reference/reference_packages/LifeOS_Phase_04_Schema_and_Validation/001_initial.sql` is copied byte-for-byte to `crates/lifeos-storage/migrations/001_initial.sql` and executed verbatim when `PRAGMA user_version = 0` on a newly created database.

## Consequences

- All 8 `STRICT` tables, `WITHOUT ROWID` receipts, CHECK constraints, and immutability/cursor triggers match the Phase 4 specification without silent divergence.
- All 21 Phase 4 validation checks can be ported directly to Rust integration tests against the exact production schema.
