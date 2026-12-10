-- LifeOS V1 Migration 002: rules, daily plans, outcomes, manual records, wallpaper ownership.
PRAGMA foreign_keys = ON;
BEGIN IMMEDIATE;

CREATE TABLE rule_revisions (
    revision INTEGER PRIMARY KEY CHECK(revision>=1),
    rules_json TEXT NOT NULL CHECK(json_valid(rules_json) AND length(CAST(rules_json AS BLOB))<=262144),
    updated_utc_ms INTEGER NOT NULL CHECK(updated_utc_ms>=0)
) STRICT;

CREATE TABLE daily_plans (
    plan_id TEXT PRIMARY KEY NOT NULL CHECK(length(plan_id)=36),
    local_date TEXT NOT NULL UNIQUE CHECK(length(local_date)=10),
    timezone TEXT NOT NULL CHECK(length(timezone) BETWEEN 1 AND 64),
    revision INTEGER NOT NULL DEFAULT 1 CHECK(revision>=1),
    plan_json TEXT NOT NULL CHECK(json_valid(plan_json) AND length(CAST(plan_json AS BLOB))<=131072),
    finalized INTEGER NOT NULL DEFAULT 0 CHECK(finalized IN (0,1)),
    updated_utc_ms INTEGER NOT NULL CHECK(updated_utc_ms>=0)
) STRICT;

CREATE TABLE plan_outcomes (
    outcome_id TEXT PRIMARY KEY NOT NULL CHECK(length(outcome_id)=36),
    plan_id TEXT NOT NULL REFERENCES daily_plans(plan_id) ON DELETE CASCADE,
    task_id TEXT NOT NULL CHECK(length(task_id) BETWEEN 1 AND 128),
    source_app TEXT NOT NULL CHECK(length(source_app) BETWEEN 1 AND 64),
    weight REAL NOT NULL CHECK(weight>0),
    progress REAL CHECK(progress IS NULL OR (progress>=0 AND progress<=1)),
    public_alias TEXT CHECK(public_alias IS NULL OR length(public_alias)<=64),
    alias_approved INTEGER NOT NULL DEFAULT 0 CHECK(alias_approved IN (0,1)),
    status_text TEXT NOT NULL DEFAULT 'todo' CHECK(status_text IN ('todo','in_progress','done')),
    source_revision INTEGER NOT NULL DEFAULT 0 CHECK(source_revision>=0),
    updated_utc_ms INTEGER NOT NULL CHECK(updated_utc_ms>=0),
    UNIQUE(plan_id, task_id)
) STRICT;

CREATE TABLE manual_records (
    record_id TEXT PRIMARY KEY NOT NULL CHECK(length(record_id)=36),
    start_utc_ms INTEGER NOT NULL CHECK(start_utc_ms>=0),
    end_utc_ms INTEGER NOT NULL CHECK(end_utc_ms>start_utc_ms),
    category_key TEXT NOT NULL CHECK(length(category_key) BETWEEN 1 AND 128),
    project_key TEXT CHECK(project_key IS NULL OR length(project_key) BETWEEN 1 AND 128),
    alignment TEXT NOT NULL CHECK(alignment IN ('aligned','unplanned')),
    confirmed INTEGER NOT NULL DEFAULT 1 CHECK(confirmed IN (0,1)),
    created_utc_ms INTEGER NOT NULL CHECK(created_utc_ms>=0),
    note TEXT CHECK(note IS NULL OR length(note)<=1024)
) STRICT;
CREATE INDEX idx_manual_records_time ON manual_records(end_utc_ms, start_utc_ms);

CREATE TABLE wallpaper_ownership (
    monitor_id TEXT PRIMARY KEY NOT NULL CHECK(length(monitor_id) BETWEEN 1 AND 256),
    original_path TEXT NOT NULL,
    last_applied_path TEXT,
    owned INTEGER NOT NULL CHECK(owned IN (0,1)),
    updated_utc_ms INTEGER NOT NULL CHECK(updated_utc_ms>=0)
) STRICT;

ALTER TABLE activity_overrides ADD COLUMN project_key TEXT CHECK(project_key IS NULL OR length(project_key) BETWEEN 1 AND 128);

PRAGMA user_version = 2;
COMMIT;
