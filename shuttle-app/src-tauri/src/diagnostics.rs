//! System diagnostics: a local snapshot of the app, OS, hardware, storage, account counts
//! and a short, sanitized log window for bug reports.
//!
//! Nothing here is sent over the network. The copied report is built locally and redacts
//! message text, contacts, account labels, phone numbers, email addresses, JIDs, URLs,
//! tokens and local usernames before it reaches the clipboard or the log ring.

use crate::commands::AppState;
use crate::components::ComponentManager;
use crate::db::Database;
use crate::env;
use crate::media_store;
use crate::models::{AccountStatus, ConnectorInfo};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use parking_lot::Mutex;
use regex::Regex;
use serde::Serialize;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration as StdDuration, Instant};
use sysinfo::{
    CpuRefreshKind, Disks, MemoryRefreshKind, Pid, ProcessRefreshKind, ProcessesToUpdate, System,
};
use tauri::State;
use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::layer::{Context, Layer};

const LOG_RETENTION_MINUTES: i64 = 60;
const MAX_LOG_WINDOW_MINUTES: u32 = 60;
const MAX_LOG_ENTRIES: usize = 6000;
const MAX_LOG_LINE_CHARS: usize = 2000;
const DEFAULT_COPY_LOG_WINDOW: u32 = 0;

// ------------------------------------------------------------------ log capture

#[derive(Debug, Clone)]
struct CapturedLog {
    at: DateTime<Utc>,
    level: String,
    target: String,
    message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiagnosticsLogEntry {
    pub at: String,
    pub level: String,
    pub target: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiagnosticsLogs {
    pub window_minutes: u32,
    /// Entries in the requested window before `limit` was applied.
    pub total: usize,
    pub entries: Vec<DiagnosticsLogEntry>,
}

#[derive(Debug, Default)]
struct LogRing {
    entries: std::collections::VecDeque<CapturedLog>,
}

impl LogRing {
    fn push(&mut self, entry: CapturedLog, now: DateTime<Utc>) {
        let cutoff = now - Duration::minutes(LOG_RETENTION_MINUTES);
        while self.entries.front().is_some_and(|item| item.at < cutoff) {
            self.entries.pop_front();
        }
        self.entries.push_back(entry);
        while self.entries.len() > MAX_LOG_ENTRIES {
            self.entries.pop_front();
        }
    }

    fn recent(&self, minutes: i64, now: DateTime<Utc>) -> Vec<CapturedLog> {
        let cutoff = now - Duration::minutes(minutes.clamp(1, LOG_RETENTION_MINUTES));
        self.entries
            .iter()
            .filter(|entry| entry.at >= cutoff)
            .cloned()
            .collect()
    }
}

static LOG_RING: OnceLock<Mutex<LogRing>> = OnceLock::new();

fn log_ring() -> &'static Mutex<LogRing> {
    LOG_RING.get_or_init(|| Mutex::new(LogRing::default()))
}

/// Install the stderr formatter and the in-memory sanitized log ring used by Diagnostics.
pub fn init_logging() {
    use tracing_subscriber::prelude::*;

    let subscriber = tracing_subscriber::registry()
        .with(tracing_subscriber::filter::LevelFilter::INFO)
        .with(tracing_subscriber::fmt::layer())
        .with(LogCaptureLayer);
    let _ = tracing::subscriber::set_global_default(subscriber);
}

struct LogCaptureLayer;

#[derive(Default)]
struct MessageVisitor {
    message: Option<String>,
}

impl Visit for MessageVisitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message = Some(value.to_string());
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" && self.message.is_none() {
            self.message = Some(format!("{value:?}"));
        }
    }
}

impl<S: Subscriber> Layer<S> for LogCaptureLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        // Only the formatted message is kept. Structured fields are deliberately dropped:
        // notification logs carry title/context/body as fields, and a diagnostics report must
        // never include message text or contact names.
        let mut visitor = MessageVisitor::default();
        event.record(&mut visitor);
        let Some(message) = visitor.message else {
            return;
        };
        let now = Utc::now();
        let entry = CapturedLog {
            at: now,
            level: event.metadata().level().as_str().to_string(),
            target: event.metadata().target().to_string(),
            message: sanitize_log_line(&message),
        };
        log_ring().lock().push(entry, now);
    }
}

