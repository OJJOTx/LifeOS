import { sanitizeTabUrl, type SanitizedTabObservation } from "./sanitizer.js";
import { deleteSeqs, enqueueBounded, peekBatch } from "./spool.js";

const NATIVE_HOST_NAME = "com.lifeos.native_host";
const RECONCILE_ALARM = "lifeos-reconcile";

declare const chrome: {
  runtime: {
    sendNativeMessage(
      host: string,
      message: unknown,
      callback: (response: { ok?: boolean } | undefined) => void
    ): void;
    lastError?: { message?: string };
    onStartup: { addListener(cb: () => void): void };
    onInstalled: { addListener(cb: () => void): void };
  };
  tabs: {
    query(queryInfo: { active: boolean; lastFocusedWindow: boolean }): Promise<Array<{
      url?: string;
      incognito?: boolean;
      audible?: boolean;
      windowId: number;
    }>>;
    onActivated: { addListener(cb: () => void): void };
    onUpdated: { addListener(cb: (_tabId: number, changeInfo: { url?: string; status?: string }) => void): void };
  };
  windows: {
    getLastFocused(): Promise<{ focused?: boolean }>;
    onFocusChanged: { addListener(cb: () => void): void };
  };
  alarms: {
    create(name: string, alarmInfo: { periodInMinutes: number }): void;
    onAlarm: { addListener(cb: (alarm: { name: string }) => void): void };
  };
};

function detectBrowserFamily(): "chrome" | "edge" {
  return navigator.userAgent.includes("Edg/") ? "edge" : "chrome";
}

function sendNative(msg: SanitizedTabObservation): Promise<boolean> {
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

async function flushSpool(): Promise<void> {
  const entries = await peekBatch(32);
  const acked: number[] = [];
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

async function captureCurrentTab(): Promise<void> {
  const win = await chrome.windows.getLastFocused().catch(() => ({ focused: false }));
  const windowFocused = win.focused === true;
  const tabs = await chrome.tabs.query({ active: true, lastFocusedWindow: true }).catch(() => []);
  const tab = tabs[0];
  if (!tab) {
    return;
  }
  const incognito = tab.incognito === true;
  const obs: SanitizedTabObservation = {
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
