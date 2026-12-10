import { sanitizeTabUrl } from "./sanitizer.js";
import { deleteSeqs, enqueueBounded, peekBatch } from "./spool.js";
const NATIVE_HOST_NAME = "com.lifeos.native_host";
const RECONCILE_ALARM = "lifeos-reconcile";
function detectBrowserFamily() {
    return navigator.userAgent.includes("Edg/") ? "edge" : "chrome";
}
function sendNative(msg) {
    return new Promise((resolve) => {
        chrome.runtime.sendNativeMessage(NATIVE_HOST_NAME, msg, (resp) => {
            if (chrome.runtime.lastError || !resp?.ok) {
                resolve(false);
                return;
            }
            resolve(true);
        });
    });
}
async function flushSpool() {
    const entries = await peekBatch(32);
    const acked = [];
    for (const entry of entries) {
        const ok = await sendNative(entry.payload);
        if (!ok) {
            break;
        }
        if (typeof entry.seq === "number") {
            acked.push(entry.seq);
        }
    }
    await deleteSeqs(acked);
}
async function captureCurrentTab() {
    const win = await chrome.windows.getLastFocused().catch(() => ({ focused: false }));
    const windowFocused = win.focused === true;
    const tabs = await chrome.tabs.query({ active: true, lastFocusedWindow: true }).catch(() => []);
    const tab = tabs[0];
    if (!tab) {
        return;
    }
    const incognito = tab.incognito === true;
    const obs = {
        type: "browser_context_event",
        browser_family: detectBrowserFamily(),
        profile_id: "default",
        window_focused: windowFocused,
        incognito,
        url: sanitizeTabUrl(tab.url, incognito),
        media_playing: false,
        progress_observed: false,
        page_visible: windowFocused,
        timestamp_utc_ms: Date.now(),
    };
    await enqueueBounded(obs);
    await flushSpool();
}
chrome.runtime.onInstalled.addListener(() => {
    chrome.alarms.create(RECONCILE_ALARM, { periodInMinutes: 1 });
    void captureCurrentTab();
});
chrome.runtime.onStartup.addListener(() => {
    chrome.alarms.create(RECONCILE_ALARM, { periodInMinutes: 1 });
    void captureCurrentTab();
});
chrome.tabs.onActivated.addListener(() => {
    void captureCurrentTab();
});
chrome.tabs.onUpdated.addListener((_tabId, changeInfo) => {
    if (changeInfo.url || changeInfo.status === "complete") {
        void captureCurrentTab();
    }
});
chrome.windows.onFocusChanged.addListener(() => {
    void captureCurrentTab();
});
chrome.alarms.onAlarm.addListener((alarm) => {
    if (alarm.name === RECONCILE_ALARM) {
        void captureCurrentTab();
    }
});