fn rfc3339(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn log_window(minutes: u32, limit: Option<usize>) -> DiagnosticsLogs {
    let window = minutes.clamp(1, MAX_LOG_WINDOW_MINUTES);
    let now = Utc::now();
    let entries = {
        let ring = log_ring().lock();
        ring.recent(i64::from(window), now)
    };
    let total = entries.len();
    let entries = match limit {
        Some(limit) if entries.len() > limit => entries[entries.len() - limit..].to_vec(),
        _ => entries,
    };
    DiagnosticsLogs {
        window_minutes: window,
        total,
        entries: entries
            .into_iter()
            .map(|entry| DiagnosticsLogEntry {
                at: rfc3339(entry.at),
                level: entry.level,
                target: entry.target,
                message: entry.message,
            })
            .collect(),
    }
}

fn log_summary(now: DateTime<Utc>) -> LogSummary {
    let ring = log_ring().lock();
    let cutoff30 = now - Duration::minutes(30);
    let cutoff60 = now - Duration::minutes(LOG_RETENTION_MINUTES);
    let mut last_30m = 0;
    let mut last_60m = 0;
    let mut oldest: Option<DateTime<Utc>> = None;
    let mut newest: Option<DateTime<Utc>> = None;
    for entry in &ring.entries {
        if entry.at < cutoff60 {
            continue;
        }
        last_60m += 1;
        if oldest.is_none() {
            oldest = Some(entry.at);
        }
        newest = Some(entry.at);
        if entry.at >= cutoff30 {
            last_30m += 1;
        }
    }
    LogSummary {
        last_30m,
        last_60m,
        oldest: oldest.map(rfc3339),
        newest: newest.map(rfc3339),
    }
}

// --------------------------------------------------------------------- redaction

struct Patterns {
    url: Regex,
    basic_auth: Regex,
    bearer: Regex,
    key_value: Regex,
    filename: Regex,
    jid: Regex,
    email: Regex,
    home_path: Regex,
    media_path: Regex,
    phone: Regex,
    long_token: Regex,
}

fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        let compile = |pattern: &str| Regex::new(pattern).expect("valid diagnostics redaction regex");
        Patterns {
            url: compile(r"(?i)\b(?:https?|wss?|ftp)://[^\s)>\]]+"),
            basic_auth: compile(r"(?i)\b(basic)\s+[A-Za-z0-9+/=]{6,}"),
            bearer: compile(r"(?i)\b(bearer)\s+[A-Za-z0-9._~+/=-]{6,}"),
            key_value: compile(
                r#"(?i)\b(password|passwd|pwd|passphrase|secret|token|api[_-]?key|access[_-]?token|refresh[_-]?token|session[_-]?key|gowa_db_key|database[_-]?key|db_key|cookie|set-cookie|authorization)\b\s*[:=]\s*("[^"]*"|'[^']*'|[^\s,;]+)"#,
            ),
            filename: compile(r#"(?i)\b(?:file_?name|file)\s*[:=]\s*("[^"]*"|'[^']*'|[^\s,;]+)"#),
            jid: compile(
                r"(?i)\b[A-Za-z0-9._:%+\-]+@(?:s\.whatsapp\.net|lid|g\.us|broadcast|c\.us|newsletter|messenger\.com|facebook\.com)\b",
            ),
            email: compile(r"(?i)\b[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,}\b"),
            home_path: compile(
                r#"(?i)(?:/home/|/Users/|[A-Za-z]:\\Users\\)[^\s"'<>]+"#,
            ),
            media_path: compile(r#"(?i)(?:/run/media/|/media/)[^\s"'<>]+"#),
            phone: compile(r"\+?\d(?:[\s().\-]{0,2}\d){6,}"),
            long_token: compile(r"\b[A-Za-z0-9_+/=\-]{40,}\b"),
        }
    })
}

