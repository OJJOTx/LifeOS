LifeOS Phase 8 reference tests
Python 3.10+ with TLS 1.3 and cryptography (tested Python 3.12/cryptography 50.0.0).
Run: python validate.py
sync_model.py: synthetic Core + durable Spool using Phase 4 schema fixture with separate test tables; time sample, nonce/lease model, one-use invite gate.
tls_lab.py: real standard TLS 1.3 on ephemeral loopback socket with temporary test CA and client/server certificates. No keys or sensitive data in bundle.
validate.py + validation_results.txt: 67 passing tests.
NOT a deployable secure network endpoint, QR pairing PKI, Android service, Room migration, Windows integration or physical benchmark. TLS and synthetic sync separately validated; authorization assumed at model boundary. Native deployment, CSR verification, binding, lease expiry/permissions, battery and cross-language conformance outstanding. Sample-only data.
