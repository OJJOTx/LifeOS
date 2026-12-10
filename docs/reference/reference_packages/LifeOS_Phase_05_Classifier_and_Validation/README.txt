LifeOS Phase 05 — reference context classifier and browser-intelligence rules

Run: python validate.py (Python 3.10+; SQLite with STRICT/JSON support, 3.38+).
- context_engine.py: synthetic reference interval classifier, sanitizer and rule matcher.
- rules.json: illustrative starter rules and approved-resource maps, not actual browsing.
- validate.py: 42 synthetic checks, including unchanged Phase 4 SQLite compatibility.
- phase4_schema_fixture.sql: exact copy of the Phase 4 initial schema used for compatibility testing.
- validation_results.txt: recorded output from our test run.

No actual browser extension or native messaging host, Windows collector, authentication,
privacy audit or production Rust implementation is included. All data is synthetic.
Do not connect this reference script to a personal browser or database; production needs
actual consented native integration, validated contracts, and Windows/browser tests.
