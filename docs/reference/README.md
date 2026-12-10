# LifeOS — Complete research and development package
**10 December 2026**

Start here:
1. LifeOS_Master_Research_and_Plan.md — consolidated technical specification, final architecture decisions, requirements, source research map, integration contracts, validation, release gates and roadmap.
2. LifeOS_Implementation_Plan.md — development sequence, milestone acceptance criteria, native test matrix and 70-task dependency-ordered backlog.
3. LifeOS_Implementation_Backlog.csv — machine-readable task list, all production work Not started.

## Original research
research/ contains all nine original complete research reports, byte-for-byte copies. Follow master ADR decisions where earlier documents propose alternatives. 
reference_packages/ contains all six original reference code/test ZIP packages. These are synthetic/reference implementations, NOT deployable native LifeOS. Extract each into its own isolated directory (Phase 4/5/6 packages use root-level filenames; Phase 7/8/9 use subdirectories). Follow each README and run python validate.py from the directory containing that script. Python 3.10+ recommended, patched SQLite with STRICT/JSON/WAL support, IANA tzdata; Phase 8 needs cryptography/TLS 1.3 and local loopback; Phase 9 needs Pillow. Do not run Phase 4 schema against an existing database. 
validation_rerun/ contains the fresh extraction re-verification logs and environment summary (282/282 checks). No native Windows/Android test was run here.
previews/ contains the original synthetic desktop concepts. No personal data; images not applied to Windows.
MANIFEST.csv lists relative archive paths, byte sizes and SHA-256 for every other member. Check hashes after extraction if desired.

No repository was modified, no app was installed, and no actual device was controlled. Native implementation starts at M0/M1; do not interpret reference tests as native production acceptance.
