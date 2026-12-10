use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::str::FromStr;

use chrono::{NaiveDate, TimeZone};
use chrono_tz::Tz;
use lifeos_contracts::{DailyPlanSpec, ManualRecord};
use lifeos_storage::algebra;
use serde::{Deserialize, Serialize};

use crate::context::FusedCell;

pub const MINUTE_MS: i64 = 60_000;
const QUALIFIED: &[&str] = &["interactive_evidence", "recent_input", "passive_supported"];
const KNOWN: &[&str] = &["aligned", "unplanned", "off_plan_candidate"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalyticsError(pub String);

impl std::fmt::Display for AnalyticsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for AnalyticsError {}

pub fn day_bounds(day: &str, tz_name: &str) -> Result<(i64, i64), AnalyticsError> {
    let d = NaiveDate::parse_from_str(day, "%Y-%m-%d")
        .map_err(|e| AnalyticsError(format!("invalid local date '{day}': {e}")))?;
    let next_d = d
        .succ_opt()
        .ok_or_else(|| AnalyticsError("date overflow".to_string()))?;
    let tz = Tz::from_str(tz_name)
        .map_err(|e| AnalyticsError(format!("invalid timezone '{tz_name}': {e}")))?;
    let start_dt = tz
        .from_local_datetime(&d.and_hms_opt(0, 0, 0).unwrap())
        .earliest()
        .ok_or_else(|| AnalyticsError("ambiguous day start".to_string()))?;
    let end_dt = tz
        .from_local_datetime(&next_d.and_hms_opt(0, 0, 0).unwrap())
        .earliest()
        .ok_or_else(|| AnalyticsError("ambiguous day end".to_string()))?;
    Ok((start_dt.timestamp_millis(), end_dt.timestamp_millis()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slice {
    pub start: i64,
    pub end: i64,
    pub category: String,
    pub project: Option<String>,
    pub engagement: String,
    pub alignment: String,
    pub confidence: String,
    pub hard_boundary: bool,
}

impl Slice {
    pub fn from_fused(c: &FusedCell) -> Self {
        Self {
            start: c.start,
            end: c.end,
            category: c.person.category.clone(),
            project: c.person.project.clone(),
            engagement: c.person.engagement.clone(),
            alignment: c.person.alignment.clone(),
            confidence: c.person.confidence.clone(),
            hard_boundary: c.hard_boundary,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManualEntry {
    pub start: i64,
    pub end: i64,
    pub category: String,
    pub project: Option<String>,
    pub alignment: String,
    pub confirmed: bool,
}

impl ManualEntry {
    pub fn from_record(r: &ManualRecord) -> Self {
        Self {
            start: r.start_utc_ms,
            end: r.end_utc_ms,
            category: r.category_key.clone(),
            project: r.project_key.clone(),
            alignment: r.alignment.clone(),
            confirmed: r.confirmed,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct OutcomeInput {
    pub task_id: String,
    pub weight: f64,
    pub progress: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlanInput {
    pub day_start: i64,
    pub day_end: i64,
    pub windows: Vec<(i64, i64)>,
    pub breaks: Vec<(i64, i64)>,
    pub target_ms: i64,
    pub outcomes: Vec<OutcomeInput>,
    pub weights: BTreeMap<String, f64>,
    pub include_confirmed_self_report: bool,
    pub coverage_gate: f64,
    pub rest_day: bool,
    pub policy_version: String,
    pub plan_version: String,
}

impl PlanInput {
    pub fn default_weights() -> BTreeMap<String, f64> {
        let mut w = BTreeMap::new();
        w.insert("outcomes".to_string(), 50.0);
        w.insert("attainment".to_string(), 30.0);
        w.insert("alignment".to_string(), 20.0);
        w
    }

    pub fn from_spec(spec: &DailyPlanSpec) -> Result<Self, AnalyticsError> {
        let (day_start, day_end) = day_bounds(&spec.local_date, &spec.timezone)?;
        let weights = if spec.weights.is_empty() {
            Self::default_weights()
        } else {
            spec.weights.clone()
        };
        Ok(Self {
            day_start,
            day_end,
            windows: spec.windows.clone(),
            breaks: spec.breaks.clone(),
            target_ms: spec.target_ms,
            outcomes: spec
                .outcomes
                .iter()
                .map(|o| OutcomeInput {
                    task_id: o.task_id.clone(),
                    weight: o.weight,
                    progress: o.progress,
                })
                .collect(),
            weights,
            include_confirmed_self_report: spec.include_confirmed_self_report,
            coverage_gate: spec.coverage_gate,
            rest_day: spec.rest_day,
            policy_version: spec.policy_version.clone(),
            plan_version: spec.revision.to_string(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    pub start: i64,
    pub end: i64,
    pub state: String,
    pub evidence: String,
    pub category: String,
    pub project: Option<String>,
    pub reason: String,
    pub hard_boundary: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScopeMetrics {
    pub scope_ms: i64,
    pub aligned_ms: i64,
    pub unplanned_ms: i64,
    pub off_plan_ms: i64,
    pub unknown_ms: i64,
    pub coverage: Option<f64>,
    pub known_alignment: Option<f64>,
    pub evidence_ms: BTreeMap<String, i64>,
    pub category_ms: BTreeMap<String, i64>,
    pub unknown_reasons_ms: BTreeMap<String, i64>,
    pub aligned_interactive_ms: i64,
    pub aligned_passive_ms: i64,
    pub aligned_self_reported_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutcomesSummary {
    pub total_weight: f64,
    pub known_weight: f64,
    pub completed_weight: f64,
    pub coverage: Option<f64>,
    pub lower: Option<f64>,
    pub upper: Option<f64>,
    pub planned_tasks: usize,
    pub completed_tasks: usize,
    pub unknown_tasks: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawMetrics {
    pub evidence_qualified_ms: i64,
    pub evidence_category_ms: BTreeMap<String, i64>,
    pub engagement_ms: BTreeMap<String, i64>,
    pub device_usage_ms: Option<BTreeMap<String, i64>>,
    pub observed_device_union_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FocusBouts {
    pub aligned_bouts: usize,
    pub longest_bout_ms: i64,
    pub off_plan_episodes: usize,
    pub off_plan_ms: i64,
    pub observed_recovery_ms: Vec<i64>,
    pub median_recovery_ms: Option<f64>,
    pub censored_recoveries: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComponentScore {
    pub low: f64,
    pub high: f64,
    pub coverage: Option<f64>,
    pub weight: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvaluationReport {
    pub status: String,
    pub reason: Option<String>,
    pub policy_version: String,
    pub plan_version: String,
    pub weights: BTreeMap<String, f64>,
    pub scope_ms: i64,
    pub elapsed: Option<ScopeMetrics>,
    pub outcomes: Option<OutcomesSummary>,
    pub focus: Option<FocusBouts>,
    pub raw: RawMetrics,
    pub components: BTreeMap<String, ComponentScore>,
    pub aligned_target_progress: Option<f64>,
    pub score_range: Option<(f64, f64)>,
    pub score: Option<f64>,
}

fn check_interval(a: i64, b: i64) -> Result<(i64, i64), AnalyticsError> {
    if b <= a {
        return Err(AnalyticsError(format!("invalid interval [{a}, {b})")));
    }
    Ok((a, b))
}

pub fn validate_slices(rows: &[Slice]) -> Result<Vec<Slice>, AnalyticsError> {
    let mut sorted = rows.to_vec();
    sorted.sort_by_key(|r| (r.start, r.end));
    for (i, r) in sorted.iter().enumerate() {
        check_interval(r.start, r.end)?;
        if i > 0 && sorted[i - 1].end > r.start {
            return Err(AnalyticsError("person timeline overlaps".to_string()));
        }
    }
    Ok(sorted)
}

fn slice_status(r: Option<&Slice>) -> (&'static str, &'static str) {
    let Some(r) = r else {
        return ("unknown", "missing");
    };
    if r.alignment == "conflict" || r.category == "mixed" {
        return ("unknown", "conflict");
    }
    if r.category == "private" || r.engagement == "private" {
        return ("unknown", "private");
    }
    if r.engagement == "unavailable" || r.category == "unavailable" {
        return ("unknown", "device_unavailable");
    }
    if QUALIFIED.contains(&r.engagement.as_str())
        && KNOWN.contains(&r.alignment.as_str())
        && matches!(r.confidence.as_str(), "medium" | "high")
    {
        let st = match r.alignment.as_str() {
            "aligned" => "aligned",
            "unplanned" => "unplanned",
            "off_plan_candidate" => "off_plan_candidate",
            _ => "unknown",
        };
        return (st, "qualified_context");
    }
    ("unknown", "unverified_or_uncategorized")
}

pub fn scope_cells(
    rows: &[Slice],
    windows: &[(i64, i64)],
    manual: &[ManualEntry],
    include_manual: bool,
) -> Result<Vec<Cell>, AnalyticsError> {
    let rows = validate_slices(rows)?;
    for m in manual {
        check_interval(m.start, m.end)?;
        if !matches!(m.alignment.as_str(), "aligned" | "unplanned") {
            return Err(AnalyticsError(
                "manual alignment must be explicit and nonpunitive".to_string(),
            ));
        }
    }

    let mut out: Vec<Cell> = Vec::new();
    for (lo, hi) in algebra::union(windows) {
        let mut points: BTreeSet<i64> = BTreeSet::from([lo, hi]);
        let mut starts: HashMap<i64, Vec<(bool, usize)>> = HashMap::new();
        let mut ends: HashMap<i64, Vec<(bool, usize)>> = HashMap::new();

        for (i, r) in rows.iter().enumerate() {
            let a = lo.max(r.start);
            let b = hi.min(r.end);
            if a < b {
                starts.entry(a).or_default().push((false, i));
                ends.entry(b).or_default().push((false, i));
                points.insert(a);
                points.insert(b);
            }
        }
        if include_manual {
            for (i, m) in manual.iter().enumerate() {
                let a = lo.max(m.start);
                let b = hi.min(m.end);
                if a < b && m.confirmed {
                    starts.entry(a).or_default().push((true, i));
                    ends.entry(b).or_default().push((true, i));
                    points.insert(a);
                    points.insert(b);
                }
            }
        }

        let mut active_r: BTreeSet<usize> = BTreeSet::new();
        let mut active_m: BTreeSet<usize> = BTreeSet::new();
        let ps: Vec<i64> = points.into_iter().collect();
        for pair in ps.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if let Some(es) = ends.get(&a) {
                for (is_m, idx) in es {
                    if *is_m {
                        active_m.remove(idx);
                    } else {
                        active_r.remove(idx);
                    }
                }
            }
            if let Some(ss) = starts.get(&a) {
                for (is_m, idx) in ss {
                    if *is_m {
                        active_m.insert(*idx);
                    } else {
                        active_r.insert(*idx);
                    }
                }
            }

            let r_opt = active_r.iter().next().map(|idx| &rows[*idx]);
            let (st0, rsn0) = slice_status(r_opt);
            let mut state = st0.to_string();
            let mut reason = rsn0.to_string();
            let mut ev = if state != "unknown" {
                r_opt.unwrap().engagement.clone()
            } else {
                "unknown".to_string()
            };
            let (mut cat, mut proj) = match r_opt {
                Some(r) => (r.category.clone(), r.project.clone()),
                None => ("unknown".to_string(), None),
            };
            let hard = a == lo || r_opt.is_some_and(|r| r.start == a && r.hard_boundary);

            if !active_m.is_empty() && state == "unknown" && reason != "conflict" {
                let ids: BTreeSet<(&str, Option<&str>, &str)> = active_m
                    .iter()
                    .map(|idx| {
                        let m = &manual[*idx];
                        (
                            m.category.as_str(),
                            m.project.as_deref(),
                            m.alignment.as_str(),
                        )
                    })
                    .collect();
                if ids.len() == 1 {
                    let (mc, mp, ma) = ids.into_iter().next().unwrap();
                    cat = mc.to_string();
                    proj = mp.map(str::to_string);
                    state = ma.to_string();
                    ev = "self_reported".to_string();
                    reason = "confirmed_manual".to_string();
                } else {
                    reason = "manual_conflict".to_string();
                }
            }

            let cell = Cell {
                start: a,
                end: b,
                state: state.clone(),
                evidence: ev.clone(),
                category: cat.clone(),
                project: proj.clone(),
                reason: reason.clone(),
                hard_boundary: hard,
            };
            if let Some(prev) = out.last_mut()
                && !hard
                && prev.end == a
                && prev.state == state
                && prev.evidence == ev
                && prev.category == cat
                && prev.project == proj
                && prev.reason == reason
            {
                prev.end = b;
            } else {
                out.push(cell);
            }
        }
    }
    Ok(out)
}

pub fn metrics(cells: &[Cell]) -> ScopeMetrics {
    let mut totals: BTreeMap<String, i64> = BTreeMap::new();
    let mut evidence: BTreeMap<String, i64> = BTreeMap::new();
    let mut categories: BTreeMap<String, i64> = BTreeMap::new();
    let mut reasons: BTreeMap<String, i64> = BTreeMap::new();
    let mut aligned_interactive_ms = 0i64;
    let mut aligned_passive_ms = 0i64;
    let mut aligned_self_reported_ms = 0i64;

    for c in cells {
        let n = c.end - c.start;
        *totals.entry(c.state.clone()).or_insert(0) += n;
        *evidence.entry(c.evidence.clone()).or_insert(0) += n;
        if c.state != "unknown" {
            *categories.entry(c.category.clone()).or_insert(0) += n;
        } else {
            *reasons.entry(c.reason.clone()).or_insert(0) += n;
        }
        if c.state == "aligned" {
            if matches!(c.evidence.as_str(), "interactive_evidence" | "recent_input") {
                aligned_interactive_ms += n;
            } else if c.evidence == "passive_supported" {
                aligned_passive_ms += n;
            } else if c.evidence == "self_reported" {
                aligned_self_reported_ms += n;
            }
        }
    }

    let scope_ms: i64 = totals.values().sum();
    let aligned_ms = *totals.get("aligned").unwrap_or(&0);
    let unplanned_ms = *totals.get("unplanned").unwrap_or(&0);
    let off_plan_ms = *totals.get("off_plan_candidate").unwrap_or(&0);
    let unknown_ms = *totals.get("unknown").unwrap_or(&0);
    let known = scope_ms - unknown_ms;

    ScopeMetrics {
        scope_ms,
        aligned_ms,
        unplanned_ms,
        off_plan_ms,
        unknown_ms,
        coverage: (scope_ms > 0).then(|| known as f64 / scope_ms as f64),
        known_alignment: (known > 0).then(|| aligned_ms as f64 / known as f64),
        evidence_ms: evidence,
        category_ms: categories,
        unknown_reasons_ms: reasons,
        aligned_interactive_ms,
        aligned_passive_ms,
        aligned_self_reported_ms,
    }
}

pub fn outcomes_summary(outcomes: &[OutcomeInput]) -> Result<OutcomesSummary, AnalyticsError> {
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut total = 0.0f64;
    let mut known = 0.0f64;
    let mut credit = 0.0f64;
    let mut completed_tasks = 0usize;
    let mut unknown_tasks = 0usize;

    for o in outcomes {
        if o.task_id.is_empty() || !seen.insert(&o.task_id) {
            return Err(AnalyticsError("duplicate/empty planned task".to_string()));
        }
        if !o.weight.is_finite() || o.weight <= 0.0 {
            return Err(AnalyticsError("invalid outcome weight".to_string()));
        }
        total += o.weight;
        match o.progress {
            Some(p) => {
                if !p.is_finite() || !(0.0..=1.0).contains(&p) {
                    return Err(AnalyticsError("invalid outcome progress".to_string()));
                }
                known += o.weight;
                credit += o.weight * p;
                if (p - 1.0).abs() < 1e-12 {
                    completed_tasks += 1;
                }
            }
            None => {
                unknown_tasks += 1;
            }
        }
    }

    Ok(OutcomesSummary {
        total_weight: total,
        known_weight: known,
        completed_weight: credit,
        coverage: (total > 0.0).then(|| known / total),
        lower: (total > 0.0).then(|| credit / total),
        upper: (total > 0.0).then(|| 1.0f64.min((credit + total - known) / total)),
        planned_tasks: outcomes.len(),
        completed_tasks,
        unknown_tasks,
    })
}

pub fn validate_plan(plan: &PlanInput) -> Result<(), AnalyticsError> {
    check_interval(plan.day_start, plan.day_end)?;
    if !plan.coverage_gate.is_finite() || !(0.0..=1.0).contains(&plan.coverage_gate) {
        return Err(AnalyticsError("invalid coverage gate".to_string()));
    }
    if plan.target_ms < 0 {
        return Err(AnalyticsError("invalid target_ms".to_string()));
    }
    for (k, v) in &plan.weights {
        if !matches!(k.as_str(), "outcomes" | "attainment" | "alignment")
            || !v.is_finite()
            || *v < 0.0
        {
            return Err(AnalyticsError("invalid weights".to_string()));
        }
    }
    if !plan.rest_day {
        let sum: f64 = plan.weights.values().sum();
        if (sum - 100.0).abs() > 1e-9 {
            return Err(AnalyticsError("weights must total 100".to_string()));
        }
    }
    for &(a, b) in plan.windows.iter().chain(plan.breaks.iter()) {
        check_interval(a, b)?;
        if a < plan.day_start || b > plan.day_end {
            return Err(AnalyticsError(
                "plan interval outside civil day".to_string(),
            ));
        }
    }
    outcomes_summary(&plan.outcomes)?;
    Ok(())
}

pub fn plan_scope(plan: &PlanInput) -> Vec<(i64, i64)> {
    algebra::subtract(&plan.windows, &plan.breaks)
}

pub fn raw_metrics(
    rows: &[Slice],
    day_start: i64,
    day_end: i64,
    device_usage: Option<&BTreeMap<String, Vec<(i64, i64)>>>,
) -> Result<RawMetrics, AnalyticsError> {
    let rows = validate_slices(rows)?;
    let window = vec![(day_start, day_end)];
    let q: Vec<(i64, i64)> = rows
        .iter()
        .filter(|r| QUALIFIED.contains(&r.engagement.as_str()))
        .map(|r| (r.start, r.end))
        .collect();
    let mut by_category: BTreeMap<String, i64> = BTreeMap::new();
    let mut by_engagement: BTreeMap<String, i64> = BTreeMap::new();
    for r in &rows {
        let a = day_start.max(r.start);
        let b = day_end.min(r.end);
        if b > a && QUALIFIED.contains(&r.engagement.as_str()) {
            *by_category.entry(r.category.clone()).or_insert(0) += b - a;
            *by_engagement.entry(r.engagement.clone()).or_insert(0) += b - a;
        }
    }

    let (dev_usage_ms, dev_union_ms) = match device_usage {
        Some(map) => {
            let mut per = BTreeMap::new();
            let mut all_spans = Vec::new();
            for (d, spans) in map {
                per.insert(
                    d.clone(),
                    algebra::total_duration_ms(&algebra::intersection(spans, &window)),
                );
                all_spans.extend_from_slice(spans);
            }
            let union_ms = algebra::total_duration_ms(&algebra::intersection(&all_spans, &window));
            (Some(per), Some(union_ms))
        }
        None => (None, None),
    };

    Ok(RawMetrics {
        evidence_qualified_ms: algebra::total_duration_ms(&algebra::intersection(&q, &window)),
        evidence_category_ms: by_category,
        engagement_ms: by_engagement,
        device_usage_ms: dev_usage_ms,
        observed_device_union_ms: dev_union_ms,
    })
}

pub fn bouts(cells: &[Cell]) -> FocusBouts {
    let mut aligned: Vec<(i64, i64, String)> = Vec::new();
    let mut off: Vec<(i64, i64)> = Vec::new();
    for c in cells {
        if c.state == "aligned" {
            let key = c.project.clone().unwrap_or_else(|| c.category.clone());
            if let Some(last) = aligned.last_mut()
                && !c.hard_boundary
                && last.1 == c.start
                && last.2 == key
            {
                last.1 = c.end;
            } else {
                aligned.push((c.start, c.end, key));
            }
        }
        if c.state == "off_plan_candidate" {
            if let Some(last) = off.last_mut()
                && !c.hard_boundary
                && last.1 == c.start
            {
                last.1 = c.end;
            } else {
                off.push((c.start, c.end));
            }
        }
    }

    let mut recovery = Vec::new();
    let mut censored = 0usize;
    for &(start, end) in &off {
        let _ = start;
        let mut cursor = end;
        let mut ready = false;
        for c in cells {
            if c.end <= end {
                continue;
            }
            if c.start != cursor || c.hard_boundary || c.state == "unknown" {
                break;
            }
            if c.state == "aligned" {
                recovery.push(c.start - end);
                ready = true;
                break;
            }
            cursor = c.end;
        }
        if !ready {
            censored += 1;
        }
    }

    let longest_bout_ms = aligned.iter().map(|(a, b, _)| b - a).max().unwrap_or(0);
    let off_plan_ms = off.iter().map(|(a, b)| b - a).sum();
    let median_recovery_ms = if recovery.is_empty() {
        None
    } else {
        let mut sorted = recovery.clone();
        sorted.sort_unstable();
        let mid = sorted.len() / 2;
        if sorted.len() % 2 == 1 {
            Some(sorted[mid] as f64)
        } else {
            Some((sorted[mid - 1] + sorted[mid]) as f64 / 2.0)
        }
    };

    FocusBouts {
        aligned_bouts: aligned.len(),
        longest_bout_ms,
        off_plan_episodes: off.len(),
        off_plan_ms,
        observed_recovery_ms: recovery,
        median_recovery_ms,
        censored_recoveries: censored,
    }
}

pub fn evaluate(
    plan: &PlanInput,
    rows: &[Slice],
    manual: &[ManualEntry],
    device_usage: Option<&BTreeMap<String, Vec<(i64, i64)>>>,
    now: Option<i64>,
    finalized: bool,
) -> Result<EvaluationReport, AnalyticsError> {
    let rows = validate_slices(rows)?;
    validate_plan(plan)?;

    let cutoff = match now {
        Some(n) => plan.day_end.min(plan.day_start.max(n)),
        None => plan.day_end,
    };
    let full = plan_scope(plan);
    let elapsed_scope = if cutoff > plan.day_start {
        algebra::intersection(&full, &[(plan.day_start, cutoff)])
    } else {
        Vec::new()
    };
    let cells = scope_cells(
        &rows,
        &elapsed_scope,
        manual,
        plan.include_confirmed_self_report,
    )?;
    let m = metrics(&cells);
    let o = outcomes_summary(&plan.outcomes)?;
    let f = bouts(&cells);
    let raw = if cutoff > plan.day_start {
        raw_metrics(&rows, plan.day_start, cutoff, device_usage)?
    } else {
        RawMetrics {
            evidence_qualified_ms: 0,
            evidence_category_ms: BTreeMap::new(),
            engagement_ms: BTreeMap::new(),
            device_usage_ms: device_usage.map(|_| BTreeMap::new()),
            observed_device_union_ms: device_usage.map(|_| 0),
        }
    };

    let aligned_target_progress =
        (plan.target_ms > 0).then(|| 1.0f64.min(m.aligned_ms as f64 / plan.target_ms as f64));
    let full_scope_ms = algebra::total_duration_ms(&full);

    let mut report = EvaluationReport {
        status: String::new(),
        reason: None,
        policy_version: plan.policy_version.clone(),
        plan_version: plan.plan_version.clone(),
        weights: plan.weights.clone(),
        scope_ms: full_scope_ms,
        elapsed: Some(m.clone()),
        outcomes: Some(o.clone()),
        focus: Some(f),
        raw,
        components: BTreeMap::new(),
        aligned_target_progress,
        score_range: None,
        score: None,
    };

    if plan.rest_day {
        report.status = "rest_day".to_string();
        return Ok(report);
    }
    if !finalized || cutoff < plan.day_end {
        report.status = "in_progress".to_string();
        return Ok(report);
    }

    let enabled: BTreeMap<&str, f64> = plan
        .weights
        .iter()
        .filter(|(_, w)| **w > 0.0)
        .map(|(k, w)| (k.as_str(), *w))
        .collect();

    if (enabled.contains_key("attainment") || enabled.contains_key("alignment")) && m.scope_ms == 0
    {
        report.status = "not_scored".to_string();
        report.reason = Some("no_evaluation_scope".to_string());
        return Ok(report);
    }
    if enabled.contains_key("attainment") && (plan.target_ms <= 0 || plan.target_ms > full_scope_ms)
    {
        report.status = "not_scored".to_string();
        report.reason = Some("missing_or_inconsistent_time_target".to_string());
        return Ok(report);
    }
    if enabled.contains_key("outcomes") && o.total_weight == 0.0 {
        report.status = "not_scored".to_string();
        report.reason = Some("no_planned_outcomes".to_string());
        return Ok(report);
    }

    let mut comps: BTreeMap<String, ComponentScore> = BTreeMap::new();
    if let Some(&w) = enabled.get("outcomes") {
        comps.insert(
            "outcomes".to_string(),
            ComponentScore {
                low: o.lower.unwrap_or(0.0),
                high: o.upper.unwrap_or(0.0),
                coverage: o.coverage,
                weight: w,
            },
        );
    }
    if let Some(&w) = enabled.get("attainment") {
        let a = m.aligned_ms as f64;
        let u = m.unknown_ms as f64;
        let t = plan.target_ms as f64;
        comps.insert(
            "attainment".to_string(),
            ComponentScore {
                low: 1.0f64.min(a / t),
                high: 1.0f64.min((a + u) / t),
                coverage: m.coverage,
                weight: w,
            },
        );
    }
    if let Some(&w) = enabled.get("alignment") {
        let a = m.aligned_ms as f64;
        let u = m.unknown_ms as f64;
        let s = m.scope_ms as f64;
        comps.insert(
            "alignment".to_string(),
            ComponentScore {
                low: a / s,
                high: (a + u) / s,
                coverage: m.coverage,
                weight: w,
            },
        );
    }

    let lo: f64 = comps.values().map(|c| c.weight * c.low).sum();
    let hi: f64 = comps.values().map(|c| c.weight * c.high).sum();
    let insufficient = comps
        .values()
        .any(|c| c.coverage.is_none_or(|cov| cov < plan.coverage_gate));

    report.components = comps;
    report.score_range = Some((lo, hi));
    if insufficient {
        report.status = "insufficient_evidence".to_string();
    } else if (hi - lo).abs() < 1e-9 {
        report.status = "complete".to_string();
        report.score = Some(lo);
    } else {
        report.status = "range".to_string();
    }
    Ok(report)
}

pub fn unplanned_day(
    rows: &[Slice],
    day_start: i64,
    day_end: i64,
    device_usage: Option<&BTreeMap<String, Vec<(i64, i64)>>>,
) -> Result<EvaluationReport, AnalyticsError> {
    let raw = raw_metrics(rows, day_start, day_end, device_usage)?;
    Ok(EvaluationReport {
        status: "no_plan".to_string(),
        reason: None,
        policy_version: "1".to_string(),
        plan_version: "0".to_string(),
        weights: BTreeMap::new(),
        scope_ms: 0,
        elapsed: None,
        outcomes: None,
        focus: None,
        raw,
        components: BTreeMap::new(),
        aligned_target_progress: None,
        score_range: None,
        score: None,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlaybackSegment {
    pub wall_start: i64,
    pub wall_end: i64,
    pub content_start: i64,
    pub content_end: i64,
    pub rate: f64,
    pub state: String,
    pub verified: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LectureProgressReport {
    pub unique_content_ms: i64,
    pub content_coverage: f64,
    pub verified_playback_wall_ms: i64,
    pub completion_status: Option<String>,
    pub ignored_segments: usize,
    pub covered_content_ranges: Vec<(i64, i64)>,
}

pub fn lecture_progress(
    length_ms: i64,
    segments: &[PlaybackSegment],
    completion_status: Option<&str>,
) -> Result<LectureProgressReport, AnalyticsError> {
    if length_ms <= 0 {
        return Err(AnalyticsError("invalid lecture duration".to_string()));
    }
    let mut content = Vec::new();
    let mut wall = Vec::new();
    let mut ignored = 0usize;

    for p in segments {
        check_interval(p.wall_start, p.wall_end)?;
        let max_advance = (p.wall_end - p.wall_start) as f64 * p.rate + 2000.0;
        if p.state != "advance"
            || !p.verified
            || !p.rate.is_finite()
            || p.rate <= 0.0
            || p.content_start < 0
            || p.content_end <= p.content_start
            || p.content_end > length_ms
            || (p.content_end - p.content_start) as f64 > max_advance
        {
            ignored += 1;
            continue;
        }
        let a = p.content_start.max(0);
        let b = p.content_end.min(length_ms);
        if a < b {
            content.push((a, b));
            wall.push((p.wall_start, p.wall_end));
        } else {
            ignored += 1;
        }
    }

    let unique = algebra::total_duration_ms(&content);
    Ok(LectureProgressReport {
        unique_content_ms: unique,
        content_coverage: unique as f64 / length_ms as f64,
        verified_playback_wall_ms: algebra::total_duration_ms(&wall),
        completion_status: completion_status.map(str::to_string),
        ignored_segments: ignored,
        covered_content_ranges: algebra::union(&content),
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct WeeklySummary {
    pub status_counts: BTreeMap<String, usize>,
    pub totals: BTreeMap<String, i64>,
    pub known_alignment: Option<f64>,
    pub coverage: Option<f64>,
    pub daily_scores_averaged: bool,
}

pub fn weekly(summaries: &[EvaluationReport]) -> WeeklySummary {
    let mut status_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut totals: BTreeMap<String, i64> = BTreeMap::new();
    for r in summaries {
        *status_counts.entry(r.status.clone()).or_insert(0) += 1;
        if !matches!(r.status.as_str(), "rest_day" | "no_plan" | "in_progress")
            && let Some(ref m) = r.elapsed
        {
            *totals.entry("scope_ms".to_string()).or_insert(0) += m.scope_ms;
            *totals.entry("aligned_ms".to_string()).or_insert(0) += m.aligned_ms;
            *totals.entry("unplanned_ms".to_string()).or_insert(0) += m.unplanned_ms;
            *totals.entry("off_plan_ms".to_string()).or_insert(0) += m.off_plan_ms;
            *totals.entry("unknown_ms".to_string()).or_insert(0) += m.unknown_ms;
        }
    }
    let s = *totals.get("scope_ms").unwrap_or(&0);
    let u = *totals.get("unknown_ms").unwrap_or(&0);
    let a = *totals.get("aligned_ms").unwrap_or(&0);
    let known = s - u;
    WeeklySummary {
        status_counts,
        totals,
        known_alignment: (known > 0).then(|| a as f64 / known as f64),
        coverage: (s > 0).then(|| known as f64 / s as f64),
        daily_scores_averaged: false,
    }
}
