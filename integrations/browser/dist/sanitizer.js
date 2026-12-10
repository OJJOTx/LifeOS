export const SAFE_DEFAULT_RULES = {
    version: 0,
    excluded_domains: [],
    youtube_videos: {},
    github_repos: {},
    chatgpt_contexts: [],
};
function domainMatches(host, pattern) {
    const h = host.toLowerCase().replace(/\.$/, "");
    const p = pattern.trim().toLowerCase().replace(/^\.+|\.+$/g, "");
    if (!h || !p)
        return false;
    return h === p || h.endsWith(`.${p}`);
}
/**
 * Privacy-before-queue sanitizer.
 *
 * - Strips scheme credentials, query strings, fragments, and arbitrary paths.
 * - Rejects incognito / private mode and owner-excluded domains with neutral redacted markers
 *   (no domain, route_key, or URL ever persisted in IndexedDB or sent over native messaging).
 * - Never persists unapproved YouTube watch IDs, GitHub owner/repo names, or ChatGPT conversation IDs.
 * - Emits a safe coarse `route_key` ONLY when matched against explicitly owner-approved allowlists.
 */
export function sanitizeTabForStorage(rawUrl, incognito, rules, approvedContext) {
    if (incognito) {
        return {
            coverage: "redacted",
            reason: "privacy",
            rule_version: rules.version,
        };
    }
    if (!rawUrl) {
        return {
            coverage: "unknown",
            reason: "no_url",
            rule_version: rules.version,
        };
    }
    let u;
    try {
        u = new URL(rawUrl);
    }
    catch {
        return {
            coverage: "unknown",
            reason: "invalid_url",
            rule_version: rules.version,
        };
    }
    if (u.protocol !== "http:" && u.protocol !== "https:") {
        return {
            coverage: "unknown",
            reason: "internal_page",
            rule_version: rules.version,
        };
    }
    const host = u.hostname.toLowerCase().replace(/\.$/, "");
    if (!host) {
        return {
            coverage: "unknown",
            reason: "invalid_host",
            rule_version: rules.version,
        };
    }
    for (const excluded of rules.excluded_domains) {
        if (domainMatches(host, excluded)) {
            return {
                coverage: "redacted",
                reason: "excluded_domain",
                rule_version: rules.version,
            };
        }
    }
    // Normalize bare host (strip leading www. for canonical youtube/github/chatgpt matching)
    const normDomain = host.startsWith("www.") ? host.slice(4) : host;
    let routeKey;
    if (domainMatches(normDomain, "youtube.com")) {
        if (u.pathname.startsWith("/shorts/")) {
            routeKey = "youtube.shorts";
        }
        else if (u.pathname === "/watch") {
            const videoId = u.searchParams.get("v");
            if (videoId && Object.prototype.hasOwnProperty.call(rules.youtube_videos, videoId)) {
                routeKey = rules.youtube_videos[videoId];
            }
            // Unapproved watch IDs are intentionally discarded and NEVER queued.
        }
    }
    else if (normDomain === "github.com") {
        const parts = u.pathname.split("/").filter(Boolean);
        if (parts.length >= 2) {
            const repoKey = `${parts[0].toLowerCase()}/${parts[1].toLowerCase()}`;
            if (Object.prototype.hasOwnProperty.call(rules.github_repos, repoKey)) {
                routeKey = rules.github_repos[repoKey];
            }
            // Unapproved owner/repo names are intentionally discarded and NEVER queued.
        }
    }
    else if (domainMatches(normDomain, "chatgpt.com") ||
        domainMatches(normDomain, "openai.com")) {
        if (approvedContext && rules.chatgpt_contexts.includes(approvedContext)) {
            routeKey = approvedContext;
        }
    }
    return {
        coverage: "observed",
        domain: normDomain,
        route_key: routeKey,
        rule_version: rules.version,
    };
}
/**
 * Deterministic canonical JSON matching Rust `lifeos_contracts::canonical_json_string`:
 * recursively sorted object keys, no whitespace, rejects non-integer floats.
 */
export function canonicalJson(value) {
    if (value === null)
        return "null";
    if (typeof value === "boolean")
        return value ? "true" : "false";
    if (typeof value === "string")
        return JSON.stringify(value);
    if (typeof value === "number") {
        if (!Number.isInteger(value)) {
            throw new Error("FLOAT_NOT_ALLOWED: canonical JSON prohibits floating-point numbers");
        }
        return String(value);
    }
    if (Array.isArray(value)) {
        return `[${value.map((item) => canonicalJson(item)).join(",")}]`;
    }
    if (typeof value === "object") {
        const obj = value;
        const keys = Object.keys(obj)
            .filter((k) => obj[k] !== undefined)
            .sort();
        const entries = keys.map((k) => `${JSON.stringify(k)}:${canonicalJson(obj[k])}`);
        return `{${entries.join(",")}}`;
    }
    throw new Error(`Unsupported canonical JSON type: ${typeof value}`);
}
export async function sha256Hex(text) {
    const bytes = new TextEncoder().encode(text);
    const digest = await crypto.subtle.digest("SHA-256", bytes);
    return Array.from(new Uint8Array(digest))
        .map((b) => b.toString(16).padStart(2, "0"))
        .join("");
}
export async function computeExternalOpDigest(op) {
    const canonical = canonicalJson({
        source_id: op.source_id,
        stream_kind: op.stream_kind,
        epoch: op.epoch,
        seq: op.seq,
        op_id: op.op_id,
        source_version: op.source_version,
        source_timestamp_utc_ms: op.source_timestamp_utc_ms,
        source_mono_ms: op.source_mono_ms,
        coverage: op.coverage,
        state_key: op.state_key,
        subject_key: op.subject_key,
        payload_version: op.payload_version,
        payload: op.payload,
        reason: op.reason,
    });
    return sha256Hex(canonical);
}
