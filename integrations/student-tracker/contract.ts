export const STUDENT_TRACKER_SCHEMA_VERSION = 1 as const;

export type PlaybackState = "playing" | "paused" | "buffering";

export interface StudentTrackerPlaybackEvent {
  schema_version: typeof STUDENT_TRACKER_SCHEMA_VERSION;
  surface_app: "app:student-tracker";
  subject_key: string; // e.g. "lecture:<stable_id>"
  state: PlaybackState;
  course?: string;
  visible: boolean;
  progress_observed: boolean;
  position_ms?: number;
  length_ms?: number;
  timestamp_utc_ms: number;
}

export interface StudentTrackerTaskRevision {
  schema_version: typeof STUDENT_TRACKER_SCHEMA_VERSION;
  task_id: string;
  source_revision: number;
  status_text: "todo" | "in_progress" | "done";
  progress: number | null;
  updated_utc_ms: number;
}
