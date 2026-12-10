use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone};
use clap::{Parser, Subcommand, ValueEnum};
use lifeos_contracts::{Request, Response, StreamKind};
use lifeos_ipc::{IpcError, call_pipe};
use lifeos_windows::current_user_sid_string;

const TASK_NAME: &str = "LifeOS-Agent";
const RUN_KEY_PATH: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE_NAME: &str = "LifeOS";

#[derive(Parser)]
#[command(name = "lifeos", about = "LifeOS V0 control and timeline CLI")]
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
}

#[derive(Clone, Copy, ValueEnum)]
enum CliStream {
    Foreground,
    Presence,
    Session,
    Power,
}

impl From<CliStream> for StreamKind {
    fn from(value: CliStream) -> Self {
        match value {
            CliStream::Foreground => Self::Foreground,
            CliStream::Presence => Self::Presence,
            CliStream::Session => Self::DesktopSession,
            CliStream::Power => Self::Power,
        }
    }
}

#[derive(Subcommand)]
enum AutostartAction {
    Enable,
    Disable,
    Status,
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
                Commands::Start | Commands::Autostart { .. } => unreachable!(),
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
        Response::Timeline(_) => {}
        Response::Error { code, message } => {
            eprintln!("error [{code}]: {message}");
        }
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

    let agent_exe = match agent_exe_path() {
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

fn agent_exe_path() -> Result<PathBuf, String> {
    let cur = std::env::current_exe().map_err(|e| e.to_string())?;
    let name = if cfg!(windows) {
        "lifeos-agent.exe"
    } else {
        "lifeos-agent"
    };
    Ok(cur.parent().ok_or("no exe parent")?.join(name))
}

fn cmd_autostart(action: AutostartAction) -> i32 {
    match action {
        AutostartAction::Enable => {
            let agent = match agent_exe_path() {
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
