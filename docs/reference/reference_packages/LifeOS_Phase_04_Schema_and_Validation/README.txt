LifeOS Phase 04 - synthetic validation package
Files:
- 001_initial.sql: proposed initial schema for a NEW empty SQLite database.
- validate.py: independent Python reference and synthetic validation tests.
- validation_results.txt: captured actual test output.

Run from extracted directory: python validate.py
Requires Python 3.9+ (zoneinfo; IANA tzdata installed on platforms needing it),
SQLite 3.38+ with JSON and STRICT support; for WAL use current patched SQLite >=3.51.3.
The original run used SQLite 3.53.1. This uses only temporary synthetic databases,
including a disposable child process for crash recovery validation. It is NOT a
production Rust engine, a migration of existing user data, or a Windows benchmark.
Do not run schema against an existing database.
