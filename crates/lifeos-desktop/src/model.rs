use std::collections::{BTreeMap, HashMap};
use std::str::FromStr;

use chrono::{DateTime, NaiveDate};
use chrono_tz::Tz;
use lifeos_contracts::DailySnapshot;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub const MIN_REFRESH_MS: i64 = 60_000;
pub const STALE_MS: i64 = 180_000;
pub const MAX_TIMESTAMP_MS: i64 = 253_402_300_799_999;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejected(pub String);

impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for Rejected {}

fn req(cond: bool, msg: &str) -> Result<(), Rejected> {
    if !cond {
        return Err(Rejected(msg.to_string()));
    }
    Ok(())
}

fn is_unsafe_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
        )
}

pub fn safe_alias(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.chars().any(is_unsafe_char) {
        return None;
    }
    if raw
        .chars()
        .any(|c| matches!(c, '/' | '\\' | ':' | '@' | '?' | '#' | '\n' | '\r' | '\t'))
    {
        return None;
    }
    let normalized = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let len = normalized.chars().count();
    if len > 0 && len <= 64 {
        Some(normalized)
    } else {
        None
    }
}

pub fn dur(ms: Option<i64>) -> String {
    let Some(ms) = ms else {
        return "—".to_string();
    };
    let m = ms / 60_000;
    if m >= 60 {
        format!("{}h {:02}m", m / 60, m % 60)
    } else {
        format!("{m}m")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectedTask {
    pub label: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectedScore {
    pub state: String,
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectedHealth {
    pub desktop: String,
    pub browser: String,
    pub student_tracker: String,
    pub android: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectedView {
    pub mode: String,
    pub reason: Option<String>,
    pub date: Option<String>,
    pub as_of_label: Option<String>,
    pub plan_status: Option<String>,
    pub aligned_ms: Option<i64>,
    pub target_ms: Option<i64>,
    pub coverage: Option<f64>,
    pub completed: Option<u64>,
    pub planned: Option<u64>,
    pub tasks: Vec<ProjectedTask>,
    pub score: Option<ProjectedScore>,
    pub focus: Option<String>,
    pub phone: Option<String>,
    pub health: Option<ProjectedHealth>,
}

impl ProjectedView {
    pub fn privacy(reason: &str) -> Self {
        Self {
            mode: "privacy".to_string(),
            reason: Some(reason.to_string()),
            date: None,
            as_of_label: None,
            plan_status: None,
            aligned_ms: None,
            target_ms: None,
            coverage: None,
            completed: None,
            planned: None,
            tasks: Vec::new(),
            score: None,
            focus: None,
            phone: None,
            health: None,
        }
    }

    pub fn offline(reason: &str) -> Self {
        Self {
            mode: "offline".to_string(),
            reason: Some(reason.to_string()),
            date: None,
            as_of_label: None,
            plan_status: None,
            aligned_ms: None,
            target_ms: None,
            coverage: None,
            completed: None,
            planned: None,
            tasks: Vec::new(),
            score: None,
            focus: None,
            phone: None,
            health: None,
        }
    }
}

fn format_score_num(v: f64) -> String {
    let s = format!("{v:.1}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    trimmed.to_string()
}

pub fn project(
    snapshot: &DailySnapshot,
    allow_aliases: bool,
    show_score: bool,
) -> Result<ProjectedView, Rejected> {
    req(snapshot.schema_version == 1, "schema")?;
    req(
        snapshot.privacy.projection == "wallpaper-redacted",
        "projection",
    )?;
    if snapshot.privacy.paused {
        return Ok(ProjectedView::privacy("Tracking paused"));
    }

    NaiveDate::parse_from_str(&snapshot.local_date, "%Y-%m-%d")
        .map_err(|_| Rejected("date".to_string()))?;
    req((0..=MAX_TIMESTAMP_MS).contains(&snapshot.as_of_ms), "as_of")?;

    let dt = DateTime::from_timestamp_millis(snapshot.as_of_ms)
        .ok_or_else(|| Rejected("as_of".to_string()))?;
    let timestamp_label = match Tz::from_str(&snapshot.zone) {
        Ok(tz) => dt.with_timezone(&tz).format("%H:%M").to_string(),
        Err(_) => format!("{} UTC", dt.format("%H:%M")),
    };

    req(
        matches!(
            snapshot.plan_status.as_str(),
            "in_progress"
                | "complete"
                | "no_plan"
                | "rest_day"
                | "not_scored"
                | "insufficient_evidence"
                | "range"
        ),
        "plan status",
    )?;
    if let Some(a) = snapshot.study.aligned_ms {
        req(a >= 0, "aligned_ms")?;
    }
    if let Some(t) = snapshot.study.target_ms {
        req(t >= 1, "target_ms")?;
    }
    if let Some(c) = snapshot.study.coverage {
        req(c.is_finite() && (0.0..=1.0).contains(&c), "coverage")?;
    }
    if let (Some(comp), Some(plan)) = (snapshot.outcomes.completed, snapshot.outcomes.planned) {
        req(comp <= plan, "outcomes")?;
    }
    req(
        matches!(
            snapshot.focus.state.as_str(),
            "idle"
                | "requested"
                | "pending_target"
                | "active"
                | "partial"
                | "unavailable"
                | "ended"
                | "revoked"
                | "expired"
                | "break"
        ),
        "focus state",
    )?;
    req(
        matches!(
            snapshot.focus.phone_actual.as_str(),
            "applied"
                | "requested"
                | "pending"
                | "unavailable"
                | "expired"
                | "released"
                | "revoked"
                | "conflict"
                | "idle"
                | "unknown"
        ),
        "phone status",
    )?;

    for h in [
        &snapshot.health.desktop,
        &snapshot.health.browser,
        &snapshot.health.student_tracker,
        &snapshot.health.android,
    ] {
        req(
            matches!(
                h.as_str(),
                "available" | "unavailable" | "unknown" | "paused" | "revoked" | "syncing"
            ),
            "health enum",
        )?;
    }

    let phone = if snapshot.health.android == "available" && snapshot.focus.phone_confirmed_fresh {
        if snapshot.focus.phone_actual == "unavailable" {
            "applied".to_string()
        } else {
            snapshot.focus.phone_actual.clone()
        }
    } else {
        "unavailable".to_string()
    };

    let mode = if matches!(
        snapshot.focus.state.as_str(),
        "active" | "partial" | "requested" | "pending_target"
    ) {
        "focus"
    } else if snapshot.focus.state == "break" {
        "break"
    } else if matches!(snapshot.plan_status.as_str(), "complete" | "range") {
        "review"
    } else if snapshot.plan_status == "rest_day" {
        "rest"
    } else if snapshot.plan_status == "no_plan" {
        "no_plan"
    } else {
        "daily"
    }
    .to_string();

    req(snapshot.wallpaper_tasks.len() <= 50, "task list")?;
    let mut tasks = Vec::new();
    for (i, item) in snapshot.wallpaper_tasks.iter().take(3).enumerate() {
        req(
            matches!(item.status.as_str(), "done" | "in_progress" | "todo"),
            "task status",
        )?;
        let alias = if allow_aliases && item.alias_approved {
            item.public_alias.as_deref().and_then(safe_alias)
        } else {
            None
        };
        tasks.push(ProjectedTask {
            label: alias.unwrap_or_else(|| format!("Planned task {}", i + 1)),
            status: item.status.clone(),
        });
    }

    req(
        matches!(
            snapshot.score.status.as_str(),
            "in_progress"
                | "no_plan"
                | "rest_day"
                | "not_scored"
                | "insufficient_evidence"
                | "range"
                | "complete"
        ),
        "score status",
    )?;
    let mut score = ProjectedScore {
        state: "hidden".to_string(),
        text: None,
    };
    if show_score {
        if snapshot.score.status == "complete" && snapshot.plan_status == "complete" {
            let v = snapshot
                .score
                .value
                .ok_or_else(|| Rejected("score exact".to_string()))?;
            req(v.is_finite() && (0.0..=100.0).contains(&v), "score exact")?;
            score = ProjectedScore {
                state: "complete".to_string(),
                text: Some(format_score_num(v)),
            };
        } else if snapshot.score.status == "range"
            && matches!(snapshot.plan_status.as_str(), "complete" | "range")
        {
            let lo = snapshot
                .score
                .lower
                .ok_or_else(|| Rejected("score range".to_string()))?;
            let hi = snapshot
                .score
                .upper
                .ok_or_else(|| Rejected("score range".to_string()))?;
            req(
                lo.is_finite() && hi.is_finite() && 0.0 <= lo && lo <= hi && hi <= 100.0,
                "score range",
            )?;
            score = ProjectedScore {
                state: "range".to_string(),
                text: Some(format!(
                    "{}\u{2013}{}",
                    format_score_num(lo),
                    format_score_num(hi)
                )),
            };
        } else {
            let st = if matches!(snapshot.score.status.as_str(), "complete" | "range") {
                "in_progress".to_string()
            } else {
                snapshot.score.status.clone()
            };
            score = ProjectedScore {
                state: st,
                text: None,
            };
        }
    }

    let mut aligned_ms = snapshot.study.aligned_ms;
    let mut target_ms = snapshot.study.target_ms;
    let mut coverage = snapshot.study.coverage;
    let mut completed = snapshot.outcomes.completed;
    let mut planned = snapshot.outcomes.planned;
    if matches!(snapshot.plan_status.as_str(), "rest_day" | "no_plan") {
        tasks.clear();
        completed = None;
        planned = None;
        coverage = None;
        aligned_ms = None;
        target_ms = None;
        if show_score {
            score = ProjectedScore {
                state: snapshot.plan_status.clone(),
                text: None,
            };
        }
    }

    Ok(ProjectedView {
        mode,
        reason: None,
        date: Some(snapshot.local_date.clone()),
        as_of_label: Some(timestamp_label),
        plan_status: Some(snapshot.plan_status.clone()),
        aligned_ms,
        target_ms,
        coverage,
        completed,
        planned,
        tasks,
        score: Some(score),
        focus: Some(snapshot.focus.state.clone()),
        phone: Some(phone),
        health: Some(ProjectedHealth {
            desktop: snapshot.health.desktop.clone(),
            browser: snapshot.health.browser.clone(),
            student_tracker: snapshot.health.student_tracker.clone(),
            android: snapshot.health.android.clone(),
        }),
    })
}

pub struct SnapshotController {
    epoch: Option<Uuid>,
    seq: Option<u64>,
    view: Option<ProjectedView>,
    received_mono: Option<i64>,
    valid_until: Option<i64>,
    connected: bool,
    local_privacy: bool,
    locked: bool,
    allow_aliases: bool,
    show_score: bool,
}

impl SnapshotController {
    pub fn new(allow_aliases: bool, show_score: bool) -> Self {
        Self {
            epoch: None,
            seq: None,
            view: None,
            received_mono: None,
            valid_until: None,
            connected: false,
            local_privacy: false,
            locked: false,
            allow_aliases,
            show_score,
        }
    }

    pub fn connect(&mut self, epoch: Uuid) {
        if self.epoch != Some(epoch) {
            self.seq = None;
        }
        self.epoch = Some(epoch);
        self.connected = true;
        self.view = None;
        self.received_mono = None;
    }

    pub fn disconnect(&mut self) {
        self.connected = false;
        self.view = None;
        self.received_mono = None;
    }

    pub fn set_locked(&mut self, value: bool) {
        self.locked = value;
        self.view = None;
        self.received_mono = None;
    }

    pub fn set_privacy(&mut self, value: bool) {
        self.local_privacy = value;
        self.view = None;
        self.received_mono = None;
    }

    pub fn apply(
        &mut self,
        snapshot: &DailySnapshot,
        mono: i64,
        wall: i64,
    ) -> Result<(), Rejected> {
        req(
            self.connected && Some(snapshot.engine_epoch) == self.epoch,
            "wrong connection epoch",
        )?;
        let seq_ok = match self.seq {
            None => true,
            Some(prev) => {
                snapshot.snapshot_seq > prev
                    || (snapshot.snapshot_seq == prev && self.view.is_none())
            }
        };
        req(seq_ok, "old/duplicate snapshot")?;
        req(
            snapshot.as_of_ms >= wall - STALE_MS && snapshot.as_of_ms <= wall + 5_000,
            "stale/future snapshot",
        )?;
        req(mono >= 0, "monotonic time")?;

        let view = match project(snapshot, self.allow_aliases, self.show_score) {
            Ok(v) => v,
            Err(e) => {
                self.view = None;
                self.received_mono = None;
                return Err(e);
            }
        };
        self.view = Some(view);
        self.seq = Some(snapshot.snapshot_seq);
        self.received_mono = Some(mono);
        let age = (wall - snapshot.as_of_ms).max(0);
        self.valid_until = Some(mono + (STALE_MS - age).max(0));
        Ok(())
    }

    pub fn current(&self, mono: i64) -> ProjectedView {
        if self.locked || self.local_privacy {
            return ProjectedView::privacy("Personal details hidden");
        }
        if !self.connected || self.view.is_none() {
            return ProjectedView::offline("Waiting for LifeOS");
        }
        let rec = self.received_mono.unwrap_or(i64::MAX);
        let until = self.valid_until.unwrap_or(i64::MIN);
        if mono < rec || mono >= until {
            return ProjectedView::offline("Snapshot unavailable");
        }
        self.view.clone().unwrap()
    }
}

pub fn visible_fingerprint(view: &ProjectedView, layout_key: &str) -> String {
    let mut stripped = view.clone();
    stripped.as_of_label = None;
    let payload = serde_json::to_vec(&(&stripped, layout_key)).unwrap_or_default();
    let digest = Sha256::digest(&payload);
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

pub struct RefreshGate {
    min_ms: i64,
    last_mono: Option<i64>,
    last_hash: Option<String>,
    last_mode: Option<String>,
    pub suppressed: bool,
}

impl RefreshGate {
    pub fn new(min_ms: i64) -> Self {
        Self {
            min_ms,
            last_mono: None,
            last_hash: None,
            last_mode: None,
            suppressed: false,
        }
    }

    pub fn decision(
        &self,
        view: &ProjectedView,
        layout_key: &str,
        mono: i64,
        forced: bool,
    ) -> (bool, String) {
        let h = visible_fingerprint(view, layout_key);
        let urgent = matches!(view.mode.as_str(), "privacy" | "offline")
            && self.last_mode.as_deref() != Some(view.mode.as_str());
        if self.last_hash.as_deref() == Some(h.as_str()) {
            return (false, h);
        }
        if urgent || forced {
            return (true, h);
        }
        if self.suppressed {
            return (false, h);
        }
        match self.last_mono {
            None => (true, h),
            Some(prev) if mono < prev || mono - prev >= self.min_ms => (true, h),
            Some(_) => (false, h),
        }
    }

    pub fn committed(&mut self, view: &ProjectedView, hash: String, mono: i64) {
        self.last_hash = Some(hash);
        self.last_mono = Some(mono);
        self.last_mode = Some(view.mode.clone());
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutKind {
    Wide,
    Compact,
    Minimal,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MonitorLayout {
    pub kind: LayoutKind,
    pub scale: f64,
    pub rect: (f64, f64, f64, f64),
    pub safe: (i32, i32, i32, i32),
    pub base: (i32, i32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    pub width: i32,
    pub height: i32,
    pub work: (i32, i32, i32, i32),
    pub icon_fraction: f64,
    pub icon_side: String,
}

impl Monitor {
    pub fn validate(&self) -> Result<(), Rejected> {
        req((320..=7680).contains(&self.width), "size")?;
        req((240..=4320).contains(&self.height), "size")?;
        req(
            (self.width as i64) * (self.height as i64) <= 33_177_600,
            "pixel budget",
        )?;
        let (l, t, r, b) = self.work;
        req(
            0 <= l && l < r && r <= self.width && 0 <= t && t < b && b <= self.height,
            "work area",
        )?;
        req(
            self.icon_fraction.is_finite()
                && (0.0..=0.5).contains(&self.icon_fraction)
                && matches!(self.icon_side.as_str(), "left" | "right" | "none"),
            "icon zone",
        )?;
        Ok(())
    }

    pub fn layout(&self) -> Result<MonitorLayout, Rejected> {
        self.validate()?;
        let (mut l, mut t, mut r, mut b) = self.work;
        let margin = 12i32.max(((self.width.min(self.height) as f64) * 0.035).round() as i32);
        let reserve = (((r - l) as f64) * self.icon_fraction).round() as i32;
        if self.icon_side == "left" {
            l += reserve;
        } else if self.icon_side == "right" {
            r -= reserve;
        }
        l += margin;
        r -= margin;
        t += margin;
        b -= margin;
        let w = r - l;
        let h = b - t;
        req(w >= 80 && h >= 80, "safe area too small")?;

        let (mut tw, mut th, mut kind) = if (w as f64) / (h as f64) >= 1.12 {
            (1152, 874, LayoutKind::Wide)
        } else {
            (670, 910, LayoutKind::Compact)
        };
        let mut scale = (w as f64 / tw as f64).min(h as f64 / th as f64);
        if scale < 0.43 {
            tw = 440;
            th = 370;
            kind = LayoutKind::Minimal;
            scale = (w as f64 / tw as f64).min(h as f64 / th as f64);
        }
        req(scale >= 0.35, "safe layout too small")?;
        let x = l as f64 + (w as f64 - tw as f64 * scale) / 2.0;
        let y = t as f64 + (h as f64 - th as f64 * scale) / 2.0;
        Ok(MonitorLayout {
            kind,
            scale,
            rect: (x, y, x + tw as f64 * scale, y + th as f64 * scale),
            safe: (l, t, r, b),
            base: (tw, th),
        })
    }
}

pub trait WallpaperAdapter {
    fn get_wallpaper(&self, monitor: &str) -> Option<String>;
    fn set_wallpaper(&mut self, monitor: &str, path: &str) -> bool;
}

#[derive(Debug, Default)]
pub struct MockWallpaperAdapter {
    pub paths: HashMap<String, String>,
    pub fail: std::collections::HashSet<String>,
}

impl MockWallpaperAdapter {
    pub fn with_monitors(monitors: &[(&str, &str)]) -> Self {
        let mut paths = HashMap::new();
        for (m, p) in monitors {
            paths.insert((*m).to_string(), (*p).to_string());
        }
        Self {
            paths,
            fail: Default::default(),
        }
    }
}

impl WallpaperAdapter for MockWallpaperAdapter {
    fn get_wallpaper(&self, monitor: &str) -> Option<String> {
        self.paths.get(monitor).cloned()
    }

    fn set_wallpaper(&mut self, monitor: &str, path: &str) -> bool {
        if self.fail.contains(monitor) || !self.paths.contains_key(monitor) {
            return false;
        }
        self.paths.insert(monitor.to_string(), path.to_string());
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorOwnership {
    pub original: String,
    pub last: Option<String>,
    pub owned: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyOutcome {
    Disabled,
    ExternalChange,
    Failed,
    Uncertain,
    Applied,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreOutcome {
    Restored,
    RestoreFailed,
    LeftUnchanged,
}

fn paths_equal(a: &str, b: &str) -> bool {
    #[cfg(windows)]
    {
        a.eq_ignore_ascii_case(b)
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

pub struct WallpaperOwnership<A: WallpaperAdapter> {
    pub adapter: A,
    pub monitors: BTreeMap<String, MonitorOwnership>,
    pub enabled: bool,
}

impl<A: WallpaperAdapter> WallpaperOwnership<A> {
    pub fn new(adapter: A) -> Self {
        Self {
            adapter,
            monitors: BTreeMap::new(),
            enabled: false,
        }
    }

    pub fn enable(&mut self, monitors: &[&str], compatible: bool) -> Result<(), Rejected> {
        req(
            !self.enabled && compatible,
            "enable requires compatible explicit mode",
        )?;
        self.enabled = true;
        self.monitors.clear();
        for &m in monitors {
            if let Some(p) = self.adapter.get_wallpaper(m) {
                self.monitors.insert(
                    m.to_string(),
                    MonitorOwnership {
                        original: p,
                        last: None,
                        owned: true,
                    },
                );
            }
        }
        Ok(())
    }

    pub fn apply(&mut self, monitor: &str, path: &str) -> ApplyOutcome {
        if !self.enabled {
            return ApplyOutcome::Disabled;
        }
        let Some(state) = self.monitors.get_mut(monitor) else {
            return ApplyOutcome::Disabled;
        };
        if !state.owned {
            return ApplyOutcome::ExternalChange;
        }
        let current = self.adapter.get_wallpaper(monitor);
        let expected = state.last.as_deref().unwrap_or(&state.original);
        if !current.as_deref().is_some_and(|c| paths_equal(c, expected)) {
            state.owned = false;
            return ApplyOutcome::ExternalChange;
        }
        if !self.adapter.set_wallpaper(monitor, path) {
            return ApplyOutcome::Failed;
        }
        state.last = Some(path.to_string());
        if !self
            .adapter
            .get_wallpaper(monitor)
            .as_deref()
            .is_some_and(|c| paths_equal(c, path))
        {
            state.owned = false;
            return ApplyOutcome::Uncertain;
        }
        ApplyOutcome::Applied
    }

    pub fn disable(&mut self) -> BTreeMap<String, RestoreOutcome> {
        let mut result = BTreeMap::new();
        for (m, s) in &self.monitors {
            let outcome = if s.owned
                && s.last.as_deref().is_some_and(|last| {
                    self.adapter
                        .get_wallpaper(m)
                        .as_deref()
                        .is_some_and(|cur| paths_equal(cur, last))
                }) {
                if self.adapter.set_wallpaper(m, &s.original) {
                    RestoreOutcome::Restored
                } else {
                    RestoreOutcome::RestoreFailed
                }
            } else {
                RestoreOutcome::LeftUnchanged
            };
            result.insert(m.clone(), outcome);
        }
        self.enabled = false;
        result
    }
}
