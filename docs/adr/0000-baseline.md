# ADR Baseline (ADR-01 through ADR-15)

Imported from `docs/reference/LifeOS_Master_Research_and_Plan.md` §2. These 15 decisions form the baseline architecture; intentional deviations or implementation-specific refinements are recorded in numbered ADRs starting at `0016`.

- **ADR-01:** At-login native agent is initial physical host; Rust core is a separate logical module. Windows services run in Session 0 and cannot observe the real owner desktop.
- **ADR-02:** Rust MSVC x64 + Tokio + windows-rs + rusqlite as baseline stack candidate (see ADR-0016 and ADR-0017 for V0 local dev toolchain and threading decisions).
- **ADR-03:** SQLite durable evidence, one writer, local WAL, `synchronous = FULL`, `foreign_keys = ON`, bundled patched SQLite >= 3.51.3.
- **ADR-04:** Stream-specific epochs (generations) and monotonic offsets mapped to anchor UTC ms; never merge across hard boundaries or invent history.
- **ADR-05:** Typed named pipe (local ACL-scoped) and browser Native Messaging; no broad localhost HTTP or wildcard CORS.
- **ADR-06:** Browser category derived from selected tab bound to OS foreground; generic unknown browser when absent/private/ambiguous.
- **ADR-07:** Rules + authorized app semantics before AI; no always-on LLM.
- **ADR-08:** Optional evidence-aware plan evaluation; no final live score, no score enforcement.
- **ADR-09:** Durable outbox and idempotent desired-state effects; no historic/reclassified events trigger actions.
- **ADR-10:** Mobile direct private LAN mTLS, optional Tailscale (deferred to M6).
- **ADR-11:** Mobile restriction lease independent of other ArrestMe sessions (deferred to M7).
- **ADR-12:** Native still wallpaper updated by meaningful state (deferred to M5).
- **ADR-13:** Source app owns content, Core owns plans, receiver owns actual state.
- **ADR-14:** Observability, retention, deletion and authorization are release gates, not optional polish.
- **ADR-15:** Keep source/reference evidence separate from production; Python reference packages are fixtures/specs only.
