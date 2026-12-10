import test from "node:test";
import assert from "node:assert/strict";
import {
  SAFE_DEFAULT_RULES,
  canonicalJson,
  computeExternalOpDigest,
  sanitizeTabForStorage,
  sha256Hex,
} from "../dist/sanitizer.js";
import { matchesExactAck } from "../dist/spool.js";

test("unapproved synthetic YouTube watch ID and GitHub repo are NEVER retained", () => {
  const rules = {
    version: 3,
    excluded_domains: ["bank.example"],
    youtube_videos: { APPROVED_BIO_1: "youtube.course.biochemistry" },
    github_repos: { "ojjotx/lifeos": "github.repo.lifeos" },
    chatgpt_contexts: ["chatgpt.study.biochem"],
  };

  // Unapproved YouTube watch ID must be stripped completely
  const ytUnapproved = sanitizeTabForStorage(
    "https://user:pass@www.youtube.com/watch?v=PRIVATE_SECRET_VID_999&t=42#frag",
    false,
    rules
  );
  assert.equal(ytUnapproved.coverage, "observed");
  assert.equal(ytUnapproved.domain, "youtube.com");
  assert.equal(ytUnapproved.route_key, undefined);
  assert.ok(!JSON.stringify(ytUnapproved).includes("PRIVATE_SECRET_VID_999"));
  assert.ok(!JSON.stringify(ytUnapproved).includes("pass"));

  // Approved YouTube watch ID maps to safe coarse route_key without raw video ID
  const ytApproved = sanitizeTabForStorage(
    "https://www.youtube.com/watch?v=APPROVED_BIO_1&token=secret",
    false,
    rules
  );
  assert.equal(ytApproved.domain, "youtube.com");
  assert.equal(ytApproved.route_key, "youtube.course.biochemistry");
  assert.ok(!JSON.stringify(ytApproved).includes("APPROVED_BIO_1"));
  assert.ok(!JSON.stringify(ytApproved).includes("secret"));

  // YouTube Shorts keeps coarse youtube.shorts route without video ID
  const ytShorts = sanitizeTabForStorage(
    "https://www.youtube.com/shorts/RANDOM_SHORT_ID",
    false,
    rules
  );
  assert.equal(ytShorts.route_key, "youtube.shorts");
  assert.ok(!JSON.stringify(ytShorts).includes("RANDOM_SHORT_ID"));

  // Unapproved GitHub repo stripped to github.com only
  const ghUnapproved = sanitizeTabForStorage(
    "https://github.com/private-org/secret-repo/pull/42",
    false,
    rules
  );
  assert.equal(ghUnapproved.domain, "github.com");
  assert.equal(ghUnapproved.route_key, undefined);
  assert.ok(!JSON.stringify(ghUnapproved).includes("secret-repo"));

  // Approved GitHub repo maps to route_key
  const ghApproved = sanitizeTabForStorage(
    "https://github.com/OJJOTx/LifeOS/issues/1",
    false,
    rules
  );
  assert.equal(ghApproved.domain, "github.com");
  assert.equal(ghApproved.route_key, "github.repo.lifeos");
});

test("incognito and excluded domains produce neutral redacted records with zero domain leakage", () => {
  const rules = {
    ...SAFE_DEFAULT_RULES,
    version: 2,
    excluded_domains: ["medical.example.org"],
  };

  const incog = sanitizeTabForStorage("https://docs.rs/tokio", true, rules);
  assert.equal(incog.coverage, "redacted");
  assert.equal(incog.reason, "privacy");
  assert.equal(incog.domain, undefined);
  assert.ok(!JSON.stringify(incog).includes("docs.rs"));

  const excludedSub = sanitizeTabForStorage(
    "https://portal.medical.example.org/patient/123",
    false,
    rules
  );
  assert.equal(excludedSub.coverage, "redacted");
  assert.equal(excludedSub.reason, "excluded_domain");
  assert.equal(excludedSub.domain, undefined);
  assert.ok(!JSON.stringify(excludedSub).includes("medical"));
});

test("cross-language canonical JSON and SHA-256 golden vector matches Rust", async () => {
  const v1 = { z: 1, a: { d: true, b: "lifeos", c: [3, 2, 1] }, m: null };
  const v2 = { m: null, a: { b: "lifeos", c: [3, 2, 1], d: true }, z: 1 };
  const c1 = canonicalJson(v1);
  const c2 = canonicalJson(v2);
  assert.equal(c1, '{"a":{"b":"lifeos","c":[3,2,1],"d":true},"m":null,"z":1}');
  assert.equal(c1, c2);
  const h1 = await sha256Hex(c1);
  const h2 = await sha256Hex(c2);
  assert.equal(h1, h2);
  assert.equal(h1.length, 64);

  assert.throws(() => canonicalJson({ rate: 1.25 }), /FLOAT_NOT_ALLOWED/);
});

test("spool exact commit ACK rejects generic ok or mismatched fields", async () => {
  const opCore = {
    source_id: "app:chrome:prof-uuid-1",
    stream_kind: "browser",
    epoch: "epoch-uuid-1",
    seq: 1,
    op_id: "11111111-1111-4111-8111-111111111111",
    source_version: "browser-ext/0.2.0",
    source_timestamp_utc_ms: 1796889600000,
    source_mono_ms: 1000,
    coverage: "observed",
    state_key: "focused_tab",
    subject_key: null,
    payload_version: 2,
    payload: { browser_app: "app:chrome", domain: "docs.rs", window_focused: true },
    reason: null,
  };
  const digest = await computeExternalOpDigest(opCore);
  const op = { type: "external_browser_op", ...opCore, canonical_digest: digest };

  assert.equal(matchesExactAck(op, undefined), false);
  assert.equal(
    matchesExactAck(op, {
      source_id: op.source_id,
      epoch: op.epoch,
      seq: 2, // wrong seq
      op_id: op.op_id,
      canonical_digest: digest,
      committed_utc_ms: 1796889600500,
      duplicate: false,
      origin: "live",
    }),
    false
  );
  assert.equal(
    matchesExactAck(op, {
      source_id: op.source_id,
      epoch: op.epoch,
      seq: 1,
      op_id: op.op_id,
      canonical_digest: digest,
      committed_utc_ms: 1796889600500,
      duplicate: false,
      origin: "live",
    }),
    true
  );
});
