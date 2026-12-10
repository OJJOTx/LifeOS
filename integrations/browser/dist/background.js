import { SAFE_DEFAULT_RULES, computeExternalOpDigest, sanitizeTabForStorage, } from "./sanitizer.js";
import { allocateSeqAndEnqueue, deleteAckedEntry, peekBatch, } from "./spool.js";
const NATIVE_HOST_NAME = "com.lifeos.native_host";
const SOURCE_VERSION = "browser-ext/0.2.0";
const RECONCILE_ALARM = "lifeos-reconcile";
const RULES_STORAGE_KEY = "lifeos_cached_rules_v1";
const RULES_REFRESH_MS = 60_000;
const MEDIA_FRESHNESS_MS = 10_000;
let cachedRules = SAFE_DEFAULT_RULES;
let lastRulesRefreshMs = 0;
let mediaByTab = new Map();
// Single serialized promise chain prevents async capture/flush races.
let workChain = Promise.resolve();
function enqueueWork(fn) {
    workChain = workChain.then(fn).catch(() => {
        // Keep serialized chain alive on transient errors.
    });
}
function detectBrowserFamily() {
    return navigator.userAgent.includes("Edg/") ? "app:edge" : "app:chrome";
}
function sendNativeRaw(msg) {
    return new Promise((resolve) => {
        chrome.runtime.sendNativeMessage(NATIVE_HOST_NAME, msg, (resp) => {
            if (chrome.runtime.lastError) {
                resolve(undefined);
                return;
            }
            resolve(resp);
        });
    });
}
async function loadCachedRules() {
    try {
        const stored = await chrome.storage.local.get([RULES_STORAGE_KEY]);
        const r = stored[RULES_STORAGE_KEY];
        if (r && typeof r.version === "number" && Array.isArray(r.excluded_domains)) {
            cachedRules = r;
        }
    }
    catch {
        cachedRules = SAFE_DEFAULT_RULES;
    }
}
async function refreshRulesIfNeeded(force = false) {
    const now = Date.now();
    if (!force && now - lastRulesRefreshMs < RULES_REFRESH_MS) {
        return;
    }
    lastRulesRefreshMs = now;
    const resp = await sendNativeRaw({ type: "get_rules" });
    if (resp?.ok && resp.rules && typeof resp.rules.version === "number") {
        cachedRules = resp.rules;
        await chrome.storage.local.set({ [RULES_STORAGE_KEY]: cachedRules }).catch(() => { });
    }
}
async function flushSpool() {
    const entries = await peekBatch(32);
    for (const entry of entries) {
        const resp = await sendNativeRaw(entry.op);
        if (!resp?.ok) {
            break;
        }
        // Delete ONLY on exact commit ACK matching source_id + epoch + seq + op_id + canonical_digest.
        const deleted = await deleteAckedEntry(entry, resp.ack);
        if (!deleted) {
            break;
        }
    }
}
async function captureCurrentTab(forceUnfocused = false) {
    await refreshRulesIfNeeded(false);
    const now = Date.now();
    const mono = Math.floor(performance.now());
    const browserApp = detectBrowserFamily();
    const windows = await chrome.windows.getAll({ populate: false }).catch(() => []);
    const focusedWindows = windows.filter((w) => w.focused === true && typeof w.id === "number");
    let windowFocused = false;
    let coverage = "unknown";
    let stateKey = null;
    let reason = "unfocused";
    let payload = {};
    if (!forceUnfocused && focusedWindows.length === 1) {
        const win = focusedWindows[0];
        if (win.incognito === true) {
            coverage = "redacted";
            reason = "privacy";
        }
        else {
            const tabs = await chrome.tabs
                .query({ active: true, windowId: win.id })
                .catch(() => []);
            const tab = tabs[0];
            if (tab) {
                windowFocused = true;
                const sanitized = sanitizeTabForStorage(tab.url, tab.incognito === true, cachedRules);
                coverage = sanitized.coverage;
                if (coverage === "observed" || coverage === "estimated") {
                    stateKey = "focused_tab";
                    reason = sanitized.reason ?? null;
                    const media = typeof tab.id === "number" ? mediaByTab.get(tab.id) : undefined;
                    const mediaFresh = media && now - media.updated_at_ms <= MEDIA_FRESHNESS_MS;
                    payload = {
                        browser_app: browserApp,
                        window_focused: true,
                        rule_version: sanitized.rule_version,
                        page_visible: mediaFresh ? media.page_visible : true,
                    };
                    if (sanitized.domain) {
                        payload.domain = sanitized.domain;
                    }
                    if (sanitized.route_key) {
                        payload.route_key = sanitized.route_key;
                    }
                    if (mediaFresh && media.media_playing) {
                        payload.media_playing = true;
                        payload.media_state = media.media_state;
                    }
                    if (mediaFresh && media.progress_observed) {
                        payload.progress_observed = true;
                    }
                }
                else {
                    stateKey = null;
                    reason = sanitized.reason ?? "privacy";
                    payload = {};
                }
            }
        }
    }
    else if (!forceUnfocused && focusedWindows.length > 1) {
        coverage = "unknown";
        reason = "ambiguous_focused_windows";
        payload = {};
    }
    await allocateSeqAndEnqueue(async (meta) => {
        const sourceId = `${browserApp}:${meta.profile_id}`;
        const opPayload = coverage === "observed" || coverage === "estimated"
            ? { ...payload, profile_id: meta.profile_id }
            : {};
        const opCore = {
            source_id: sourceId,
            stream_kind: "browser",
            epoch: meta.epoch,
            seq: meta.next_seq,
            op_id: crypto.randomUUID(),
            source_version: SOURCE_VERSION,
            source_timestamp_utc_ms: now,
            source_mono_ms: mono,
            coverage,
            state_key: stateKey,
            subject_key: null,
            payload_version: 2,
            payload: opPayload,
            reason: coverage === "observed" || coverage === "estimated"
                ? reason
                : reason ?? (windowFocused ? "privacy" : "unfocused"),
        };
        const canonicalDigest = await computeExternalOpDigest(opCore);
        return {
            type: "external_browser_op",
            ...opCore,
            canonical_digest: canonicalDigest,
        };
    }, now);
    await flushSpool();
}
chrome.runtime.onInstalled.addListener(() => {
    chrome.alarms.create(RECONCILE_ALARM, { periodInMinutes: 1 });
    enqueueWork(async () => {
        await loadCachedRules();
        await refreshRulesIfNeeded(true);
        await captureCurrentTab(false);
    });
});
chrome.runtime.onStartup.addListener(() => {
    chrome.alarms.create(RECONCILE_ALARM, { periodInMinutes: 1 });
    enqueueWork(async () => {
        await loadCachedRules();
        await refreshRulesIfNeeded(true);
        await captureCurrentTab(false);
    });
});
chrome.tabs.onActivated.addListener(() => {
    enqueueWork(() => captureCurrentTab(false));
});
chrome.tabs.onUpdated.addListener((_tabId, changeInfo) => {
    if (changeInfo.url || changeInfo.status === "complete") {
        enqueueWork(() => captureCurrentTab(false));
    }
});
chrome.windows.onFocusChanged.addListener((windowId) => {
    enqueueWork(() => captureCurrentTab(windowId === -1));
});
chrome.windows.onRemoved.addListener(() => {
    enqueueWork(() => captureCurrentTab(false));
});
chrome.runtime.onMessage.addListener((message, sender) => {
    const m = message;
    if (m?.type !== "lifeos_media_state" ||
        !sender.tab ||
        typeof sender.tab.id !== "number" ||
        sender.tab.incognito === true ||
        sender.tab.active !== true) {
        return;
    }
    mediaByTab.set(sender.tab.id, {
        media_state: m.media_state ?? "NONE",
        media_playing: m.media_playing === true,
        progress_observed: m.progress_observed === true,
        page_visible: m.page_visible === true,
        updated_at_ms: typeof m.updated_at_ms === "number" ? m.updated_at_ms : Date.now(),
    });
    enqueueWork(() => captureCurrentTab(false));
});
chrome.alarms.onAlarm.addListener((alarm) => {
    if (alarm.name === RECONCILE_ALARM) {
        enqueueWork(() => captureCurrentTab(false));
    }
});
