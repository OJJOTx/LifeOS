use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use clap::{Parser, Subcommand, ValueEnum};
use lifeos_contracts::{
    DailyPlanSpec, IpcRole, PlanOutcomeSpec, Request, Response, StreamKind, TaskStatus,
    WallpaperTheme,
};
use lifeos_ipc::{IpcError, call_pipe, default_data_dir, save_protected_token, scoped_token_path};
use lifeos_windows::current_user_sid_string;
use uuid::Uuid;

const TASK_NAME: &str = "LifeOS-Agent";
const RUN_KEY_PATH: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE_NAME: &str = "LifeOS";

#[derive(Parser)]
#[command(
    name = "lifeos",
    about = "LifeOS V1 control, planning, and timeline CLI"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Show running agent status and per-stream states
    Status,
    /// Show SQLite health and stream generation diagnostics
    Health {
        #[arg(long)]
        integrity: bool,
    },
    /// Query timeline intervals in local time
    Timeline {
        #[arg(long, value_name = "YYYY-MM-DD")]
        date: Option<String>,
        #[arg(long, value_name = "ISO_LOCAL")]
        from: Option<String>,
        #[arg(long, value_name = "ISO_LOCAL")]
        to: Option<String>,
        #[arg(long, value_enum)]
        stream: Option<CliStream>,
        #[arg(long, default_value_t = 200)]
        limit: u32,
    },
    /// Pause foreground and presence capture
    Pause {
        #[arg(long)]
        minutes: Option<u32>,
    },
    /// Resume capture
    Resume,
    /// Gracefully stop the background agent
    Stop,
    /// Start the background agent detached
    Start,
    /// Create a verified online SQLite backup
    Backup { path: PathBuf },
    /// Export intervals and markers as JSONL
    Export {
        #[arg(long, value_name = "ISO_LOCAL")]
        from: String,
        #[arg(long, value_name = "ISO_LOCAL")]
        to: String,
        path: PathBuf,
    },
    /// Manage opt-in at-login autostart
    Autostart {
        #[command(subcommand)]
        action: AutostartAction,
    },
    /// View evidence-aware daily snapshot
    Snapshot {
        #[arg(long, value_name = "YYYY-MM-DD")]
        date: Option<String>,
        #[arg(long)]
        show_score: bool,
    },
    /// Manage explicit daily plans
    Plan {
        #[command(subcommand)]
        action: PlanAction,
    },
    /// Inspect classification rules
    Rules {
        #[command(subcommand)]
        action: RulesAction,
    },
    /// Add a versioned category override
    Override {
        #[command(subcommand)]
        action: OverrideAction,
    },
    /// Add a self-reported offline manual activity record
    Manual {
        #[command(subcommand)]
        action: ManualAction,
    },
    /// Preview or manage opt-in smart desktop wallpaper
    Wallpaper {
        #[command(subcommand)]
        action: WallpaperAction,
    },
    /// Install opt-in Chromium Native Messaging host manifest
    NativeHost {
        #[command(subcommand)]
        action: NativeHostAction,
    },
    /// Manage opt-in private-LAN mTLS Android sync server
    Sync {
        #[command(subcommand)]
        action: SyncAction,
    },
    /// Manage one-use QR pairing invitations
    Pair {
        #[command(subcommand)]
        action: PairAction,
    },
    /// Inspect and consent to local automation rules & outbox
    Automation {
        #[command(subcommand)]
        action: AutomationAction,
    },
    /// Manage explicit focus sessions and phone lease safety gate
    Focus {
        #[command(subcommand)]
        action: FocusAction,
    },
    /// Manage scoped IPC app enrollments (browser, Student Tracker, dashboard)
    IpcActor {
        #[command(subcommand)]
        action: IpcActorAction,
    },
    /// Delete activity detail in a time range with a resurrection fence
    DeleteRange {
        #[arg(long, value_name = "ISO_LOCAL")]
        from: String,
        #[arg(long, value_name = "ISO_LOCAL")]
        to: String,
        #[arg(long, value_enum)]
        stream: Option<CliStream>,
        #[arg(long, default_value = "owner_request")]
        reason: String,
    },
    /// Configure detail retention policy (days)
    Retention {
        #[command(subcommand)]
        action: RetentionAction,
    },
    /// Manage LifeOS-native tasks (single source of truth)
    Task {
        #[command(subcommand)]
        action: TaskAction,
    },
    /// Inspect verified lecture progress records
    LectureProgress {
        #[arg(long)]
        lecture_id: Option<String>,
    },
    /// Inspect external producer health and cursors
    ExternalSources,
    /// Remove OS autostart and browser native-host registrations (preserves database)
    UninstallRegistration,
}

#[derive(Clone, Copy, ValueEnum)]
enum CliIpcRole {
    BrowserWriter,
    StudentTrackerWriter,
    DashboardReadonly,
}

impl From<CliIpcRole> for IpcRole {
    fn from(v: CliIpcRole) -> Self {
        match v {
            CliIpcRole::BrowserWriter => Self::BrowserWriter,
            CliIpcRole::StudentTrackerWriter => Self::StudentTrackerWriter,
            CliIpcRole::DashboardReadonly => Self::DashboardReadonly,
        }
    }
}

#[derive(Subcommand)]
enum IpcActorAction {
    Enroll {
        #[arg(long, value_enum)]
        role: CliIpcRole,
        #[arg(long)]
        label: String,
        /// Optional DPAPI token filename (e.g. 'browser' or 'student_tracker') saved under %LOCALAPPDATA%\LifeOS\auth\
        #[arg(long)]
        save_scoped: Option<String>,
    },
    List,
    Revoke {
        actor_id: String,
    },
}

