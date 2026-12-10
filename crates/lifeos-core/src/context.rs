use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use lifeos_contracts::{Coverage, FusionIntervalRow, OverrideRecord, StreamKind};
use serde::{Deserialize, Serialize};
use url::Url;

pub const STARTER_RULES_JSON: &str = include_str!(
    "../../lifeos-storage/../../docs/reference/reference_packages/LifeOS_Phase_05_Classifier_and_Validation/rules.json"
);

const BROWSER_APPS: &[&str] = &[
    "app:chrome",
    "app:edge",
    "app:firefox",
    "app:brave",
    "app:vivaldi",
    "app:opera",
];

const QUALIFIED_ENGAGEMENT: &[&str] =
    &["interactive_evidence", "recent_input", "passive_supported"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovedResources {
    #[serde(default)]
    pub youtube_videos: BTreeMap<String, String>,
    #[serde(default)]
    pub github_repos: BTreeMap<String, String>,
    #[serde(default)]
    pub chatgpt_contexts: Vec<String>,
    #[serde(default)]
    pub excluded_domains: Vec<String>,
    #[serde(default)]
    pub excluded_apps: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub id: String,
    pub priority: i64,
    #[serde(default)]
    pub app: Option<String>,
    #[serde(default)]
    pub domain: Option<String>,
    #[serde(default)]
    pub subdomains: bool,
    #[serde(default)]
    pub route: Option<String>,
    pub category: String,
    #[serde(default)]
    pub project: Option<String>,
    pub confidence: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleConfig {
    pub version: u64,
    #[serde(default)]
    pub note: Option<String>,
    pub approved_resources: ApprovedResources,
    pub rules: Vec<Rule>,
}

impl RuleConfig {
    pub fn starter() -> Self {
        serde_json::from_str(STARTER_RULES_JSON).expect("starter rules.json is valid")
    }

    pub fn is_app_excluded(&self, raw_app: &str) -> bool {
        let lower = raw_app.trim().to_ascii_lowercase();
        let norm = normalize_app_subject(&lower);
        self.approved_resources.excluded_apps.iter().any(|ex| {
            let ex_l = ex.trim().to_ascii_lowercase();
            !ex_l.is_empty() && (ex_l == lower || ex_l == norm.as_ref())
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceSpan {
    pub device: String,
    pub kind: StreamKind,
    pub start: i64,
    pub end: i64,
    pub state: Option<String>,
    pub subject: Option<String>,
    pub coverage: Coverage,
    pub payload: serde_json::Map<String, serde_json::Value>,
    pub stream: String,
    pub generation: String,
}

impl SourceSpan {
    pub fn from_fusion_row(r: &FusionIntervalRow) -> Self {
        let payload = serde_json::from_str::<serde_json::Value>(&r.payload_json)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        Self {
            device: r.device_id.to_string(),
            kind: r.kind,
            start: r.start_utc_ms,
            end: r.end_utc_ms,
            state: r.state_key.clone(),
            subject: r.subject_key.clone(),
            coverage: r.coverage,
            payload,
            stream: r.stream_key.clone(),
            generation: r.generation_id.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextOverride {
    pub start: i64,
    pub end: i64,
    pub device: Option<String>,
    pub category: String,
    pub project: Option<String>,
    pub revision: i64,
}

impl ContextOverride {
    pub fn from_record(r: &OverrideRecord) -> Self {
        Self {
            start: r.start_utc_ms,
            end: r.end_utc_ms,
            device: r.device_id.map(|d| d.to_string()),
            category: r.category_key.clone(),
            project: r.project_key.clone(),
            revision: r.created_utc_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ContextPlan {
    pub mode: String,
    pub allowed_categories: Vec<String>,
    pub allowed_projects: Vec<String>,
    pub blocked_categories: Vec<String>,
}

impl ContextPlan {
    pub fn focus(
        allowed_categories: Vec<String>,
        allowed_projects: Vec<String>,
        blocked_categories: Vec<String>,
    ) -> Self {
        Self {
            mode: "focus".to_string(),
            allowed_categories,
            allowed_projects,
            blocked_categories,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub category: String,
    pub project: Option<String>,
    pub confidence: String,
    pub engagement: String,
    pub alignment: String,
    pub reasons: Vec<String>,
    pub devices: Vec<String>,
    pub rule_version: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FusedCell {
    pub start: i64,
    pub end: i64,
    pub person: Decision,
    pub per_device: BTreeMap<String, Decision>,
    pub hard_boundary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SanitizedBrowser {
    pub coverage: Coverage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub route_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule_version: Option<u64>,
}

pub fn normalize_app_subject(subject: &str) -> Cow<'_, str> {
    if subject.starts_with("app:") || subject.starts_with("android:") {
        return Cow::Borrowed(subject);
    }
    match subject.to_ascii_lowercase().as_str() {
        "chrome.exe" => Cow::Borrowed("app:chrome"),
        "msedge.exe" => Cow::Borrowed("app:edge"),
        "firefox.exe" => Cow::Borrowed("app:firefox"),
        "brave.exe" => Cow::Borrowed("app:brave"),
        "vivaldi.exe" => Cow::Borrowed("app:vivaldi"),
        "opera.exe" => Cow::Borrowed("app:opera"),
        "code.exe"
        | "code - insiders.exe"
        | "antigravity.exe"
        | "antigravity ide.exe"
        | "cursor.exe"
        | "windsurf.exe"
        | "zed.exe"
        | "devenv.exe"
        | "idea64.exe"
        | "pycharm64.exe"
        | "rustrover64.exe"
        | "webstorm64.exe"
        | "clion64.exe"
        | "goland64.exe"
        | "studio64.exe"
        | "sublime_text.exe"
        | "windowsterminal.exe"
        | "wt.exe"
        | "powershell.exe"
        | "pwsh.exe"
        | "cmd.exe" => Cow::Borrowed("app:vscode"),
        "sumatrapdf.exe" | "acrord32.exe" | "acrobat.exe" | "foxitpdfreader.exe"
        | "foxitreader.exe" | "pdfxedit.exe" => Cow::Borrowed("app:pdf"),
        "student-tracker.exe" | "student tracker.exe" => Cow::Borrowed("app:student-tracker"),
        _ => Cow::Borrowed(subject),
    }
}

pub fn host_match(host: &str, domain: &str, subdomains: bool) -> bool {
    if host.is_empty() {
        return false;
    }
    if host == domain {
        return true;
    }
    if subdomains && host.len() > domain.len() + 1 {
        let suffix_start = host.len() - domain.len();
        return host.as_bytes()[suffix_start - 1] == b'.' && &host[suffix_start..] == domain;
    }
    false
}

pub fn sanitize_browser(
    url_str: &str,
    private: bool,
    approved_context: Option<&str>,
    config: &RuleConfig,
) -> SanitizedBrowser {
    if private {
        return SanitizedBrowser {
            coverage: Coverage::Redacted,
            reason: Some("privacy".to_string()),
            domain: None,
            route_key: None,
            rule_version: None,
        };
    }
    if url_str.len() > 8_192 {
        return SanitizedBrowser {
            coverage: Coverage::Unknown,
            reason: Some("invalid_url".to_string()),
            domain: None,
            route_key: None,
            rule_version: None,
        };
    }
    let parsed = match Url::parse(url_str) {
        Ok(u) => u,
        Err(_) => {
            return SanitizedBrowser {
                coverage: Coverage::Unknown,
                reason: Some("invalid_url".to_string()),
                domain: None,
                route_key: None,
                rule_version: None,
            };
        }
    };

    let scheme = parsed.scheme();
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return SanitizedBrowser {
            coverage: Coverage::Unknown,
            reason: Some("unsupported_scheme".to_string()),
            domain: None,
            route_key: None,
            rule_version: None,
        };
    }

    let Some(raw_host) = parsed.host_str() else {
        return SanitizedBrowser {
            coverage: Coverage::Unknown,
            reason: Some("unsupported_scheme".to_string()),
            domain: None,
            route_key: None,
            rule_version: None,
        };
    };

    let host = raw_host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-'))
    {
        return SanitizedBrowser {
            coverage: Coverage::Unknown,
            reason: Some("invalid_host".to_string()),
            domain: None,
            route_key: None,
            rule_version: None,
        };
    }

    if config
        .approved_resources
        .excluded_domains
        .iter()
        .any(|d| host_match(&host, d, true))
    {
        return SanitizedBrowser {
            coverage: Coverage::Redacted,
            reason: Some("privacy".to_string()),
            domain: None,
            route_key: None,
            rule_version: None,
        };
    }

    let mut route_key: Option<String> = None;
    let path = parsed.path();
    if host_match(&host, "youtube.com", true) {
        if path.starts_with("/shorts/") {
            route_key = Some("youtube.shorts".to_string());
        } else if path == "/watch" {
            let vid = parsed
                .query_pairs()
                .find(|(k, _)| k == "v")
                .map(|(_, v)| v.into_owned())
                .unwrap_or_default();
            route_key = Some(
                config
                    .approved_resources
                    .youtube_videos
                    .get(&vid)
                    .cloned()
                    .unwrap_or_else(|| "youtube.watch".to_string()),
            );
        }
    } else if host_match(&host, "github.com", false) {
        let parts: Vec<&str> = path
            .trim_matches('/')
            .split('/')
            .filter(|s| !s.is_empty())
            .collect();
        if parts.len() >= 2 {
            let repo = format!("{}/{}", parts[0], parts[1]).to_ascii_lowercase();
            route_key = config.approved_resources.github_repos.get(&repo).cloned();
        }
    } else if host_match(&host, "chatgpt.com", false)
        && let Some(ctx) = approved_context
        && config
            .approved_resources
            .chatgpt_contexts
            .iter()
            .any(|c| c == ctx)
    {
        route_key = Some(ctx.to_string());
    }

    SanitizedBrowser {
        coverage: Coverage::Observed,
        reason: None,
        domain: Some(host),
        route_key,
        rule_version: Some(config.version),
    }
}

pub fn match_rule(
    app: Option<&str>,
    domain: Option<&str>,
    route: Option<&str>,
    rule_version: Option<u64>,
    config: &RuleConfig,
) -> (String, Option<String>, String, Vec<String>) {
    let effective_route = if rule_version == Some(config.version) {
        route
    } else {
        None
    };

    let mut matches: Vec<&Rule> = Vec::new();
    for r in &config.rules {
        if let Some(ref rule_app) = r.app
            && app != Some(rule_app.as_str())
        {
            continue;
        }
        if let Some(ref rule_dom) = r.domain {
            let Some(dom) = domain else {
                continue;
            };
            if !host_match(dom, rule_dom, r.subdomains) {
                continue;
            }
        }
        if let Some(ref rule_route) = r.route
            && effective_route != Some(rule_route.as_str())
        {
            continue;
        }
        matches.push(r);
    }

    if matches.is_empty() {
        return (
            "unknown".to_string(),
            None,
            "unknown".to_string(),
            vec!["no_rule".to_string()],
        );
    }

    let rank = |r: &&Rule| -> (i64, u8, u8) {
        let spec =
            u8::from(r.app.is_some()) + u8::from(r.domain.is_some()) + u8::from(r.route.is_some());
        let exact_dom = u8::from(r.domain.is_some() && !r.subdomains);
        (r.priority, spec, exact_dom)
    };

    let best_rank = matches.iter().map(rank).max().unwrap();
    let mut tied: Vec<&Rule> = matches
        .into_iter()
        .filter(|r| rank(r) == best_rank)
        .collect();

    let distinct_outcomes: BTreeSet<(&str, Option<&str>)> = tied
        .iter()
        .map(|r| (r.category.as_str(), r.project.as_deref()))
        .collect();
    if distinct_outcomes.len() > 1 {
        return (
            "unknown".to_string(),
            None,
            "unknown".to_string(),
            vec!["conflicting_rules".to_string()],
        );
    }

    tied.sort_by(|a, b| a.id.cmp(&b.id));
    let winner = tied[0];
    (
        winner.category.clone(),
        winner.project.clone(),
        winner.confidence.clone(),
        vec![format!("rule:{}", winner.id)],
    )
}

fn unknown_decision(
    reason: &str,
    engagement: &str,
    category: &str,
    device: Option<&str>,
) -> Decision {
    Decision {
        category: category.to_string(),
        project: None,
        confidence: "unknown".to_string(),
        engagement: engagement.to_string(),
        alignment: "not_evaluated".to_string(),
        reasons: vec![reason.to_string()],
        devices: device.map(|d| vec![d.to_string()]).unwrap_or_default(),
        rule_version: 1,
    }
}

fn availability(rows: &[&SourceSpan]) -> &'static str {
    let power: Vec<&SourceSpan> = rows
        .iter()
        .copied()
        .filter(|r| r.kind == StreamKind::Power)
        .collect();
    let desk: Vec<&SourceSpan> = rows
        .iter()
        .copied()
        .filter(|r| r.kind == StreamKind::DesktopSession)
        .collect();

    for r in power.iter().chain(desk.iter()) {
        if r.coverage == Coverage::Redacted {
            return "private";
        }
        if r.coverage == Coverage::Observed
            && matches!(
                r.state.as_deref(),
                Some("suspended" | "locked" | "disconnected")
            )
        {
            return "unavailable";
        }
    }

    if power.len() != 1 || desk.len() != 1 {
        return "unknown";
    }
    if power[0].coverage != Coverage::Observed || desk[0].coverage != Coverage::Observed {
        return "unknown";
    }

    let power_ok = matches!(power[0].state.as_deref(), Some("awake" | "ac" | "battery"));
    let desk_ok = desk[0].state.as_deref() == Some("unlocked");
    if power_ok && desk_ok {
        "available"
    } else {
        "unknown"
    }
}

fn input_engagement(rows: &[&SourceSpan], threshold_ms: i64) -> &'static str {
    let p: Vec<&SourceSpan> = rows
        .iter()
        .copied()
        .filter(|r| r.kind == StreamKind::Presence)
        .collect();
    if p.len() != 1 || !matches!(p[0].coverage, Coverage::Observed | Coverage::Estimated) {
        return "unknown";
    }
    let span = p[0];
    match span.state.as_deref() {
        Some("input_seen" | "active") => "interactive_evidence",
        Some("no_input" | "idle") => {
            if span.end - span.start >= threshold_ms {
                "idle_unverified"
            } else if span
                .payload
                .get("input_anchor_known")
                .and_then(|v| v.as_bool())
                == Some(true)
            {
                "recent_input"
            } else {
                "unknown"
            }
        }
        _ => "unknown",
    }
}

fn is_gap(c: Coverage) -> bool {
    matches!(
        c,
        Coverage::Unknown | Coverage::Redacted | Coverage::Unavailable
    )
}

fn conf_rank(c: &str) -> u8 {
    match c {
        "high" => 3,
        "medium" => 2,
        "low" => 1,
        _ => 0,
    }
}

pub fn classify_device(
    rows: &[&SourceSpan],
    device: &str,
    threshold_ms: i64,
    config: &RuleConfig,
) -> Decision {
    match availability(rows) {
        "unavailable" => {
            return unknown_decision(
                "locked_sleep_disconnected",
                "unavailable",
                "unavailable",
                Some(device),
            );
        }
        "private" => return unknown_decision("privacy", "private", "private", Some(device)),
        "available" => {}
        _ => return unknown_decision("availability_unknown", "unknown", "unknown", Some(device)),
    }

    let primary: Vec<&SourceSpan> = rows
        .iter()
        .copied()
        .filter(|r| matches!(r.kind, StreamKind::Foreground | StreamKind::AndroidApp))
        .collect();
    if primary.len() != 1 {
        return unknown_decision(
            "missing_or_conflicting_foreground",
            "unknown",
            "unknown",
            Some(device),
        );
    }

    let fg = primary[0];
    if fg.coverage == Coverage::Redacted {
        return unknown_decision("privacy", "private", "private", Some(device));
    }
    if is_gap(fg.coverage) {
        return unknown_decision("foreground_gap", "unknown", "unknown", Some(device));
    }

    let raw_app = fg.subject.as_deref().unwrap_or("");
    let app = normalize_app_subject(raw_app);
    let mut engagement = input_engagement(rows, threshold_ms).to_string();
    let (mut category, mut project, mut confidence, mut reasons) =
        match_rule(Some(app.as_ref()), None, None, None, config);

    let mut matched_tab: Option<&SourceSpan> = None;
    let is_browser = BROWSER_APPS.contains(&app.as_ref());
    if is_browser {
        let browser_rows: Vec<&SourceSpan> = rows
            .iter()
            .copied()
            .filter(|r| r.kind == StreamKind::Browser)
            .collect();
        if browser_rows.iter().any(|r| {
            r.coverage == Coverage::Redacted
                && (r.stream == app.as_ref()
                    || r.payload.get("browser_app").and_then(|v| v.as_str()) == Some(app.as_ref()))
        }) {
            return unknown_decision("browser_privacy", "private", "private", Some(device));
        }

        let candidates: Vec<&SourceSpan> = browser_rows
            .iter()
            .copied()
            .filter(|r| r.payload.get("browser_app").and_then(|v| v.as_str()) == Some(app.as_ref()))
            .collect();
        let matched: Vec<&SourceSpan> = candidates
            .into_iter()
            .filter(|r| {
                !is_gap(r.coverage)
                    && r.state.as_deref() == Some("focused_tab")
                    && r.payload.get("window_focused").and_then(|v| v.as_bool()) == Some(true)
                    && r.payload.get("match_status").and_then(|v| v.as_str()) == Some("matched")
            })
            .collect();

        if matched.len() != 1 {
            return Decision {
                category: "digital.browser".to_string(),
                project: None,
                confidence: "low".to_string(),
                engagement,
                alignment: "not_evaluated".to_string(),
                reasons: vec![
                    if matched.len() > 1 {
                        "browser_context_ambiguous"
                    } else {
                        "browser_context_missing"
                    }
                    .to_string(),
                ],
                devices: vec![device.to_string()],
                rule_version: config.version,
            };
        }

        let tab = matched[0];
        matched_tab = Some(tab);
        let t = &tab.payload;
        let dom = t.get("domain").and_then(|v| v.as_str());
        let route = t.get("route_key").and_then(|v| v.as_str());
        let rver = t.get("rule_version").and_then(|v| v.as_u64());
        let (c, p, conf, rsn) = match_rule(Some(app.as_ref()), dom, route, rver, config);
        category = c;
        project = p;
        confidence = conf;
        reasons = rsn;
        if category == "unknown" {
            category = "digital.browser".to_string();
            confidence = "low".to_string();
        }
        reasons.push("browser_foreground_overlap".to_string());

        let media_playing = t.get("media_playing").and_then(|v| v.as_bool()) == Some(true);
        let progress_observed = t.get("progress_observed").and_then(|v| v.as_bool()) == Some(true);
        let page_visible = t.get("page_visible").and_then(|v| v.as_bool()) == Some(true);
        if media_playing
            && progress_observed
            && page_visible
            && !matches!(engagement.as_str(), "interactive_evidence" | "recent_input")
        {
            engagement = "passive_supported".to_string();
            reasons.push("visible_media_progress".to_string());
        }
    }

    let mut lectures: Vec<&SourceSpan> = rows
        .iter()
        .copied()
        .filter(|r| {
            r.kind == StreamKind::LecturePlayback
                && r.coverage == Coverage::Observed
                && r.payload.get("surface_app").and_then(|v| v.as_str()) == Some(app.as_ref())
                && r.payload
                    .get("authenticated_integration")
                    .and_then(|v| v.as_bool())
                    == Some(true)
        })
        .collect();
    if is_browser {
        let res_key = matched_tab
            .and_then(|t| t.payload.get("resource_key"))
            .and_then(|v| v.as_str());
        lectures.retain(|l| res_key.is_some() && res_key == l.subject.as_deref());
    }

    if lectures.len() == 1 {
        let l = lectures[0];
        match l.state.as_deref() {
            Some("playing") => {
                category = "study.lecture".to_string();
                project = l
                    .payload
                    .get("course")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                confidence = "high".to_string();
                reasons = vec![
                    "lecture_integration".to_string(),
                    "foreground_surface_matched".to_string(),
                ];
                let progress_obs =
                    l.payload.get("progress_observed").and_then(|v| v.as_bool()) == Some(true);
                let visible = l.payload.get("visible").and_then(|v| v.as_bool()) == Some(true);
                if progress_obs
                    && visible
                    && !matches!(engagement.as_str(), "interactive_evidence" | "recent_input")
                {
                    engagement = "passive_supported".to_string();
                    reasons.push("visible_lecture_progress".to_string());
                }
            }
            Some("paused" | "buffering") => {
                reasons.push("lecture_not_playing".to_string());
            }
            _ => {}
        }
    }

    if fg.coverage == Coverage::Estimated
        || (is_browser && matched_tab.is_some_and(|t| t.coverage == Coverage::Estimated))
    {
        if confidence == "high" {
            confidence = "medium".to_string();
        } else if confidence == "medium" {
            confidence = "low".to_string();
        }
        reasons.push("estimated_source_coverage".to_string());
    }

    Decision {
        category,
        project,
        confidence,
        engagement,
        alignment: "not_evaluated".to_string(),
        reasons,
        devices: vec![device.to_string()],
        rule_version: config.version,
    }
}

pub fn override_device(mut d: Decision, overrides: &[&ContextOverride], device: &str) -> Decision {
    if matches!(d.category.as_str(), "private" | "unavailable")
        || matches!(d.engagement.as_str(), "private" | "unavailable")
    {
        return d;
    }
    let best = overrides
        .iter()
        .copied()
        .filter(|o| o.device.as_deref() == Some(device))
        .max_by_key(|o| o.revision);
    if let Some(o) = best {
        d.category = o.category.clone();
        d.project = o.project.clone();
        d.confidence = "high".to_string();
        d.reasons.push("user_label_override".to_string());
    }
    d
}

pub fn person_decision(
    ds: &[Decision],
    overrides: &[&ContextOverride],
    config: &RuleConfig,
) -> Decision {
    let quality: Vec<&Decision> = ds
        .iter()
        .filter(|d| QUALIFIED_ENGAGEMENT.contains(&d.engagement.as_str()))
        .collect();
    if quality.is_empty() {
        if ds.iter().any(|d| d.category == "private") {
            return unknown_decision("private_or_unattributed", "private", "private", None);
        }
        if ds.iter().any(|d| d.engagement == "unavailable") {
            return unknown_decision(
                "device_unavailable_no_qualified_engagement",
                "unknown",
                "unknown",
                None,
            );
        }
        return unknown_decision("no_qualified_engagement", "unknown", "unknown", None);
    }

    let interactive: Vec<&Decision> = quality
        .iter()
        .copied()
        .filter(|d| d.engagement == "interactive_evidence")
        .collect();
    let has_interactive = !interactive.is_empty();
    let pool = if has_interactive {
        &interactive
    } else {
        &quality
    };

    let all_devices: BTreeSet<String> = quality
        .iter()
        .flat_map(|d| d.devices.iter().cloned())
        .collect();
    let devices_vec: Vec<String> = all_devices.into_iter().collect();

    let distinct: BTreeSet<(&str, Option<&str>)> = pool
        .iter()
        .map(|d| (d.category.as_str(), d.project.as_deref()))
        .collect();

    let mut out = if distinct.len() > 1 {
        Decision {
            category: "mixed".to_string(),
            project: None,
            confidence: "unknown".to_string(),
            engagement: if has_interactive {
                "interactive_evidence"
            } else {
                "passive_supported"
            }
            .to_string(),
            alignment: "not_evaluated".to_string(),
            reasons: vec!["simultaneous_conflicting_activities".to_string()],
            devices: devices_vec,
            rule_version: config.version,
        }
    } else {
        let best = pool
            .iter()
            .copied()
            .max_by_key(|d| {
                (
                    conf_rank(&d.confidence),
                    d.engagement == "interactive_evidence",
                )
            })
            .unwrap();
        let mut rsn = best.reasons.clone();
        if quality.len() > 1 {
            rsn.push("parallel_activity".to_string());
        }
        Decision {
            category: best.category.clone(),
            project: best.project.clone(),
            confidence: best.confidence.clone(),
            engagement: best.engagement.clone(),
            alignment: best.alignment.clone(),
            reasons: rsn,
            devices: devices_vec,
            rule_version: best.rule_version,
        }
    };

    if let Some(o) = overrides
        .iter()
        .copied()
        .filter(|o| o.device.is_none())
        .max_by_key(|o| o.revision)
    {
        out.category = o.category.clone();
        out.project = o.project.clone();
        out.confidence = "high".to_string();
        out.reasons.push("user_person_label_override".to_string());
    }
    out
}

fn cat_match(cat: &str, root: &str) -> bool {
    cat == root
        || (cat.len() > root.len() && cat.starts_with(root) && cat.as_bytes()[root.len()] == b'.')
}

pub fn align(mut d: Decision, plan: Option<&ContextPlan>) -> Decision {
    let Some(plan) = plan else {
        d.alignment = "not_evaluated".to_string();
        return d;
    };
    if !QUALIFIED_ENGAGEMENT.contains(&d.engagement.as_str()) {
        d.alignment = "not_attributed".to_string();
        return d;
    }
    if d.category == "mixed" {
        d.alignment = "conflict".to_string();
        return d;
    }
    if plan.mode == "break" {
        d.alignment = "break".to_string();
        return d;
    }
    if matches!(d.confidence.as_str(), "low" | "unknown") || d.category == "unknown" {
        d.alignment = "unknown".to_string();
        return d;
    }
    if let Some(ref proj) = d.project
        && plan.allowed_projects.iter().any(|p| p == proj)
    {
        d.alignment = "aligned".to_string();
        return d;
    }
    if plan
        .blocked_categories
        .iter()
        .any(|x| cat_match(&d.category, x))
    {
        d.alignment = "off_plan_pending".to_string();
        return d;
    }
    if plan
        .allowed_categories
        .iter()
        .any(|x| cat_match(&d.category, x))
    {
        d.alignment = "aligned".to_string();
        return d;
    }
    if matches!(
        d.category.as_str(),
        "digital.ai_assistant" | "digital.document" | "media.video" | "digital.browser"
    ) {
        d.alignment = "unknown".to_string();
        return d;
    }
    d.alignment = "unplanned".to_string();
    d
}

pub fn fuse(
    rows: &[SourceSpan],
    start: i64,
    end: i64,
    plan: Option<&ContextPlan>,
    overrides: &[ContextOverride],
    threshold_ms: i64,
    config: &RuleConfig,
) -> Result<Vec<FusedCell>, &'static str> {
    if end <= start {
        return Err("invalid fuse window");
    }

    let mut hard_boundaries: BTreeSet<i64> = BTreeSet::new();
    let mut by_stream: HashMap<(&str, StreamKind, &str), Vec<&SourceSpan>> = HashMap::new();
    for r in rows {
        if r.end <= r.start {
            return Err("invalid source interval");
        }
        by_stream
            .entry((&r.device, r.kind, &r.stream))
            .or_default()
            .push(r);
    }
    for mut stream_rows in by_stream.into_values() {
        stream_rows.sort_by_key(|x| (x.start, x.end));
        for pair in stream_rows.windows(2) {
            if pair[0].generation != pair[1].generation {
                hard_boundaries.insert(pair[1].start);
            }
        }
    }

    let mut points: BTreeSet<i64> = BTreeSet::from([start, end]);
    let mut additions: HashMap<i64, Vec<usize>> = HashMap::new();
    let mut removals: HashMap<i64, Vec<usize>> = HashMap::new();
    let mut devices: BTreeSet<&str> = BTreeSet::new();

    for (idx, r) in rows.iter().enumerate() {
        if r.end <= start || r.start >= end {
            continue;
        }
        let a = start.max(r.start);
        let b = end.min(r.end);
        points.insert(a);
        points.insert(b);
        additions.entry(a).or_default().push(idx);
        removals.entry(b).or_default().push(idx);
        devices.insert(&r.device);
    }

    for o in overrides {
        if o.end > start && o.start < end {
            points.insert(start.max(o.start));
            points.insert(end.min(o.end));
        }
    }

    let mut active: BTreeSet<usize> = BTreeSet::new();
    let mut cells: Vec<FusedCell> = Vec::new();
    let timeline: Vec<i64> = points.into_iter().collect();

    for pair in timeline.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if let Some(rems) = removals.get(&a) {
            for idx in rems {
                active.remove(idx);
            }
        }
        if let Some(adds) = additions.get(&a) {
            for idx in adds {
                active.insert(*idx);
            }
        }

        let mut by_device: HashMap<&str, Vec<&SourceSpan>> = HashMap::new();
        for idx in &active {
            let r = &rows[*idx];
            by_device.entry(&r.device).or_default().push(r);
        }

        let active_ovs: Vec<&ContextOverride> = overrides
            .iter()
            .filter(|o| o.start <= a && o.end >= b)
            .collect();

        let mut per_device: BTreeMap<String, Decision> = BTreeMap::new();
        let mut dev_decisions: Vec<Decision> = Vec::with_capacity(devices.len());
        for dev in &devices {
            let dev_rows = by_device.get(dev).map(Vec::as_slice).unwrap_or(&[]);
            let d = override_device(
                classify_device(dev_rows, dev, threshold_ms, config),
                &active_ovs,
                dev,
            );
            per_device.insert((*dev).to_string(), d.clone());
            dev_decisions.push(d);
        }

        let person = align(person_decision(&dev_decisions, &active_ovs, config), plan);
        cells.push(FusedCell {
            start: a,
            end: b,
            person,
            per_device,
            hard_boundary: hard_boundaries.contains(&a),
        });
    }

    let mut i = 0usize;
    while i < cells.len() {
        if cells[i].person.alignment != "off_plan_pending" {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        let key_cat = cells[i].person.category.clone();
        let key_proj = cells[i].person.project.clone();
        while j < cells.len()
            && !hard_boundaries.contains(&cells[j].start)
            && cells[j].person.alignment == "off_plan_pending"
            && cells[j].person.category == key_cat
            && cells[j].person.project == key_proj
        {
            j += 1;
        }
        let tag = if cells[j - 1].end - cells[i].start >= 30_000 {
            "off_plan_candidate"
        } else {
            "unplanned"
        };
        for cell in &mut cells[i..j] {
            cell.person.alignment = tag.to_string();
        }
        i = j;
    }

    let mut out: Vec<FusedCell> = Vec::with_capacity(cells.len());
    for cell in cells {
        if let Some(last) = out.last_mut()
            && !hard_boundaries.contains(&cell.start)
            && last.end == cell.start
            && last.person == cell.person
            && last.per_device == cell.per_device
        {
            last.end = cell.end;
        } else {
            out.push(cell);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::normalize_app_subject;

    #[test]
    fn normalize_app_subject_maps_windows_dev_and_pdf_apps() {
        assert_eq!(normalize_app_subject("antigravity.exe"), "app:vscode");
        assert_eq!(normalize_app_subject("Antigravity.exe"), "app:vscode");
        assert_eq!(normalize_app_subject("antigravity ide.exe"), "app:vscode");
        assert_eq!(normalize_app_subject("code.exe"), "app:vscode");
        assert_eq!(normalize_app_subject("cursor.exe"), "app:vscode");
        assert_eq!(normalize_app_subject("powershell.exe"), "app:vscode");
        assert_eq!(normalize_app_subject("wt.exe"), "app:vscode");
        assert_eq!(normalize_app_subject("acrobat.exe"), "app:pdf");
        assert_eq!(normalize_app_subject("explorer.exe"), "explorer.exe");
    }
}