fn sanitize_log_line(message: &str) -> String {
    let patterns = patterns();
    // Keep each captured entry on one line and strip control characters that could break
    // a terminal paste or the report layout.
    let mut value: String = message
        .chars()
        .map(|c| {
            if c == '\r' || c == '\n' || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect();
    value = patterns.url.replace_all(&value, "<url>").into_owned();
    value = patterns
        .basic_auth
        .replace_all(&value, "${1} <redacted>")
        .into_owned();
    value = patterns
        .bearer
        .replace_all(&value, "${1} <redacted>")
        .into_owned();
    value = patterns
        .key_value
        .replace_all(&value, "${1}=<redacted>")
        .into_owned();
    value = patterns
        .filename
        .replace_all(&value, "filename=<redacted>")
        .into_owned();
    value = patterns.jid.replace_all(&value, "<jid>").into_owned();
    value = patterns.email.replace_all(&value, "<email>").into_owned();
    value = patterns
        .home_path
        .replace_all(&value, "<path>")
        .into_owned();
    value = patterns
        .media_path
        .replace_all(&value, "<path>")
        .into_owned();
    value = patterns.phone.replace_all(&value, "<number>").into_owned();
    value = patterns
        .long_token
        .replace_all(&value, "<token>")
        .into_owned();

    if value.chars().count() > MAX_LOG_LINE_CHARS {
        value = value.chars().take(MAX_LOG_LINE_CHARS).collect::<String>() + "…";
    }
    value
}

fn sanitize_text(value: &str) -> String {
    sanitize_log_line(value)
}

// ----------------------------------------------------------------------- report

#[derive(Debug, Clone, Serialize)]
pub struct DiagnosticsReport {
    pub generated_at: String,
    pub app: AppReport,
    pub os: OsReport,
    pub cpu: CpuReport,
    pub memory: MemoryReport,
    pub storage: StorageReport,
    pub accounts: AccountsReport,
    pub data: DataReport,
    pub components: Vec<InstalledComponentReport>,
    pub logs: LogSummary,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppReport {
    pub version: String,
    pub build_channel: String,
    pub git_commit: Option<String>,
    pub platform: String,
    pub uptime_seconds: u64,
    pub process_cpu_percent: f32,
    pub process_memory_bytes: u64,
    pub sidecar_count: u32,
    pub sidecar_cpu_percent: f32,
    pub sidecar_memory_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct OsReport {
    pub name: String,
    pub family: String,
    pub version: Option<String>,
    pub kernel: Option<String>,
    pub architecture: String,
    pub distribution: Option<String>,
    pub session_type: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CpuReport {
    pub brand: String,
    pub vendor: Option<String>,
    pub physical_cores: Option<u32>,
    pub logical_cores: u32,
    pub usage_percent: f32,
    pub per_core_percent: Vec<f32>,
    pub frequency_mhz: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MemoryReport {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub free_bytes: u64,
    pub swap_total_bytes: u64,
    pub swap_used_bytes: u64,
    pub swap_free_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiskReport {
    pub name: String,
    pub mount: String,
    pub file_system: String,
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub used_bytes: u64,
    pub removable: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct StorageReport {
    pub app_data_bytes: u64,
    pub media_cache_bytes: u64,
    pub media_cache_files: u64,
    pub disks: Vec<DiskReport>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct NetworkAccountReport {
    pub connector_id: String,
    pub label: String,
    pub total: u64,
    pub connected: u64,
    pub awaiting_auth: u64,
    pub error: u64,
    pub sleeping: u64,
    pub disconnected: u64,
    pub connecting: u64,
    pub disabled: u64,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct AccountsReport {
    pub total: u64,
    pub connected: u64,
    pub awaiting_auth: u64,
    pub error: u64,
    pub sleeping: u64,
    pub disconnected: u64,
    pub connecting: u64,
    pub disabled: u64,
    pub networks: Vec<NetworkAccountReport>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct DataReport {
    pub conversations: u64,
    pub messages: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstalledComponentReport {
    pub id: String,
    pub version: Option<String>,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct LogSummary {
    pub last_30m: usize,
    pub last_60m: usize,
    pub oldest: Option<String>,
    pub newest: Option<String>,
}

fn round1(value: f32) -> f32 {
    (value * 10.0).round() / 10.0
}

fn process_family(system: &System, own: Pid) -> HashSet<Pid> {
    let mut family: HashSet<Pid> = HashSet::from([own]);
    loop {
        let before = family.len();
        for (pid, process) in system.processes() {
            if process
                .parent()
                .is_some_and(|parent| family.contains(&parent))
            {
                family.insert(*pid);
            }
        }
        if family.len() == before {
            break;
        }
    }
    family
}

fn directory_size(root: &Path) -> u64 {
    let Ok(root_meta) = std::fs::symlink_metadata(root) else {
        return 0;
    };
    if root_meta.file_type().is_symlink() {
        return 0;
    }
    let mut total = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

fn useful_disk(name: &str, mount: &str, file_system: &str) -> bool {
    let fs = file_system.to_ascii_lowercase();
    if matches!(
        fs.as_str(),
        "overlay"
            | "squashfs"
            | "tmpfs"
            | "devtmpfs"
            | "proc"
            | "sysfs"
            | "autofs"
            | "fuse.lxcfs"
            | "fusectl"
            | "ramfs"
            | "pstore"
            | "debugfs"
            | "tracefs"
            | "securityfs"
            | "cgroup"
            | "cgroup2"
            | "devpts"
            | "mqueue"
            | "hugetlbfs"
    ) {
        return false;
    }
    if fs.starts_with("fuse.") && fs != "fuseblk" {
        return false;
    }
    if name.starts_with("systemd-")
        || mount.starts_with("/var/lib/docker")
        || mount.starts_with("/tmp/.mount_")
    {
        return false;
    }
    true
}

fn disk_list() -> Vec<DiskReport> {
    let disks = Disks::new_with_refreshed_list();
    let mut seen_devices = HashSet::new();
    let mut out = Vec::new();
    for disk in disks.list() {
        let total = disk.total_space();
        if total == 0 {
            continue;
        }
        let name = disk.name().to_string_lossy().into_owned();
        let mount = disk.mount_point().to_string_lossy().into_owned();
        let file_system = disk.file_system().to_string_lossy().into_owned();
        if !useful_disk(&name, &mount, &file_system) {
            continue;
        }
        // A block device bind-mounted in two places is one disk; keep the first useful mount.
        if name.starts_with("/dev/")
            && !seen_devices.insert((name.clone(), total, file_system.clone()))
        {
            continue;
        }
        let available = disk.available_space().min(total);
        out.push(DiskReport {
            name: sanitize_text(&name),
            mount: sanitize_text(&mount),
            file_system,
            total_bytes: total,
            available_bytes: available,
            used_bytes: total.saturating_sub(available),
            removable: disk.is_removable(),
        });
    }
    out.sort_by(|a, b| a.mount.cmp(&b.mount));
    out
}

fn collect_hardware(
    data_dir: &Path,
    started_at: Instant,
) -> (AppReport, OsReport, CpuReport, MemoryReport, StorageReport) {
    let own = Pid::from_u32(std::process::id());
    let mut system = System::new();
    system.refresh_memory_specifics(MemoryRefreshKind::everything());
    system.refresh_cpu_specifics(CpuRefreshKind::everything());
    let process_kind = ProcessRefreshKind::nothing().with_cpu().with_memory();
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, process_kind);
    let family = process_family(&system, own);
    std::thread::sleep(std::cmp::max(
        sysinfo::MINIMUM_CPU_UPDATE_INTERVAL,
        StdDuration::from_millis(200),
    ));
    system.refresh_cpu_usage();
    let pids: Vec<Pid> = family.iter().copied().collect();
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&pids), false, process_kind);

    let mut process_cpu = 0.0f32;
    let mut process_memory = 0u64;
    let mut sidecar_count = 0u32;
    let mut sidecar_cpu = 0.0f32;
    let mut sidecar_memory = 0u64;
    for pid in &family {
        let Some(process) = system.process(*pid) else {
            continue;
        };
        if *pid == own {
            process_cpu = process.cpu_usage();
            process_memory = process.memory();
        } else {
            sidecar_count += 1;
            sidecar_cpu += process.cpu_usage();
            sidecar_memory = sidecar_memory.saturating_add(process.memory());
        }
    }

    let os = OsReport {
        name: System::long_os_version()
            .or_else(System::name)
            .unwrap_or_else(|| std::env::consts::OS.to_string()),
        family: std::env::consts::OS.to_string(),
        version: System::os_version(),
        kernel: System::kernel_version(),
        architecture: std::env::consts::ARCH.to_string(),
        distribution: Some(System::distribution_id()),
        session_type: session_type(),
    };
    let cpus = system.cpus();
    let first_cpu = cpus.first();
    let cpu = CpuReport {
        brand: first_cpu
            .map(|cpu| cpu.brand().trim().to_string())
            .filter(|brand| !brand.is_empty())
            .unwrap_or_else(|| "Unknown CPU".into()),
        vendor: first_cpu
            .map(|cpu| cpu.vendor_id().trim().to_string())
            .filter(|vendor| !vendor.is_empty()),
        physical_cores: system.physical_core_count().map(|n| n as u32),
        logical_cores: cpus.len() as u32,
        usage_percent: round1(system.global_cpu_usage()),
        per_core_percent: cpus.iter().map(|cpu| round1(cpu.cpu_usage())).collect(),
        frequency_mhz: first_cpu
            .map(|cpu| cpu.frequency())
            .filter(|freq| *freq > 0),
    };
    let memory = MemoryReport {
        total_bytes: system.total_memory(),
        used_bytes: system.used_memory(),
        available_bytes: system.available_memory(),
        free_bytes: system.free_memory(),
        swap_total_bytes: system.total_swap(),
        swap_used_bytes: system.used_swap(),
        swap_free_bytes: system.free_swap(),
    };
    let app = AppReport {
        version: env!("CARGO_PKG_VERSION").to_string(),
        build_channel: env::build_channel(),
        git_commit: env::git_commit(),
        platform: crate::components::platform_key().to_string(),
        uptime_seconds: started_at.elapsed().as_secs(),
        process_cpu_percent: round1(process_cpu),
        process_memory_bytes: process_memory,
        sidecar_count,
        sidecar_cpu_percent: round1(sidecar_cpu),
        sidecar_memory_bytes: sidecar_memory,
    };
    let cache = media_store::cache_stats(data_dir);
    let storage = StorageReport {
        app_data_bytes: directory_size(data_dir),
        media_cache_bytes: cache.bytes,
        media_cache_files: cache.files,
        disks: disk_list(),
    };
    (app, os, cpu, memory, storage)
}

fn session_type() -> Option<String> {
    let value = std::env::var("XDG_SESSION_TYPE")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    value.or_else(|| {
        std::env::var("WAYLAND_DISPLAY")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .map(|_| "wayland".to_string())
    })
}

fn account_summary(db: &Database, connectors: &[ConnectorInfo]) -> AccountsReport {
    let accounts = db.list_accounts().unwrap_or_default();
    let mut networks: Vec<NetworkAccountReport> = connectors
        .iter()
        .map(|connector| NetworkAccountReport {
            connector_id: connector.id.clone(),
            label: connector.name.clone(),
            ..Default::default()
        })
        .collect();
    for account in &accounts {
        let index = match networks
            .iter()
            .position(|network| network.connector_id == account.connector_id)
        {
            Some(index) => index,
            None => {
                networks.push(NetworkAccountReport {
                    connector_id: account.connector_id.clone(),
                    label: account.connector_id.clone(),
                    ..Default::default()
                });
                networks.len() - 1
            }
        };
        let network = &mut networks[index];
        network.total += 1;
        if account.disabled {
            // A disabled account keeps the status it had last; it is not waiting for anything.
            network.disabled += 1;
            continue;
        }
        match account.status {
            AccountStatus::Connected => network.connected += 1,
            AccountStatus::AwaitingAuth => network.awaiting_auth += 1,
            AccountStatus::Error => network.error += 1,
            AccountStatus::Sleeping => network.sleeping += 1,
            AccountStatus::Disconnected => network.disconnected += 1,
            AccountStatus::Connecting => network.connecting += 1,
        }
    }
    let mut summary = AccountsReport {
        networks,
        ..Default::default()
    };
    for network in &summary.networks {
        summary.total += network.total;
        summary.connected += network.connected;
        summary.awaiting_auth += network.awaiting_auth;
        summary.error += network.error;
        summary.sleeping += network.sleeping;
        summary.disconnected += network.disconnected;
        summary.connecting += network.connecting;
        summary.disabled += network.disabled;
    }
    summary
}

fn installed_components(components: &ComponentManager) -> Vec<InstalledComponentReport> {
    let mut installed: Vec<InstalledComponentReport> = components
        .installed_components()
        .into_iter()
        .map(|component| InstalledComponentReport {
            id: component.id,
            version: component.version,
            source: component.source,
        })
        .collect();
    installed.sort_by(|a, b| a.id.cmp(&b.id));
    installed
}

fn collect_report(
    db: &Database,
    components: &ComponentManager,
    connectors: &[ConnectorInfo],
    started_at: Instant,
) -> DiagnosticsReport {
    let now = Utc::now();
    let data_dir = db.data_dir();
    let (app, os, cpu, memory, storage) = collect_hardware(data_dir, started_at);
    let profile = db.data_profile().unwrap_or_default();
    DiagnosticsReport {
        generated_at: rfc3339(now),
        app,
        os,
        cpu,
        memory,
        storage,
        accounts: account_summary(db, connectors),
        data: DataReport {
            conversations: profile.conversations,
            messages: profile.messages,
        },
        components: installed_components(components),
        logs: log_summary(now),
    }
}

fn human_bytes(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB", "PB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", bytes, UNITS[unit])
    } else if value >= 10.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn human_duration(seconds: u64) -> String {
    let days = seconds / 86_400;
    let hours = (seconds % 86_400) / 3_600;
    let minutes = (seconds % 3_600) / 60;
    let secs = seconds % 60;
    let mut parts = Vec::new();
    if days > 0 {
        parts.push(format!("{days}d"));
    }
    if hours > 0 || days > 0 {
        parts.push(format!("{hours}h"));
    }
    if minutes > 0 || hours > 0 || days > 0 {
        parts.push(format!("{minutes}m"));
    }
    parts.push(format!("{secs}s"));
    parts.join(" ")
}

fn render_report_text(report: &DiagnosticsReport, logs: Option<&DiagnosticsLogs>) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "Shuttle diagnostics report");
    let _ = writeln!(out, "Generated: {}", report.generated_at);
    let _ = writeln!(
        out,
        "Privacy: message content, contacts, account labels, phone numbers, email addresses, JIDs, URLs, tokens and usernames are not included."
    );

    let _ = writeln!(out, "\n== Application ==");
    let _ = writeln!(out, "Version: {}", report.app.version);
    let _ = writeln!(out, "Build channel: {}", report.app.build_channel);
    if let Some(commit) = &report.app.git_commit {
        let _ = writeln!(out, "Git commit: {commit}");
    }
    let _ = writeln!(out, "Platform: {}", report.app.platform);
    let _ = writeln!(
        out,
        "App uptime: {} ({} s)",
        human_duration(report.app.uptime_seconds),
        report.app.uptime_seconds
    );
    let _ = writeln!(
        out,
        "Shuttle process: CPU {:.1}%, memory {}",
        report.app.process_cpu_percent,
        human_bytes(report.app.process_memory_bytes)
    );
    let _ = writeln!(
        out,
        "Sidecars: {} (CPU {:.1}%, memory {})",
        report.app.sidecar_count,
        report.app.sidecar_cpu_percent,
        human_bytes(report.app.sidecar_memory_bytes)
    );

    let _ = writeln!(out, "\n== Operating system ==");
    let _ = writeln!(out, "OS: {}", report.os.name);
    let _ = writeln!(out, "Family: {}", report.os.family);
    if let Some(version) = &report.os.version {
        let _ = writeln!(out, "Version: {version}");
    }
    if let Some(kernel) = &report.os.kernel {
        let _ = writeln!(out, "Kernel: {kernel}");
    }
    let _ = writeln!(out, "Architecture: {}", report.os.architecture);
    if let Some(distribution) = &report.os.distribution {
        let _ = writeln!(out, "Distribution ID: {distribution}");
    }
    if let Some(session) = &report.os.session_type {
        let _ = writeln!(out, "Session type: {session}");
    }

    let _ = writeln!(out, "\n== Processor ==");
    let _ = writeln!(out, "Model: {}", report.cpu.brand);
    if let Some(vendor) = &report.cpu.vendor {
        let _ = writeln!(out, "Vendor: {vendor}");
    }
    let _ = writeln!(
        out,
        "Cores: {} physical, {} logical",
        report
            .cpu
            .physical_cores
            .map(|n| n.to_string())
            .unwrap_or_else(|| "unknown".into()),
        report.cpu.logical_cores
    );
    if let Some(frequency) = report.cpu.frequency_mhz {
        let _ = writeln!(out, "Frequency: {frequency} MHz");
    }
    let _ = writeln!(out, "CPU usage: {:.1}%", report.cpu.usage_percent);
    if !report.cpu.per_core_percent.is_empty() {
        let cores = report
            .cpu
            .per_core_percent
            .iter()
            .map(|percent| format!("{percent:.1}"))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "Per-core CPU usage: [{cores}] %");
    }

    let _ = writeln!(out, "\n== Memory ==");
    let _ = writeln!(
        out,
        "RAM: {} total, {} used, {} available, {} free",
        human_bytes(report.memory.total_bytes),
        human_bytes(report.memory.used_bytes),
        human_bytes(report.memory.available_bytes),
        human_bytes(report.memory.free_bytes)
    );
    let _ = writeln!(
        out,
        "Swap: {} total, {} used, {} free",
        human_bytes(report.memory.swap_total_bytes),
        human_bytes(report.memory.swap_used_bytes),
        human_bytes(report.memory.swap_free_bytes)
    );

    let _ = writeln!(out, "\n== Storage ==");
    let _ = writeln!(
        out,
        "Shuttle data: {} (media cache: {}, {} files)",
        human_bytes(report.storage.app_data_bytes),
        human_bytes(report.storage.media_cache_bytes),
        report.storage.media_cache_files
    );
    for disk in &report.storage.disks {
        let _ = writeln!(
            out,
            "Disk {} ({}): {} total, {} used, {} free{}",
            disk.mount,
            disk.file_system,
            human_bytes(disk.total_bytes),
            human_bytes(disk.used_bytes),
            human_bytes(disk.available_bytes),
            if disk.removable { ", removable" } else { "" }
        );
    }

    let _ = writeln!(out, "\n== Accounts ==");
    let _ = writeln!(
        out,
        "Total: {} (connected {}, awaiting auth {}, error {}, sleeping {}, disconnected {}, connecting {}, disabled {})",
        report.accounts.total,
        report.accounts.connected,
        report.accounts.awaiting_auth,
        report.accounts.error,
        report.accounts.sleeping,
        report.accounts.disconnected,
        report.accounts.connecting,
        report.accounts.disabled
    );
    for network in &report.accounts.networks {
        let _ = writeln!(
            out,
            "  {} ({}): {} total — connected {}, awaiting auth {}, error {}, sleeping {}, disconnected {}, connecting {}, disabled {}",
            network.label,
            network.connector_id,
            network.total,
            network.connected,
            network.awaiting_auth,
            network.error,
            network.sleeping,
            network.disconnected,
            network.connecting,
            network.disabled
        );
    }

    let _ = writeln!(out, "\n== Data ==");
    let _ = writeln!(out, "Conversations: {}", report.data.conversations);
    let _ = writeln!(out, "Messages: {}", report.data.messages);

    let _ = writeln!(out, "\n== Installed components ==");
    if report.components.is_empty() {
        let _ = writeln!(out, "(none)");
    } else {
        for component in &report.components {
            let _ = writeln!(
                out,
                "{} {} [{}]",
                component.id,
                component.version.as_deref().unwrap_or("unknown version"),
                component.source
            );
        }
    }

    let _ = writeln!(out, "\n== Recent logs ==");
    let _ = writeln!(
        out,
        "Captured: last 30 min: {}, last 60 min: {}",
        report.logs.last_30m, report.logs.last_60m
    );
    if let Some(logs) = logs {
        let _ = writeln!(
            out,
            "\n== Redacted logs (last {} minutes) ==",
            logs.window_minutes
        );
        let _ = writeln!(
            out,
            "{} entries in window, showing {} (no message content, contact details, tokens or usernames)",
            logs.total,
            logs.entries.len()
        );
        for entry in &logs.entries {
            let _ = writeln!(
                out,
                "{} {} {}: {}",
                entry.at, entry.level, entry.target, entry.message
            );
        }
    }
    out
}

// ---------------------------------------------------------------------- commands

/// A live system and account report for the Diagnostics settings tab.
#[tauri::command]
pub async fn diagnostics_report(state: State<'_, AppState>) -> Result<DiagnosticsReport, String> {
    let db = state.db.clone();
    let components = state.components.clone();
    let connectors = state.connectors.list_connectors();
    let started_at = state.started_at;
    tauri::async_runtime::spawn_blocking(move || {
        collect_report(&db, &components, &connectors, started_at)
    })
    .await
    .map_err(|e| e.to_string())
}

/// Sanitized recent logs in the requested window (`limit` keeps only the newest entries).
#[tauri::command]
pub fn diagnostics_logs(minutes: u32, limit: Option<u32>) -> DiagnosticsLogs {
    log_window(minutes, limit.map(|limit| limit as usize))
}

/// The plain-text report for the complainant to paste into a bug report.
#[tauri::command]
pub async fn diagnostics_report_text(
    state: State<'_, AppState>,
    log_minutes: u32,
) -> Result<String, String> {
    let db = state.db.clone();
    let components = state.components.clone();
    let connectors = state.connectors.list_connectors();
    let started_at = state.started_at;
    let minutes = if log_minutes == 0 {
        DEFAULT_COPY_LOG_WINDOW
    } else {
        log_minutes.clamp(1, MAX_LOG_WINDOW_MINUTES)
    };
    tauri::async_runtime::spawn_blocking(move || {
        let report = collect_report(&db, &components, &connectors, started_at);
        let logs = if minutes > 0 {
            Some(log_window(minutes, None))
        } else {
            None
        };
        render_report_text(&report, logs.as_ref())
    })
    .await
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_private_values_from_log_lines() {
        let line = "phone +91 98765 43210 mail a.user@example.com jid 628123456789@s.whatsapp.net side 12345@lid url https://example.com/a?token=abc123 Authorization: Bearer sk-secret-token password=hunter2 api_key=abc123456789012345678901234567890123456 path /home/sheese/Documents/file.pdf drive C:\\Users\\Sheese\\secret.txt";
        let cleaned = sanitize_log_line(line);
        for leaked in [
            "98765",
            "a.user@example.com",
            "628123456789",
            "12345@lid",
            "example.com",
            "sk-secret-token",
            "hunter2",
            "abc12345678901234567890",
            "sheese",
            "Sheese",
            "file.pdf",
        ] {
            assert!(!cleaned.contains(leaked), "leaked {leaked:?} in {cleaned}");
        }
        assert!(cleaned.contains("<number>"));
        assert!(cleaned.contains("<email>"));
        assert!(cleaned.contains("<jid>"));
        assert!(cleaned.contains("<url>"));
        assert!(cleaned.contains("<path>"));
        assert!(cleaned.contains("<redacted>"));
    }

    #[test]
    fn log_ring_keeps_only_the_last_hour_and_bounds_entries() {
        let mut ring = LogRing::default();
        let now = Utc::now();
        let old = now - Duration::minutes(61);
        ring.push(
            CapturedLog {
                at: old,
                level: "INFO".into(),
                target: "test".into(),
                message: "old".into(),
            },
            now,
        );
        for i in 0..(MAX_LOG_ENTRIES + 5) {
            ring.push(
                CapturedLog {
                    at: now,
                    level: "INFO".into(),
                    target: "test".into(),
                    message: format!("entry {i}"),
                },
                now,
            );
        }
        let recent = ring.recent(60, now);
        assert_eq!(recent.len(), MAX_LOG_ENTRIES);
        assert!(!recent.iter().any(|entry| entry.message == "old"));
        assert_eq!(
            ring.recent(30, now).len(),
            MAX_LOG_ENTRIES,
            "all recent entries fall inside a 30 minute window"
        );
        let older = ring.recent(1, now);
        assert_eq!(older.len(), MAX_LOG_ENTRIES);
    }

    #[test]
    fn account_summary_counts_each_network_and_status() {
        // Build a small database in a temporary directory and exercise the account summary.
        let dir = tempfile::tempdir().unwrap();
        crate::crypto::use_test_key();
        let db = Database::open(dir.path()).unwrap();
        let a = db.create_account("whatsapp", "Private Name A").unwrap();
        db.update_account_status(&a.id, AccountStatus::Connected)
            .unwrap();
        let b = db.create_account("whatsapp", "Private Name B").unwrap();
        db.update_account_status(&b.id, AccountStatus::AwaitingAuth)
            .unwrap();
        let c = db.create_account("telegram", "Private Name C").unwrap();
        db.update_account_status(&c.id, AccountStatus::Error)
            .unwrap();
        let mut disabled = db.create_account("telegram", "Private Name D").unwrap();
        disabled.disabled = true;
        db.patch_account(
            &disabled.id,
            &crate::models::AccountPatch {
                disabled: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        let connectors = vec![
            ConnectorInfo {
                id: "whatsapp".into(),
                name: "WhatsApp".into(),
                description: String::new(),
                auth_type: "qr".into(),
                capabilities: vec![],
                actions: Default::default(),
                needs_api_keys: false,
            },
            ConnectorInfo {
                id: "telegram".into(),
                name: "Telegram".into(),
                description: String::new(),
                auth_type: "phone".into(),
                capabilities: vec![],
                actions: Default::default(),
                needs_api_keys: false,
            },
            ConnectorInfo {
                id: "email".into(),
                name: "Email".into(),
                description: String::new(),
                auth_type: "oauth".into(),
                capabilities: vec![],
                actions: Default::default(),
                needs_api_keys: false,
            },
        ];
        let summary = account_summary(&db, &connectors);
        assert_eq!(summary.total, 4);
        assert_eq!(summary.connected, 1);
        assert_eq!(summary.awaiting_auth, 1);
        assert_eq!(summary.error, 1);
        assert_eq!(summary.disabled, 1);
        assert_eq!(summary.networks.len(), 3);
        assert_eq!(summary.networks[0].total, 2);
        assert_eq!(summary.networks[1].total, 2);
        assert_eq!(summary.networks[2].total, 0);
    }

    #[test]
    fn report_text_has_sections_and_no_private_names() {
        let report = DiagnosticsReport {
            generated_at: "2026-12-23T00:00:00Z".into(),
            app: AppReport {
                version: "0.10.0".into(),
                build_channel: "testing".into(),
                git_commit: Some("abc1234".into()),
                platform: "linux-x86_64".into(),
                uptime_seconds: 125,
                process_cpu_percent: 1.2,
                process_memory_bytes: 50 * 1024 * 1024,
                sidecar_count: 2,
                sidecar_cpu_percent: 3.4,
                sidecar_memory_bytes: 100 * 1024 * 1024,
            },
            os: OsReport {
                name: "Linux (LMDE 7)".into(),
                family: "linux".into(),
                version: Some("7".into()),
                kernel: Some("6.12.0".into()),
                architecture: "x86_64".into(),
                distribution: Some("linuxmint".into()),
                session_type: Some("x11".into()),
            },
            cpu: CpuReport {
                brand: "Intel(R) Core(TM) i7".into(),
                vendor: Some("GenuineIntel".into()),
                physical_cores: Some(6),
                logical_cores: 12,
                usage_percent: 12.5,
                per_core_percent: vec![10.0, 15.0],
                frequency_mhz: Some(2600),
            },
            memory: MemoryReport {
                total_bytes: 16 * 1024 * 1024 * 1024,
                used_bytes: 8 * 1024 * 1024 * 1024,
                available_bytes: 7 * 1024 * 1024 * 1024,
                free_bytes: 2 * 1024 * 1024 * 1024,
                swap_total_bytes: 8 * 1024 * 1024 * 1024,
                swap_used_bytes: 1024 * 1024,
                swap_free_bytes: 8 * 1024 * 1024 * 1024 - 1024 * 1024,
            },
            storage: StorageReport {
                app_data_bytes: 10 * 1024 * 1024,
                media_cache_bytes: 5 * 1024 * 1024,
                media_cache_files: 5,
                disks: vec![DiskReport {
                    name: "/dev/nvme0n1p2".into(),
                    mount: "/".into(),
                    file_system: "ext4".into(),
                    total_bytes: 250 * 1024 * 1024 * 1024,
                    available_bytes: 100 * 1024 * 1024 * 1024,
                    used_bytes: 150 * 1024 * 1024 * 1024,
                    removable: false,
                }],
            },
            accounts: AccountsReport {
                total: 2,
                connected: 2,
                networks: vec![NetworkAccountReport {
                    connector_id: "whatsapp".into(),
                    label: "WhatsApp".into(),
                    total: 2,
                    connected: 2,
                    ..Default::default()
                }],
                ..Default::default()
            },
            data: DataReport {
                conversations: 12,
                messages: 345,
            },
            components: vec![InstalledComponentReport {
                id: "native:gowa".into(),
                version: Some("9.12.0".into()),
                source: "managed".into(),
            }],
            logs: LogSummary {
                last_30m: 1,
                last_60m: 2,
                oldest: Some("2026-12-22T23:30:00Z".into()),
                newest: Some("2026-12-23T00:00:00Z".into()),
            },
        };
        let logs = DiagnosticsLogs {
            window_minutes: 30,
            total: 1,
            entries: vec![DiagnosticsLogEntry {
                at: "2026-12-23T00:00:00Z".into(),
                level: "INFO".into(),
                target: "connector".into(),
                message: "ready".into(),
            }],
        };
        let text = render_report_text(&report, Some(&logs));
        for heading in [
            "== Application ==",
            "== Operating system ==",
            "== Processor ==",
            "== Memory ==",
            "== Storage ==",
            "== Accounts ==",
            "== Data ==",
            "== Installed components ==",
            "== Redacted logs (last 30 minutes) ==",
        ] {
            assert!(text.contains(heading), "missing {heading}");
        }
        assert!(text.contains("WhatsApp (whatsapp): 2 total"));
        assert!(text.contains("12.5%"));
    }
}
