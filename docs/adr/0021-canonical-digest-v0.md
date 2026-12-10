# ADR-0021: Canonical Digest Form for V0 Batches

**Status:** Accepted  
**Date:** 2026-12-10  
**Related:** M0-04, M1-04

## Context

`ingest_receipts` stores a 32-byte `payload_digest` to detect exact retries vs conflicting payloads for the same `(generation_id, sequence)`. Master Plan §5 notes that cross-language canonicalization (RFC 8785 / JCS) is required once TypeScript/Kotlin producers exist (M3/M6).

## Decision

For V0 (Rust-only producers), `Batch::digest()` computes SHA-256 over the `serde_json::to_vec(self)` output with:
- fixed struct field order in `lifeos-contracts`,
- `BTreeMap<String, serde_json::Value>` for all payload maps (sorted keys), and
- strict validation rejecting any floating-point numbers (`Value::Number` where `is_f64()` and not `is_i64()`/`is_u64()`) inside payloads.

When M3 introduces TypeScript/Kotlin producers, canonicalization will be upgraded or verified against RFC 8785 (JCS) with golden cross-language fixtures.
