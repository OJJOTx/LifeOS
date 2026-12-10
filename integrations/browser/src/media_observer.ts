/**
 * Approved-host HTML media playback observer (scoped strictly to YouTube in manifest.json).
 *
 * Privacy guarantee:
 * - Reads ONLY HTMLMediaElement playback state (`paused`, `ended`, `currentTime`, `playbackRate`)
 *   and `document.visibilityState`.
 * - NEVER reads page text, video titles, DOM contents, comments, cookies, history, or form inputs.
 */

type MediaState =
  | "NONE"
  | "PLAYING"
  | "PAUSED"
  | "WAITING"
  | "SEEKING"
  | "SEEKED"
  | "RATECHANGE"
  | "ENDED";

declare const chrome: {
  runtime: {
    sendMessage(msg: unknown): Promise<unknown>;
  };
};

let lastSentAt = 0;
let lastTime = -1;
let lastState: MediaState = "NONE";
let attachedEl: HTMLMediaElement | null = null;

function emitState(state: MediaState, media: HTMLMediaElement | null, force = false): void {
  const now = Date.now();
  const cur = media && Number.isFinite(media.currentTime) ? media.currentTime : 0;
  const playing = !!media && !media.paused && !media.ended && state === "PLAYING";
  const progressObserved = playing && lastTime >= 0 && cur > lastTime && cur - lastTime <= 5;
  lastTime = cur;

  if (!force && state === lastState && now - lastSentAt < 1000) {
    return;
  }
  lastSentAt = now;
  lastState = state;

  void chrome.runtime
    .sendMessage({
      type: "lifeos_media_state",
      media_state: state,
      media_playing: playing,
      progress_observed: progressObserved,
      page_visible: document.visibilityState === "visible",
      updated_at_ms: now,
    })
    .catch(() => {
      // Extension worker may be suspended; background will reconcile on next event.
    });
}

function attachMedia(el: HTMLMediaElement): void {
  if (attachedEl === el) return;
  attachedEl = el;
  lastTime = Number.isFinite(el.currentTime) ? el.currentTime : -1;

  el.addEventListener("playing", () => emitState("PLAYING", el, true));
  el.addEventListener("pause", () => emitState("PAUSED", el, true));
  el.addEventListener("waiting", () => emitState("WAITING", el, true));
  el.addEventListener("seeking", () => emitState("SEEKING", el, true));
  el.addEventListener("seeked", () => emitState("SEEKED", el, true));
  el.addEventListener("ratechange", () => emitState("RATECHANGE", el, true));
  el.addEventListener("ended", () => emitState("ENDED", el, true));
  el.addEventListener("timeupdate", () => {
    if (!el.paused && !el.ended) {
      emitState("PLAYING", el, false);
    }
  });
}

function scanForMedia(): void {
  const el = document.querySelector("video, audio") as HTMLMediaElement | null;
  if (el) {
    attachMedia(el);
  }
}

document.addEventListener("visibilitychange", () => {
  emitState(lastState, attachedEl, true);
});

const observer = new MutationObserver(() => {
  if (!attachedEl || !document.contains(attachedEl)) {
    attachedEl = null;
    scanForMedia();
  }
});

if (document.documentElement) {
  observer.observe(document.documentElement, { childList: true, subtree: true });
}
scanForMedia();