#[derive(Subcommand)]
enum RetentionAction {
    Show,
    Set {
        #[arg(long)]
        days: Option<u32>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum CliTaskStatus {
    Todo,
    InProgress,
    Done,
    Archived,
}

impl From<CliTaskStatus> for TaskStatus {
    fn from(v: CliTaskStatus) -> Self {
        match v {
            CliTaskStatus::Todo => Self::Todo,
            CliTaskStatus::InProgress => Self::InProgress,
            CliTaskStatus::Done => Self::Done,
            CliTaskStatus::Archived => Self::Archived,
        }
    }
}

#[derive(Subcommand)]
enum TaskAction {
    Create {
        #[arg(long)]
        title: String,
        #[arg(long)]
        date: Option<String>,
        #[arg(long)]
        alias: Option<String>,
        #[arg(long)]
        approve_alias: bool,
        #[arg(long)]
        subject: Option<String>,
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        lecture_ref: Option<String>,
        #[arg(long)]
        media_ref: Option<String>,
    },
    List {
        #[arg(long)]
        date: Option<String>,
        #[arg(long, value_enum)]
        status: Option<CliTaskStatus>,
        #[arg(long)]
        lecture_ref: Option<String>,
    },
    SetStatus {
        task_id: String,
        #[arg(long)]
        expected_revision: u64,
        #[arg(long, value_enum)]
        status: CliTaskStatus,
        #[arg(long)]
        note: Option<String>,
    },
    Journal {
        task_id: String,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum CliStream {
    Foreground,
    Presence,
    Session,
    Power,
    Browser,
    Lecture,
}

impl From<CliStream> for StreamKind {
    fn from(value: CliStream) -> Self {
        match value {
            CliStream::Foreground => Self::Foreground,
            CliStream::Presence => Self::Presence,
            CliStream::Session => Self::DesktopSession,
            CliStream::Power => Self::Power,
            CliStream::Browser => Self::Browser,
            CliStream::Lecture => Self::LecturePlayback,
        }
    }
}

#[derive(Subcommand)]
enum AutostartAction {
    Enable,
    Disable,
    Status,
}

#[derive(Subcommand)]
enum PlanAction {
    Set {
        #[arg(long, value_name = "YYYY-MM-DD")]
        date: Option<String>,
        #[arg(long, default_value = "Africa/Cairo")]
        timezone: String,
        #[arg(long, default_value_t = 0)]
        target_minutes: i64,
        #[arg(long = "window", value_name = "HH:MM-HH:MM")]
        windows: Vec<String>,
        #[arg(long = "break", value_name = "HH:MM-HH:MM")]
        breaks: Vec<String>,
        #[arg(long)]
        rest: bool,
        #[arg(long = "allow-category")]
        allowed_categories: Vec<String>,
        #[arg(long = "allow-project")]
        allowed_projects: Vec<String>,
        #[arg(long = "block-category")]
        blocked_categories: Vec<String>,
        #[arg(long = "task", value_name = "ID:WEIGHT[:ALIAS]")]
        tasks: Vec<String>,
        #[arg(long)]
        expected_revision: Option<u64>,
    },
    Show {
        #[arg(long, value_name = "YYYY-MM-DD")]
        date: Option<String>,
    },
    Finalize {
        #[arg(long, value_name = "YYYY-MM-DD")]
        date: Option<String>,
        #[arg(long)]
        expected_revision: u64,
    },
    Revisions {
        #[arg(long, value_name = "YYYY-MM-DD")]
        date: Option<String>,
    },
}

#[derive(Subcommand)]
enum RulesAction {
    Show,
}

#[derive(Subcommand)]
enum OverrideAction {
    Add {
        #[arg(long, value_name = "ISO_LOCAL")]
        from: String,
        #[arg(long, value_name = "ISO_LOCAL")]
        to: String,
        #[arg(long)]
        category: String,
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        device_only: bool,
        #[arg(long)]
        note: Option<String>,
    },
}

#[derive(Subcommand)]
enum ManualAction {
    Add {
        #[arg(long, value_name = "ISO_LOCAL")]
        from: String,
        #[arg(long, value_name = "ISO_LOCAL")]
        to: String,
        #[arg(long)]
        category: String,
        #[arg(long)]
        project: Option<String>,
        #[arg(long, default_value = "aligned")]
        alignment: String,
        #[arg(long)]
        note: Option<String>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum CliTheme {
    Midnight,
    Paper,
}

impl From<CliTheme> for WallpaperTheme {
    fn from(value: CliTheme) -> Self {
        match value {
            CliTheme::Midnight => Self::Midnight,
            CliTheme::Paper => Self::Paper,
        }
    }
}

#[derive(Subcommand)]
enum WallpaperAction {
    Status,
    Monitors,
    Preview {
        path: PathBuf,
        #[arg(long, value_enum, default_value_t = CliTheme::Midnight)]
        theme: CliTheme,
        #[arg(long)]
        allow_aliases: bool,
        #[arg(long)]
        show_score: bool,
        #[arg(long, value_name = "YYYY-MM-DD")]
        date: Option<String>,
    },
    Enable {
        #[arg(long, value_enum, default_value_t = CliTheme::Midnight)]
        theme: CliTheme,
        #[arg(long)]
        allow_aliases: bool,
        #[arg(long)]
        show_score: bool,
        #[arg(long)]
        monitor: Option<String>,
    },
    Disable,
    Privacy {
        #[arg(value_enum)]
        mode: PrivacyMode,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum PrivacyMode {
    On,
    Off,
}

#[derive(Clone, Copy, ValueEnum)]
enum BrowserChoice {
    Chrome,
    Edge,
}

#[derive(Subcommand)]
enum NativeHostAction {
    InstallManifest {
        #[arg(long, value_enum)]
        browser: BrowserChoice,
        #[arg(long)]
        extension_id: String,
    },
}

#[derive(Subcommand)]
enum SyncAction {
    Status,
    Enable {
        #[arg(long, value_name = "IP:PORT")]
        bind: String,
    },
    Disable,
    Devices,
    Revoke {
        peer_id: Uuid,
        #[arg(long)]
        purge: bool,
    },
}

#[derive(Subcommand)]
enum PairAction {
    Create,
    List,
    Approve {
        invite_id: String,
        #[arg(long)]
        fingerprint: String,
        #[arg(long = "scope")]
        scopes: Vec<String>,
    },
    Cancel {
        invite_id: String,
    },
}

#[derive(Subcommand)]
enum AutomationAction {
    Status,
    Consent,
    Revoke,
    Outbox,
    DryRun {
        #[arg(long)]
        event_type: String,
        #[arg(long)]
        session_id: Option<String>,
        #[arg(long)]
        confidence: Option<String>,
        #[arg(long)]
        sustained_seconds: Option<i64>,
        #[arg(long)]
        quiet: bool,
        #[arg(long)]
        private: bool,
        #[arg(long)]
        conflict: bool,
    },
}

#[derive(Subcommand)]
enum FocusAction {
    Status,
    Start {
        session_id: String,
        #[arg(long, default_value_t = 25)]
        duration_min: i64,
        #[arg(long)]
        lecture_id: Option<String>,
    },
    Stop {
        session_id: String,
    },
    EnableRemoteControl {
        #[arg(long)]
        i_verified_device_safety: bool,
    },
    DisableRemoteControl,
}

fn main() {
    let cli = Cli::parse();
    let code = run(cli);
    std::process::exit(code);
}

fn run(cli: Cli) -> i32 {
    match cli.command {
        Commands::Start => cmd_start(),
        Commands::Autostart { action } => cmd_autostart(action),
        Commands::NativeHost { action } => cmd_native_host(action),
        Commands::UninstallRegistration => cmd_uninstall_registration(),
        other => {
            let sid = match current_user_sid_string() {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("error resolving user SID: {e}");
                    return 1;
                }
            };
            match other {
                Commands::Status => rpc(&sid, Request::Status, print_response),
                Commands::Health { integrity } => rpc(
                    &sid,
                    Request::Health {
                        integrity_check: integrity,
                    },
                    print_response,
                ),
                Commands::Timeline {
                    date,
                    from,
                    to,
                    stream,
                    limit,
                } => {
                    let (from_ms, to_ms) = match resolve_range(date, from, to) {
                        Ok(r) => r,
                        Err(msg) => {
                            eprintln!("error: {msg}");
                            return 1;
                        }
                    };
                    let kind = stream.map(Into::into);
                    rpc(
                        &sid,
                        Request::Timeline {
                            from_utc_ms: from_ms,
                            to_utc_ms: to_ms,
                            kind,
                            limit,
                            after_interval_id: None,
                        },
                        |resp| print_timeline(resp, kind.is_some()),
                    )
                }
                Commands::Pause { minutes } => {
                    rpc(&sid, Request::Pause { minutes }, print_response)
                }
                Commands::Resume => rpc(&sid, Request::Resume, print_response),
                Commands::Stop => rpc(&sid, Request::Stop, print_response),
                Commands::Backup { path } => {
                    let abs = make_absolute(&path);
                    rpc(
                        &sid,
                        Request::Backup {
                            path: abs.to_string_lossy().into_owned(),
                        },
                        print_response,
                    )
                }
                Commands::Export { from, to, path } => {
                    let (from_ms, to_ms) = match (parse_local_iso(&from), parse_local_iso(&to)) {
                        (Ok(a), Ok(b)) if b > a => (a, b),
                        (Ok(_), Ok(_)) => {
                            eprintln!("error: --to must be after --from");
                            return 1;
                        }
                        (Err(e), _) | (_, Err(e)) => {
                            eprintln!("error: {e}");
                            return 1;
                        }
                    };
                    let abs = make_absolute(&path);
                    rpc(
                        &sid,
                        Request::Export {
                            from_utc_ms: from_ms,
                            to_utc_ms: to_ms,
                            path: abs.to_string_lossy().into_owned(),
                        },
                        print_response,
                    )
                }
                Commands::Snapshot { date, show_score } => rpc(
                    &sid,
                    Request::Snapshot {
                        local_date: date,
                        include_score: show_score,
                    },
                    |resp| print_snapshot(resp, show_score),
                ),
                Commands::Plan { action } => match action {
                    PlanAction::Show { date } => {
                        let d = date.unwrap_or_else(today_date_str);
                        rpc(&sid, Request::PlanGet { local_date: d }, print_response)
                    }
                    PlanAction::Finalize {
                        date,
                        expected_revision,
                    } => {
                        let d = date.unwrap_or_else(today_date_str);
                        rpc(
                            &sid,
                            Request::PlanFinalize {
                                local_date: d,
                                expected_revision,
                            },
                            print_response,
                        )
                    }
                    PlanAction::Set {
                        date,
                        timezone,
                        target_minutes,
                        windows,
                        breaks,
                        rest,
                        allowed_categories,
                        allowed_projects,
                        blocked_categories,
                        tasks,
                        expected_revision,
                    } => {
                        let d = date.unwrap_or_else(today_date_str);
                        let parsed_windows = match parse_hhmm_ranges(&d, &windows) {
                            Ok(v) => v,
                            Err(e) => {
                                eprintln!("error: {e}");
                                return 1;
                            }
                        };
                        let parsed_breaks = match parse_hhmm_ranges(&d, &breaks) {
                            Ok(v) => v,
                            Err(e) => {
                                eprintln!("error: {e}");
                                return 1;
                            }
                        };
                        let parsed_outcomes = match parse_tasks(&tasks) {
                            Ok(v) => v,
                            Err(e) => {
                                eprintln!("error: {e}");
                                return 1;
                            }
                        };
                        let mut weights = BTreeMap::new();
                        if !rest {
                            if parsed_outcomes.is_empty() && parsed_windows.is_empty() {
                                weights.insert("outcomes".to_string(), 50.0);
                                weights.insert("attainment".to_string(), 30.0);
                                weights.insert("alignment".to_string(), 20.0);
                            } else if parsed_outcomes.is_empty() {
                                weights.insert("attainment".to_string(), 60.0);
                                weights.insert("alignment".to_string(), 40.0);
                            } else {
                                weights.insert("outcomes".to_string(), 50.0);
                                weights.insert("attainment".to_string(), 30.0);
                                weights.insert("alignment".to_string(), 20.0);
                            }
                        }
                        let spec = DailyPlanSpec {
                            plan_id: Uuid::new_v4(),
                            local_date: d.clone(),
                            timezone,
                            revision: expected_revision.unwrap_or(0) + 1,
                            windows: parsed_windows,
                            breaks: parsed_breaks,
                            target_ms: target_minutes * 60_000,
                            allowed_categories: if allowed_categories.is_empty() {
                                vec!["study".to_string(), "development".to_string()]
                            } else {
                                allowed_categories
                            },
                            allowed_projects,
                            blocked_categories,
                            include_confirmed_self_report: false,
                            rest_day: rest,
                            finalized: false,
                            outcomes: parsed_outcomes,
                            weights,
                            coverage_gate: 0.8,
                            policy_version: "1".to_string(),
                        };
                        rpc(
                            &sid,
                            Request::PlanSet {
                                local_date: d,
                                expected_revision,
                                plan: spec,
                            },
                            print_response,
                        )
                    }
                    PlanAction::Revisions { date } => {
                        let d = date.unwrap_or_else(today_date_str);
                        rpc(
                            &sid,
                            Request::PlanRevisions { local_date: d },
                            print_response,
                        )
                    }
                },
                Commands::Rules { action } => match action {
                    RulesAction::Show => rpc(&sid, Request::RulesGet, print_response),
                },
                Commands::Override { action } => match action {
                    OverrideAction::Add {
                        from,
                        to,
                        category,
                        project,
                        device_only,
                        note,
                    } => {
                        let (from_ms, to_ms) = match (parse_local_iso(&from), parse_local_iso(&to))
                        {
                            (Ok(a), Ok(b)) if b > a => (a, b),
                            (Ok(_), Ok(_)) => {
                                eprintln!("error: --to must be after --from");
                                return 1;
                            }
                            (Err(e), _) | (_, Err(e)) => {
                                eprintln!("error: {e}");
                                return 1;
                            }
                        };
                        rpc(
                            &sid,
                            Request::OverrideAdd {
                                start_utc_ms: from_ms,
                                end_utc_ms: to_ms,
                                device_only,
                                category,
                                project,
                                note,
                            },
                            print_response,
                        )
                    }
                },
                Commands::Manual { action } => match action {
                    ManualAction::Add {
                        from,
                        to,
                        category,
                        project,
                        alignment,
                        note,
                    } => {
                        let (from_ms, to_ms) = match (parse_local_iso(&from), parse_local_iso(&to))
                        {
                            (Ok(a), Ok(b)) if b > a => (a, b),
                            (Ok(_), Ok(_)) => {
                                eprintln!("error: --to must be after --from");
                                return 1;
                            }
                            (Err(e), _) | (_, Err(e)) => {
                                eprintln!("error: {e}");
                                return 1;
                            }
                        };
                        rpc(
                            &sid,
                            Request::ManualAdd {
                                start_utc_ms: from_ms,
                                end_utc_ms: to_ms,
                                category,
                                project,
                                alignment,
                                confirmed: true,
                                note,
                            },
                            print_response,
                        )
                    }
                },
                Commands::Wallpaper { action } => match action {
                    WallpaperAction::Status => rpc(&sid, Request::WallpaperStatus, print_response),
                    WallpaperAction::Monitors => {
                        rpc(&sid, Request::WallpaperMonitors, print_response)
                    }
                    WallpaperAction::Preview {
                        path,
                        theme,
                        allow_aliases,
                        show_score,
                        date,
                    } => {
                        let abs = make_absolute(&path);
                        rpc(
                            &sid,
                            Request::WallpaperPreview {
                                path: abs.to_string_lossy().into_owned(),
                                theme: theme.into(),
                                allow_aliases,
                                show_score,
                                local_date: date,
                            },
                            print_response,
                        )
                    }
                    WallpaperAction::Enable {
                        theme,
                        allow_aliases,
                        show_score,
                        monitor,
                    } => rpc(
                        &sid,
                        Request::WallpaperEnable {
                            theme: theme.into(),
                            allow_aliases,
                            show_score,
                            monitor_id: monitor,
                        },
                        print_response,
                    ),
                    WallpaperAction::Disable => {
                        rpc(&sid, Request::WallpaperDisable, print_response)
                    }
                    WallpaperAction::Privacy { mode } => rpc(
                        &sid,
                        Request::WallpaperPrivacy {
                            hidden: matches!(mode, PrivacyMode::On),
                        },
                        print_response,
                    ),
                },
                Commands::Sync { action } => match action {
                    SyncAction::Status => rpc(&sid, Request::SyncStatus, print_response),
                    SyncAction::Enable { bind } => rpc(
                        &sid,
                        Request::SyncEnable { bind_addr: bind },
                        print_response,
                    ),
                    SyncAction::Disable => rpc(&sid, Request::SyncDisable, print_response),
                    SyncAction::Devices => rpc(&sid, Request::SyncDevices, print_response),
                    SyncAction::Revoke { peer_id, purge } => {
                        rpc(&sid, Request::SyncRevoke { peer_id, purge }, print_response)
                    }
                },
                Commands::Pair { action } => match action {
                    PairAction::Create => rpc(&sid, Request::PairCreate, print_response),
                    PairAction::List => rpc(&sid, Request::PairList, print_response),
                    PairAction::Approve {
                        invite_id,
                        fingerprint,
                        scopes,
                    } => rpc(
                        &sid,
                        Request::PairApprove {
                            invite_id,
                            csr_fingerprint: fingerprint,
                            scopes,
                        },
                        print_response,
                    ),
                    PairAction::Cancel { invite_id } => {
                        rpc(&sid, Request::PairCancel { invite_id }, print_response)
                    }
                },
                Commands::Automation { action } => match action {
                    AutomationAction::Status => {
                        rpc(&sid, Request::AutomationStatus, print_response)
                    }
                    AutomationAction::Consent => {
                        rpc(&sid, Request::AutomationConsent, print_response)
                    }
                    AutomationAction::Revoke => {
                        rpc(&sid, Request::AutomationRevoke, print_response)
                    }
                    AutomationAction::Outbox => {
                        rpc(&sid, Request::AutomationOutbox, print_response)
                    }
                    AutomationAction::DryRun {
                        event_type,
                        session_id,
                        confidence,
                        sustained_seconds,
                        quiet,
                        private,
                        conflict,
                    } => rpc(
                        &sid,
                        Request::AutomationDryRun {
                            event_type,
                            session_id,
                            confidence,
                            sustained_seconds,
                            quiet,
                            private,
                            conflict,
                        },
                        print_response,
                    ),
                },
                Commands::Focus { action } => match action {
                    FocusAction::Status => rpc(&sid, Request::AutomationStatus, print_response),
                    FocusAction::Start {
                        session_id,
                        duration_min,
                        lecture_id,
                    } => rpc(
                        &sid,
                        Request::FocusStart {
                            session_id,
                            duration_sec: duration_min * 60,
                            lecture_id,
                        },
                        print_response,
                    ),
                    FocusAction::Stop { session_id } => {
                        rpc(&sid, Request::FocusStop { session_id }, print_response)
                    }
                    FocusAction::EnableRemoteControl {
                        i_verified_device_safety,
                    } => rpc(
                        &sid,
                        Request::FocusEnableRemoteControl {
                            ack_safety_gate: i_verified_device_safety,
                        },
                        print_response,
                    ),
                    FocusAction::DisableRemoteControl => {
                        rpc(&sid, Request::FocusDisableRemoteControl, print_response)
                    }
                },
                Commands::IpcActor { action } => match action {
                    IpcActorAction::Enroll {
                        role,
                        label,
                        save_scoped,
                    } => {
                        let req = Request::IpcActorEnroll {
                            role: role.into(),
                            label,
                        };
                        match call_pipe(&sid, req) {
                            Ok(Response::IpcActorEnrolled { actor, token }) => {
                                if let Some(ref name) = save_scoped {
                                    let path = scoped_token_path(&default_data_dir(), name);
                                    if let Err(e) = save_protected_token(&path, &token) {
                                        eprintln!("failed to save DPAPI token: {e}");
                                        1
                                    } else {
                                        println!(
                                            "enrolled actor_id={} role={} saved_dpapi={}",
                                            actor.actor_id,
                                            actor.role.as_str(),
                                            path.display()
                                        );
                                        0
                                    }
                                } else {
                                    println!(
                                        "enrolled actor_id={} role={} token={}",
                                        actor.actor_id,
                                        actor.role.as_str(),
                                        token
                                    );
                                    0
                                }
                            }
                            Ok(other) => {
                                print_response(other);
                                0
                            }
                            Err(e) => {
                                eprintln!("ipc error: {e}");
                                1
                            }
                        }
                    }
                    IpcActorAction::List => rpc(&sid, Request::IpcActorList, print_response),
                    IpcActorAction::Revoke { actor_id } => {
                        rpc(&sid, Request::IpcActorRevoke { actor_id }, print_response)
                    }
                },
                Commands::DeleteRange {
                    from,
                    to,
                    stream,
                    reason,
                } => {
                    let from_ms = parse_local_iso(&from).unwrap_or_else(|e| {
                        eprintln!("invalid --from: {e}");
                        std::process::exit(2);
                    });
                    let to_ms = parse_local_iso(&to).unwrap_or_else(|e| {
                        eprintln!("invalid --to: {e}");
                        std::process::exit(2);
                    });
                    rpc(
                        &sid,
                        Request::DeleteRange {
                            from_utc_ms: from_ms,
                            to_utc_ms: to_ms,
                            kind: stream.map(Into::into),
                            reason,
                        },
                        print_response,
                    )
                }
                Commands::Retention { action } => match action {
                    RetentionAction::Show => rpc(&sid, Request::RetentionGet, print_response),
                    RetentionAction::Set { days } => rpc(
                        &sid,
                        Request::RetentionSet { detail_days: days },
                        print_response,
                    ),
                },
                Commands::Task { action } => match action {
                    TaskAction::Create {
                        title,
                        date,
                        alias,
                        approve_alias,
                        subject,
                        project,
                        lecture_ref,
                        media_ref,
                    } => rpc(
                        &sid,
                        Request::TaskCreate {
                            title,
                            public_alias: alias,
                            alias_approved: approve_alias,
                            planned_date: date,
                            due_utc_ms: None,
                            subject_key: subject,
                            project_key: project,
                            lecture_ref,
                            media_ref,
                            auto_complete_policy: None,
                        },
                        print_response,
                    ),
                    TaskAction::List {
                        date,
                        status,
                        lecture_ref,
                    } => rpc(
                        &sid,
                        Request::TaskList {
                            planned_date: date,
                            status: status.map(Into::into),
                            lecture_ref,
                        },
                        print_response,
                    ),
                    TaskAction::SetStatus {
                        task_id,
                        expected_revision,
                        status,
                        note,
                    } => rpc(
                        &sid,
                        Request::TaskUpdate {
                            task_id,
                            expected_revision,
                            title: None,
                            public_alias: None,
                            alias_approved: None,
                            status: Some(status.into()),
                            planned_date: None,
                            due_utc_ms: None,
                            subject_key: None,
                            project_key: None,
                            lecture_ref: None,
                            media_ref: None,
                            auto_complete_policy: None,
                            provenance: Some("owner_cli".to_string()),
                            note,
                        },
                        print_response,
                    ),
                    TaskAction::Journal { task_id } => {
                        rpc(&sid, Request::TaskJournal { task_id }, print_response)
                    }
                },
                Commands::LectureProgress { lecture_id } => rpc(
                    &sid,
                    Request::LectureProgressList { lecture_id },
                    print_response,
                ),
                Commands::ExternalSources => {
                    rpc(&sid, Request::ExternalSourcesList, print_response)
                }
                Commands::Start
                | Commands::Autostart { .. }
                | Commands::NativeHost { .. }
                | Commands::UninstallRegistration => {
                    unreachable!()
                }
            }
        }
    }
}

fn rpc<F>(sid: &str, req: Request, on_ok: F) -> i32
where
    F: FnOnce(Response),
{
    match call_pipe(sid, req) {
        Ok(Response::Error { code, message }) => {
            eprintln!("agent error [{code}]: {message}");
            1
        }
        Ok(resp) => {
            on_ok(resp);
            0
        }
        Err(IpcError::NotRunning) => {
            eprintln!("lifeos-agent is not running");
            2
        }
        Err(e) => {
            eprintln!("ipc error: {e}");
            1
        }
    }
}

fn print_response(resp: Response) {
    match resp {
        Response::Status(s) => {
            println!("running: true (pid {})", s.pid);
            println!(
                "paused: {}{}",
                s.paused,
                s.paused_until_utc_ms
                    .map(|t| format!(" (until {})", fmt_local(t)))
                    .unwrap_or_default()
            );
            println!(
                "queue_drops: {}, ingest_failures: {}, last_commit: {}",
                s.queue_drops,
                s.ingest_failures,
                s.last_commit_utc_ms
                    .map(fmt_local)
                    .unwrap_or_else(|| "none".to_string())
            );
            for st in s.streams {
                println!(
                    "  {:<24} gen={} cov={} state={} subject={} offset_ms={}",
                    st.stream_key,
                    st.open_generation_id
                        .map(|g| g.to_string())
                        .unwrap_or_else(|| "closed".to_string()),
                    st.coverage.map(|c| c.as_str()).unwrap_or("-"),
                    st.current_state.as_deref().unwrap_or("-"),
                    st.current_subject.as_deref().unwrap_or("-"),
                    st.covered_until_offset_ms
                        .map(|o| o.to_string())
                        .unwrap_or_else(|| "-".to_string())
                );
            }
        }
        Response::Health(h) => {
            println!(
                "sqlite: {} ({}) | source_id: {}",
                h.sqlite_version, h.sqlite_version_number, h.sqlite_source_id
            );
            println!(
                "schema_user_version: {} | db_size_bytes: {} | last_commit: {}",
                h.schema_user_version,
                h.db_size_bytes,
                h.last_commit_utc_ms
                    .map(fmt_local)
                    .unwrap_or_else(|| "none".to_string())
            );
            if let Some(ok) = h.integrity_ok {
                println!("integrity_ok: {ok}");
            }
            for st in h.streams {
                println!(
                    "  [{}] {:<24} kind={} open_gen={} offset_ms={} last_seq={} intervals={}",
                    st.stream_id,
                    st.stream_key,
                    st.kind.as_str(),
                    st.open_generation_id
                        .map(|g| g.to_string())
                        .unwrap_or_else(|| "closed".to_string()),
                    st.covered_until_offset_ms
                        .map(|o| o.to_string())
                        .unwrap_or_else(|| "-".to_string()),
                    st.last_sequence
                        .map(|q| q.to_string())
                        .unwrap_or_else(|| "-".to_string()),
                    st.interval_count
                );
            }
        }
        Response::Ack { ok, message } => {
            println!("ok={ok}: {message}");
        }
        Response::BackupResult { path, integrity_ok } => {
            println!("backup written to {path} (integrity_ok={integrity_ok})");
        }
        Response::ExportResult {
            path,
            intervals_exported,
            markers_exported,
        } => {
            println!(
                "exported {intervals_exported} intervals and {markers_exported} markers to {path}"
            );
        }
        Response::Plan { plan: None } => println!("(no plan configured for date)"),
        Response::Plan { plan: Some(p) } => {
            println!(
                "plan {} date={} tz={} rev={} finalized={} rest={} target_min={} windows={} breaks={} outcomes={}",
                p.plan_id,
                p.local_date,
                p.timezone,
                p.revision,
                p.finalized,
                p.rest_day,
                p.target_ms / 60_000,
                p.windows.len(),
                p.breaks.len(),
                p.outcomes.len()
            );
        }
        Response::Rules {
            revision,
            rules_json,
        } => {
            println!("rules revision: {revision}");
            println!("{rules_json}");
        }
        Response::WallpaperStatus(w) => {
            println!(
                "wallpaper enabled={} privacy_hidden={} theme={} allow_aliases={} show_score={}",
                w.enabled,
                w.privacy_hidden,
                w.theme.as_str(),
                w.allow_aliases,
                w.show_score
            );
            for m in w.owned_monitors {
                println!(
                    "  monitor={} owned={} original={} last={}",
                    m.monitor_id,
                    m.owned,
                    m.original_path,
                    m.last_applied_path.as_deref().unwrap_or("-")
                );
            }
        }
        Response::WallpaperPreviewResult {
            path,
            width,
            height,
        } => {
            println!("wallpaper preview rendered to {path} ({width}x{height})");
        }
        Response::SyncStatus(s) => {
            println!(
                "sync enabled={} bind_addr={} server_fingerprint={} active_devices={} focus_control_feature_enabled={}",
                s.enabled,
                s.bind_addr.as_deref().unwrap_or("-"),
                s.server_fingerprint.as_deref().unwrap_or("-"),
                s.active_devices,
                s.focus_control_feature_enabled
            );
        }
        Response::SyncDevices { devices } => {
            if devices.is_empty() {
                println!("(no paired devices)");
            } else {
                for d in devices {
                    println!(
                        "device {} ({}) active={} rev={} cursor={} scopes={:?} phone_actual={} fresh={}",
                        d.peer_id,
                        d.label,
                        d.active,
                        d.revision,
                        d.cursor,
                        d.scopes,
                        d.phone_actual,
                        d.phone_confirmed_fresh
                    );
                }
            }
        }
        Response::PairInvite(inv) => {
            println!(
                "invite {} state={} expires_utc_ms={} token={} server_fingerprint={}",
                inv.invite_id,
                inv.state,
                inv.expires_utc_ms,
                inv.token.as_deref().unwrap_or("-"),
                inv.server_fingerprint.as_deref().unwrap_or("-")
            );
        }
        Response::PairInvites { invites } => {
            if invites.is_empty() {
                println!("(no pairing invites)");
            } else {
                for inv in invites {
                    println!(
                        "invite {} state={} attempts={} expires_utc_ms={} csr={} scopes={:?}",
                        inv.invite_id,
                        inv.state,
                        inv.attempts,
                        inv.expires_utc_ms,
                        inv.csr_fingerprint.as_deref().unwrap_or("-"),
                        inv.scopes
                    );
                }
            }
        }
        Response::AutomationStatus(a) => {
            println!(
                "automation consent={} halted={} policy_gen={} focus_session={} focus_rev={} focus_until={:?} notice_count={} focus_control_feature_enabled={} pending_outbox={}",
                a.consent,
                a.halted,
                a.policy_generation,
                a.focus_session.as_deref().unwrap_or("-"),
                a.focus_revision,
                a.focus_until,
                a.notice_count,
                a.focus_control_feature_enabled,
                a.pending_outbox
            );
        }
        Response::AutomationOutbox { rows } => {
            if rows.is_empty() {
                println!("(automation outbox empty)");
            } else {
                for r in rows {
                    println!(
                        "outbox {} action={} session={} rev={} gen={} status={} attempts={} expires={}",
                        r.id,
                        r.action,
                        r.session_id,
                        r.revision,
                        r.generation,
                        r.status,
                        r.attempts,
                        r.expires
                    );
                }
            }
        }
        Response::AutomationDryRun(d) => {
            println!(
                "dry_run would_fire={} reason={} actions={:?}",
                d.would_fire, d.reason, d.actions
            );
        }
        Response::IpcActorEnrolled { actor, .. } => {
            println!(
                "enrolled actor_id={} role={}",
                actor.actor_id,
                actor.role.as_str()
            );
        }
        Response::IpcActors { actors } => {
            for a in actors {
                println!(
                    "actor={} role={} active={} label={:?} last_seen={:?}",
                    a.actor_id,
                    a.role.as_str(),
                    a.active,
                    a.label,
                    a.last_seen_utc_ms
                );
            }
        }
        Response::ExternalIngestAck(ack) => {
            println!(
                "external_ack source={} epoch={} seq={} duplicate={} origin={}",
                ack.source_id, ack.epoch, ack.seq, ack.duplicate, ack.origin
            );
        }
        Response::ExternalSources { sources } => {
            if sources.is_empty() {
                println!("(no external sources)");
            } else {
                for s in sources {
                    println!(
                        "source={} kind={} epoch={} cursor={} freshness={} version={} last_committed={:?}",
                        s.source_id,
                        s.stream_kind.as_str(),
                        s.epoch,
                        s.cursor,
                        s.freshness,
                        s.source_version,
                        s.last_committed_utc_ms
                    );
                }
            }
        }
        Response::DeleteRange(r) => {
            println!(
                "deleted fence={} deleted_intervals={} split_intervals={} deleted_markers={}",
                r.fence_id, r.deleted_intervals, r.split_intervals, r.deleted_markers
            );
        }
        Response::Retention(r) => {
            println!("retention detail_days={:?}", r.detail_days);
        }
        Response::Task(t) => {
            println!(
                "task={} rev={} status={} date={:?} title={:?} lecture_ref={:?}",
                t.task_id,
                t.revision,
                t.status.as_str(),
                t.planned_date,
                t.title,
                t.lecture_ref
            );
        }
        Response::Tasks { tasks } => {
            if tasks.is_empty() {
                println!("(no tasks)");
            } else {
                for t in tasks {
                    println!(
                        "task={} rev={} status={} date={:?} title={:?} lecture_ref={:?}",
                        t.task_id,
                        t.revision,
                        t.status.as_str(),
                        t.planned_date,
                        t.title,
                        t.lecture_ref
                    );
                }
            }
        }
        Response::TaskJournal { entries } => {
            for e in entries {
                println!(
                    "journal#{} rev={} {:?}->{:?} prov={} at={}",
                    e.journal_id,
                    e.revision,
                    e.prev_status,
                    e.new_status,
                    e.provenance,
                    e.changed_utc_ms
                );
            }
        }
        Response::PlanRevisions { revisions } => {
            for r in revisions {
                println!(
                    "plan={} date={} rev={} finalized={} prov={} effective={}",
                    r.plan_id,
                    r.local_date,
                    r.revision,
                    r.finalized,
                    r.provenance,
                    r.effective_utc_ms
                );
            }
        }
        Response::LectureProgress { items } => {
            if items.is_empty() {
                println!("(no lecture progress)");
            } else {
                for l in items {
                    println!(
                        "media={} lecture={} mode={} wall_min={} unique_cov_min={} status={} prov={}",
                        l.media_id,
                        l.lecture_id,
                        l.media_mode,
                        l.verified_wall_ms / 60_000,
                        l.unique_coverage_ms / 60_000,
                        l.completion_status,
                        l.completion_provenance
                    );
                }
            }
        }
        Response::BusSubscribed {
            subscriber_id,
            engine_epoch,
        } => {
            println!("subscribed id={subscriber_id} epoch={engine_epoch}");
        }
        Response::BusPoll(p) => {
            println!(
                "bus_poll epoch={} events={} resync_required={}",
                p.engine_epoch,
                p.events.len(),
                p.resync_required
            );
        }
        Response::WallpaperMonitors { monitors } => {
            for m in monitors {
                println!(
                    "monitor={} {}x{} work={:?} compatible={}",
                    m.monitor_id, m.width, m.height, m.work, m.compatible
                );
            }
        }
        Response::Timeline(_) | Response::Snapshot(_) => {}
        Response::Error { code, message } => {
            eprintln!("error [{code}]: {message}");
        }
    }
}

fn print_snapshot(resp: Response, show_score: bool) {
    let Response::Snapshot(s) = resp else {
        print_response(resp);
        return;
    };
    println!(
        "snapshot date={} zone={} seq={} status={} plan_rev={} rule_ver={} paused={}",
        s.local_date,
        s.zone,
        s.snapshot_seq,
        s.plan_status,
        s.plan_revision,
        s.rule_version,
        s.privacy.paused
    );
    println!(
        "  aligned_min={:?} target_min={:?} coverage={:?} outcomes={:?}/{:?}",
        s.study.aligned_ms.map(|v| v / 60_000),
        s.study.target_ms.map(|v| v / 60_000),
        s.study.coverage,
        s.outcomes.completed,
        s.outcomes.planned
    );
    println!(
        "  health: desktop={} browser={} student_tracker={} android={}",
        s.health.desktop, s.health.browser, s.health.student_tracker, s.health.android
    );
    if show_score {
        println!(
            "  score: status={} value={:?} range=({:?}, {:?})",
            s.score.status, s.score.value, s.score.lower, s.score.upper
        );
    } else {
        println!("  score: hidden (pass --show-score to inspect)");
    }
}

fn print_timeline(resp: Response, single_stream_selected: bool) {
    let Response::Timeline(page) = resp else {
        print_response(resp);
        return;
    };
    if page.rows.is_empty() {
        println!("(no intervals in range)");
        return;
    }

    let mut totals_ms: BTreeMap<String, i64> = BTreeMap::new();
    for r in &page.rows {
        let dur_ms = r.end_utc_ms - r.start_utc_ms;
        let label = r
            .subject_key
            .as_deref()
            .or(r.state_key.as_deref())
            .or(r.reason.as_deref())
            .unwrap_or("-");
        println!(
            "{} -> {} ({:>6.1}s)  {:<23} {:<11} state={:<12} subject={}",
            fmt_local(r.start_utc_ms),
            fmt_local(r.end_utc_ms),
            dur_ms as f64 / 1000.0,
            r.stream_key,
            r.coverage.as_str(),
            r.state_key.as_deref().unwrap_or("-"),
            r.subject_key
                .as_deref()
                .or(r.reason.as_deref())
                .unwrap_or("-")
        );
        if single_stream_selected {
            let key = format!("{} ({})", label, r.coverage.as_str());
            *totals_ms.entry(key).or_insert(0) += dur_ms;
        }
    }

    if single_stream_selected {
        println!("\nSingle-stream totals:");
        for (k, ms) in totals_ms {
            println!("  {:<36} {:.1}s", k, ms as f64 / 1000.0);
        }
    }
    if page.has_more {
        println!(
            "\n(more rows available; use --limit or narrower range; next_after_interval_id={:?})",
            page.next_after_interval_id
        );
    }
}

fn cmd_start() -> i32 {
    let sid = match current_user_sid_string() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error resolving SID: {e}");
            return 1;
        }
    };
    if matches!(call_pipe(&sid, Request::Status), Ok(Response::Status(_))) {
        println!("lifeos-agent is already running");
        return 0;
    }

    let agent_exe = match sibling_exe("lifeos-agent") {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error: {e}");
            return 1;
        }
    };
    if !agent_exe.exists() {
        eprintln!("missing agent binary at {}", agent_exe.display());
        return 1;
    }

    let mut cmd = Command::new(&agent_exe);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW);
    }

    if let Err(e) = cmd.spawn() {
        eprintln!("failed to spawn {}: {e}", agent_exe.display());
        return 1;
    }

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Ok(Response::Status(st)) = call_pipe(&sid, Request::Status) {
            println!("lifeos-agent started (pid {})", st.pid);
            return 0;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    eprintln!("lifeos-agent was spawned but did not respond within 3s");
    1
}

fn sibling_exe(base: &str) -> Result<PathBuf, String> {
    let cur = std::env::current_exe().map_err(|e| e.to_string())?;
    let name = if cfg!(windows) {
        format!("{base}.exe")
    } else {
        base.to_string()
    };
    Ok(cur.parent().ok_or("no exe parent")?.join(name))
}

fn cmd_uninstall_registration() -> i32 {
    let _ = cmd_autostart(AutostartAction::Disable);
    for reg_key in [
        r"HKCU\Software\Google\Chrome\NativeMessagingHosts\com.lifeos.native_host",
        r"HKCU\Software\Microsoft\Edge\NativeMessagingHosts\com.lifeos.native_host",
    ] {
        let _ = Command::new("reg").args(["delete", reg_key, "/f"]).output();
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("LifeOS");
    for fname in [
        "com.lifeos.native_host.chrome.json",
        "com.lifeos.native_host.edge.json",
    ] {
        let _ = std::fs::remove_file(base.join(fname));
    }
    println!(
        "removed OS autostart and browser native-host registrations; database preserved in {}",
        base.display()
    );
    0
}

fn cmd_native_host(action: NativeHostAction) -> i32 {
    match action {
        NativeHostAction::InstallManifest {
            browser,
            extension_id,
        } => {
            let host_exe = match sibling_exe("lifeos-native-host") {
                Ok(p) if p.exists() => p,
                Ok(p) => {
                    eprintln!("missing native host binary at {}", p.display());
                    return 1;
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            let base = std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir)
                .join("LifeOS");
            if let Err(e) = std::fs::create_dir_all(&base) {
                eprintln!("failed creating {}: {e}", base.display());
                return 1;
            }
            let bname = match browser {
                BrowserChoice::Chrome => "chrome",
                BrowserChoice::Edge => "edge",
            };
            let manifest_path = base.join(format!("com.lifeos.native_host.{bname}.json"));
            let manifest = serde_json::json!({
                "name": "com.lifeos.native_host",
                "description": "LifeOS Native Messaging Host",
                "path": host_exe.to_string_lossy(),
                "type": "stdio",
                "allowed_origins": [
                    format!("chrome-extension://{}/", extension_id.trim())
                ]
            });
            if let Err(e) = std::fs::write(
                &manifest_path,
                serde_json::to_string_pretty(&manifest).unwrap(),
            ) {
                eprintln!("failed writing manifest: {e}");
                return 1;
            }
            let reg_key = match browser {
                BrowserChoice::Chrome => {
                    r"HKCU\Software\Google\Chrome\NativeMessagingHosts\com.lifeos.native_host"
                }
                BrowserChoice::Edge => {
                    r"HKCU\Software\Microsoft\Edge\NativeMessagingHosts\com.lifeos.native_host"
                }
            };
            let reg = Command::new("reg")
                .args([
                    "add",
                    reg_key,
                    "/ve",
                    "/t",
                    "REG_SZ",
                    "/d",
                    &manifest_path.to_string_lossy(),
                    "/f",
                ])
                .output();
            match reg {
                Ok(out) if out.status.success() => {
                    println!(
                        "native messaging host manifest installed for {bname} at {}",
                        manifest_path.display()
                    );
                    0
                }
                Ok(out) => {
                    eprintln!(
                        "registry registration failed: {}",
                        String::from_utf8_lossy(&out.stderr)
                    );
                    1
                }
                Err(e) => {
                    eprintln!("registry registration error: {e}");
                    1
                }
            }
        }
    }
}

fn cmd_autostart(action: AutostartAction) -> i32 {
    match action {
        AutostartAction::Enable => {
            let agent = match sibling_exe("lifeos-agent") {
                Ok(p) if p.exists() => p,
                Ok(p) => {
                    eprintln!("missing agent executable at {}", p.display());
                    return 1;
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    return 1;
                }
            };
            let user_domain = std::env::var("USERDOMAIN").unwrap_or_default();
            let username = std::env::var("USERNAME").unwrap_or_default();
            let principal_user = if user_domain.is_empty() {
                username
            } else {
                format!("{user_domain}\\{username}")
            };

            let xml = format!(
                r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <RestartOnFailure>
      <Interval>PT1M</Interval>
      <Count>3</Count>
    </RestartOnFailure>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{cmd}</Command>
    </Exec>
  </Actions>
</Task>"#,
                user = xml_escape(&principal_user),
                cmd = xml_escape(&agent.to_string_lossy()),
            );

            let xml_path = std::env::temp_dir().join("lifeos-task.xml");
            let mut utf16_bytes = Vec::with_capacity(2 + xml.len() * 2);
            utf16_bytes.extend_from_slice(&[0xFF, 0xFE]);
            for u in xml.encode_utf16() {
                utf16_bytes.extend_from_slice(&u.to_le_bytes());
            }
            if let Err(e) = std::fs::write(&xml_path, utf16_bytes) {
                eprintln!("failed writing task XML: {e}");
                return 1;
            }

            let schtasks = Command::new("schtasks")
                .args([
                    "/Create",
                    "/TN",
                    TASK_NAME,
                    "/XML",
                    &xml_path.to_string_lossy(),
                    "/F",
                ])
                .output();
            let _ = std::fs::remove_file(&xml_path);

            if let Ok(out) = schtasks
                && out.status.success()
            {
                println!("autostart enabled via Task Scheduler ({TASK_NAME})");
                return 0;
            }

            let quoted = format!("\"{}\"", agent.display());
            let reg = Command::new("reg")
                .args([
                    "add",
                    RUN_KEY_PATH,
                    "/v",
                    RUN_VALUE_NAME,
                    "/t",
                    "REG_SZ",
                    "/d",
                    &quoted,
                    "/f",
                ])
                .output();
            match reg {
                Ok(out) if out.status.success() => {
                    println!("autostart enabled via HKCU Run registry fallback ({RUN_VALUE_NAME})");
                    0
                }
                Ok(out) => {
                    eprintln!(
                        "autostart enable failed: {}",
                        String::from_utf8_lossy(&out.stderr)
                    );
                    1
                }
                Err(e) => {
                    eprintln!("autostart enable error: {e}");
                    1
                }
            }
        }
        AutostartAction::Disable => {
            let task_del = Command::new("schtasks")
                .args(["/Delete", "/TN", TASK_NAME, "/F"])
                .output();
            let reg_del = Command::new("reg")
                .args(["delete", RUN_KEY_PATH, "/v", RUN_VALUE_NAME, "/f"])
                .output();

            let removed_task = matches!(task_del, Ok(ref o) if o.status.success());
            let removed_reg = matches!(reg_del, Ok(ref o) if o.status.success());
            if removed_task || removed_reg {
                println!(
                    "autostart disabled (task_removed={removed_task}, registry_removed={removed_reg})"
                );
            } else {
                println!("autostart was not enabled");
            }
            0
        }
        AutostartAction::Status => {
            let has_task = Command::new("schtasks")
                .args(["/Query", "/TN", TASK_NAME])
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);
            let has_reg = Command::new("reg")
                .args(["query", RUN_KEY_PATH, "/v", RUN_VALUE_NAME])
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);
            println!("task_scheduler={has_task}, hkcu_run={has_reg}");
            0
        }
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn today_date_str() -> String {
    Local::now().date_naive().format("%Y-%m-%d").to_string()
}

fn parse_hhmm_ranges(date_str: &str, specs: &[String]) -> Result<Vec<(i64, i64)>, String> {
    let d = NaiveDate::parse_from_str(date_str, "%Y-%m-%d")
        .map_err(|e| format!("invalid date '{date_str}': {e}"))?;
    let mut out = Vec::with_capacity(specs.len());
    for raw in specs {
        let Some((a, b)) = raw.split_once('-') else {
            return Err(format!("invalid window '{raw}' (expected HH:MM-HH:MM)"));
        };
        let t1 = NaiveTime::parse_from_str(a.trim(), "%H:%M")
            .map_err(|e| format!("invalid time '{a}': {e}"))?;
        let t2 = NaiveTime::parse_from_str(b.trim(), "%H:%M")
            .map_err(|e| format!("invalid time '{b}': {e}"))?;
        let ms1 = local_naive_to_utc_ms(d.and_time(t1))?;
        let ms2 = local_naive_to_utc_ms(d.and_time(t2))?;
        if ms2 <= ms1 {
            return Err(format!("range '{raw}' end must be after start"));
        }
        out.push((ms1, ms2));
    }
    Ok(out)
}

fn parse_tasks(specs: &[String]) -> Result<Vec<PlanOutcomeSpec>, String> {
    let mut out = Vec::with_capacity(specs.len());
    for raw in specs {
        let parts: Vec<&str> = raw.split(':').collect();
        if parts.len() < 2 || parts.len() > 3 {
            return Err(format!(
                "invalid --task '{raw}' (expected ID:WEIGHT[:ALIAS])"
            ));
        }
        let weight: f64 = parts[1]
            .parse()
            .map_err(|e| format!("invalid weight in '{raw}': {e}"))?;
        let alias = parts.get(2).map(|s| (*s).to_string());
        out.push(PlanOutcomeSpec {
            task_id: parts[0].to_string(),
            source_app: "manual".to_string(),
            weight,
            progress: Some(0.0),
            public_alias: alias.clone(),
            alias_approved: alias.is_some(),
            status_text: "todo".to_string(),
            source_revision: 1,
        });
    }
    Ok(out)
}

fn resolve_range(
    date: Option<String>,
    from: Option<String>,
    to: Option<String>,
) -> Result<(i64, i64), String> {
    if let (Some(f), Some(t)) = (from, to) {
        let a = parse_local_iso(&f)?;
        let b = parse_local_iso(&t)?;
        if b <= a {
            return Err("--to must be after --from".to_string());
        }
        return Ok((a, b));
    }
    let d = match date {
        Some(raw) => NaiveDate::parse_from_str(&raw, "%Y-%m-%d")
            .map_err(|e| format!("invalid --date '{raw}': {e}"))?,
        None => Local::now().date_naive(),
    };
    let next_d = d.succ_opt().ok_or_else(|| "date overflow".to_string())?;
    let start_naive = d.and_hms_opt(0, 0, 0).unwrap();
    let end_naive = next_d.and_hms_opt(0, 0, 0).unwrap();
    let start_ms = local_naive_to_utc_ms(start_naive)?;
    let end_ms = local_naive_to_utc_ms(end_naive)?;
    Ok((start_ms, end_ms))
}

fn parse_local_iso(s: &str) -> Result<i64, String> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Ok(dt.timestamp_millis());
    }
    let naive = NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S"))
        .map_err(|e| {
            format!("invalid local timestamp '{s}' (expected YYYY-MM-DDTHH:MM:SS): {e}")
        })?;
    local_naive_to_utc_ms(naive)
}

fn local_naive_to_utc_ms(naive: NaiveDateTime) -> Result<i64, String> {
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|dt| dt.timestamp_millis())
        .ok_or_else(|| format!("invalid local datetime {naive}"))
}

fn fmt_local(utc_ms: i64) -> String {
    DateTime::from_timestamp_millis(utc_ms)
        .map(|dt| {
            dt.with_timezone(&Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| utc_ms.to_string())
}

fn make_absolute(p: &PathBuf) -> PathBuf {
    if p.is_absolute() {
        p.clone()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(p))
            .unwrap_or_else(|_| p.clone())
    }
}
