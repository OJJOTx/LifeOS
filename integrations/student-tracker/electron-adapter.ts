/**
 * Reference Electron main + preload adapter for Student Tracker (M3-06 / M3-07).
 * Kept inside LifeOS integrations/; original Student-tracker-V3 repo remains untouched.
 * Student Tracker operates independently offline; failures never affect playback.
 */
import type { StudentTrackerPlaybackEvent } from "./contract.js";

export interface PreloadBridge {
  reportPlayback(ev: StudentTrackerPlaybackEvent): void;
}

export function validateSenderUrl(senderUrl: string): boolean {
  try {
    const u = new URL(senderUrl);
    return u.protocol === "file:" || (u.protocol === "http:" && u.hostname === "localhost");
  } catch {
    return false;
  }
}

export function toLifeosIpcEnvelope(reqId: number, ev: StudentTrackerPlaybackEvent) {
  return {
    v: 1,
    id: reqId,
    body: {
      type: "ingest_lecture",
      surface_app: ev.surface_app,
      subject_key: ev.subject_key,
      state: ev.state,
      course: ev.course ?? null,
      visible: ev.visible,
      progress_observed: ev.progress_observed,
      position_ms: ev.position_ms ?? null,
      length_ms: ev.length_ms ?? null,
      timestamp_utc_ms: ev.timestamp_utc_ms,
    },
  };
}
