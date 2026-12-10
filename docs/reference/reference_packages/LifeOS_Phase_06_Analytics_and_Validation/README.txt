LifeOS Phase 06 — analytics and plan evaluation reference

Run: python validate.py (Python 3.10+, zoneinfo with IANA tzdata).
- analytics.py: plan evaluation, coverage-aware scores, interval analytics,
  duration unions, optional self-report, focus bouts/recovery, lecture progress.
- validate.py: 41 synthetic validation checks including prior classifier integration.
- validation_results.txt: captured actual test output.
- phase5_fixture/: unchanged Phase 5 context_engine.py and rules.json, used only
  for a reproducible synthetic integration test.

This is a proposal, not a production Rust application, psychological assessment,
Windows benchmark, real personal-data analyzer or integrated task planner.
All input data are synthetic; score policy weights and evidence threshold are illustrative.
