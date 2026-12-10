//! Monitoring: one SSH call per server returns the server's CPU, memory and
//! disk plus every container's state and usage. Readings are stored at most
//! once a minute per server so the monitoring page can draw 24-hour trends.

use crate::config::project::load_project;
use crate::db::{Db, Sample, SamplePoint};
use crate::ssh;
use chrono::{DateTime, Utc};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;
use tauri::State;

/// Minimum gap between stored readings for one server.
const RECORD_EVERY: chrono::Duration = chrono::Duration::seconds(55);

/// When each server's readings were last stored (key: `user@host`).
#[derive(Default)]
pub struct MonitorState {
    last_recorded: Mutex<HashMap<String, DateTime<Utc>>>,
}

#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct ContainerStat {
    pub name: String,
    /// `com.docker.compose.project`, when compose started it.
    pub project: Option<String>,
    /// `com.docker.compose.service`.
    pub service: Option<String>,
    pub state: String,
    pub status: String,
    pub health: Option<String>,
    pub cpu_pct: Option<f64>,
    pub mem_bytes: Option<f64>,
    pub mem_limit_bytes: Option<f64>,
    pub mem_pct: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct ServerSnapshot {
    /// `user@host` — the key for this server's history.
    pub server: String,
    pub at: String,
    pub cpu_pct: Option<f64>,
    pub cores: Option<u32>,
    pub load1: Option<f64>,
    pub mem_total_bytes: Option<f64>,
    pub mem_used_bytes: Option<f64>,
    pub disk_total_bytes: Option<f64>,
    pub disk_used_bytes: Option<f64>,
    pub uptime_secs: Option<f64>,
    /// False when the docker commands failed (not installed, no permission).
    pub docker_ok: bool,
    pub containers: Vec<ContainerStat>,
}

impl ServerSnapshot {
    pub fn mem_pct(&self) -> Option<f64> {
        pct(self.mem_used_bytes?, self.mem_total_bytes?)
    }
    pub fn disk_pct(&self) -> Option<f64> {
        pct(self.disk_used_bytes?, self.disk_total_bytes?)
    }
}

fn pct(used: f64, total: f64) -> Option<f64> {
    (total > 0.0).then(|| used / total * 100.0)
}

/// Runs on the server. Every section is optional: a missing tool leaves its
/// section empty instead of failing the whole reading.
const SCRIPT: &str = r#"
echo '@@cpu'; head -1 /proc/stat 2>/dev/null; sleep 1; head -1 /proc/stat 2>/dev/null
echo '@@nproc'; nproc 2>/dev/null
echo '@@load'; cat /proc/loadavg 2>/dev/null
echo '@@mem'; grep -E '^(MemTotal|MemAvailable):' /proc/meminfo 2>/dev/null
echo '@@disk'; df -P -B1 / 2>/dev/null | tail -1
echo '@@uptime'; cat /proc/uptime 2>/dev/null
echo '@@ps'; docker ps -a --no-trunc --format '{{json .}}' 2>/dev/null; echo "@@ps_rc $?"
echo '@@stats'; docker stats --no-stream --no-trunc --format '{{json .}}' 2>/dev/null
echo '@@end'
"#;

#[derive(Deserialize)]
struct PsRow {
    #[serde(rename = "Names")] names: String,
    #[serde(rename = "State", default)] state: String,
    #[serde(rename = "Status", default)] status: String,
    #[serde(rename = "Labels", default)] labels: String,
}

#[derive(Deserialize)]
struct StatsRow {
    #[serde(rename = "Name", default)] name: String,
    #[serde(rename = "CPUPerc", default)] cpu: String,
    #[serde(rename = "MemUsage", default)] mem_usage: String,
    #[serde(rename = "MemPerc", default)] mem_perc: String,
}

fn label(labels: &str, key: &str) -> Option<String> {
    labels
        .split(',')
        .find_map(|kv| kv.strip_prefix(key).and_then(|rest| rest.strip_prefix('=')))
        .map(str::to_string)
}

fn health_of(status: &str) -> Option<String> {
    let s = status.to_lowercase();
    if s.contains("(healthy)") { Some("healthy".into()) }
    else if s.contains("(unhealthy)") { Some("unhealthy".into()) }
    else if s.contains("health: starting") { Some("starting".into()) }
    else { None }
}

/// "12.5%" → 12.5
fn parse_pct(s: &str) -> Option<f64> {
    s.trim().trim_end_matches('%').trim().parse().ok()
}

/// Docker's sizes: "123.4MiB", "1.944GiB", "512kB", "0B".
fn parse_size(s: &str) -> Option<f64> {
    let s = s.trim();
    let split = s.find(|c: char| c.is_ascii_alphabetic())?;
    let (num, unit) = s.split_at(split);
    let n: f64 = num.trim().parse().ok()?;
    let mult = match unit.trim() {
        "B" => 1.0,
        "kB" | "KB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        "KiB" => 1024.0,
        "MiB" => 1024.0 * 1024.0,
        "GiB" => 1024.0 * 1024.0 * 1024.0,
        "TiB" => 1024.0f64.powi(4),
        _ => return None,
    };
    Some(n * mult)
}

/// CPU busy % from two `/proc/stat` "cpu" lines a second apart.
fn cpu_busy(a: &str, b: &str) -> Option<f64> {
    fn fields(l: &str) -> Option<Vec<f64>> {
        let mut it = l.split_whitespace();
        if it.next()? != "cpu" { return None; }
        let v: Vec<f64> = it.filter_map(|x| x.parse().ok()).collect();
        (v.len() >= 4).then_some(v)
    }
    let (x, y) = (fields(a)?, fields(b)?);
    let idle = |v: &[f64]| v[3] + v.get(4).copied().unwrap_or(0.0); // idle + iowait
    let total_d: f64 = y.iter().sum::<f64>() - x.iter().sum::<f64>();
    if total_d <= 0.0 { return None; }
    let idle_d = idle(&y) - idle(&x);
    Some(((total_d - idle_d) / total_d * 100.0).clamp(0.0, 100.0))
}

pub fn parse_snapshot(server: &str, at: DateTime<Utc>, out: &str) -> ServerSnapshot {
    let mut sections: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut current = "";
    let mut ps_rc: Option<i32> = None;
    for line in out.lines() {
        if let Some(rc) = line.strip_prefix("@@ps_rc ") {
            ps_rc = rc.trim().parse().ok();
            continue;
        }
        if let Some(name) = line.strip_prefix("@@") {
            current = match name.trim() {
                n @ ("cpu" | "nproc" | "load" | "mem" | "disk" | "uptime" | "ps" | "stats") => n,
                _ => "",
            };
            continue;
        }
        if !current.is_empty() && !line.trim().is_empty() {
            sections.entry(current).or_default().push(line);
        }
    }
    let sec = |k: &str| sections.get(k).cloned().unwrap_or_default();

    let cpu = sec("cpu");
    let cpu_pct = if cpu.len() >= 2 { cpu_busy(cpu[0], cpu[1]) } else { None };
    let cores = sec("nproc").first().and_then(|l| l.trim().parse().ok());
    let load1 = sec("load").first().and_then(|l| l.split_whitespace().next()?.parse().ok());

    let mut mem_total = None;
    let mut mem_avail = None;
    for l in sec("mem") {
        let mut it = l.split_whitespace();
        let (k, v) = (it.next(), it.next().and_then(|v| v.parse::<f64>().ok()));
        match k {
            Some("MemTotal:") => mem_total = v.map(|kb| kb * 1024.0),
            Some("MemAvailable:") => mem_avail = v.map(|kb| kb * 1024.0),
            _ => {}
        }
    }
    let mem_used = match (mem_total, mem_avail) {
        (Some(t), Some(a)) => Some((t - a).max(0.0)),
        _ => None,
    };

    // df -P: Filesystem 1-blocks Used Available Capacity Mounted
    let (disk_total, disk_used) = sec("disk")
        .first()
        .map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            (f.get(1).and_then(|v| v.parse().ok()), f.get(2).and_then(|v| v.parse().ok()))
        })
        .unwrap_or((None, None));
    let uptime_secs = sec("uptime").first().and_then(|l| l.split_whitespace().next()?.parse().ok());

    let stats: HashMap<String, StatsRow> = sec("stats")
        .into_iter()
        .filter_map(|l| serde_json::from_str::<StatsRow>(l.trim()).ok())
        .map(|r| (r.name.clone(), r))
        .collect();

    let mut containers: Vec<ContainerStat> = sec("ps")
        .into_iter()
        .filter_map(|l| serde_json::from_str::<PsRow>(l.trim()).ok())
        .map(|r| {
            let st = stats.get(&r.names);
            let (mem_bytes, mem_limit) = st
                .and_then(|s| s.mem_usage.split_once('/'))
                .map(|(u, l)| (parse_size(u), parse_size(l)))
                .unwrap_or((None, None));
            ContainerStat {
                project: label(&r.labels, "com.docker.compose.project"),
                service: label(&r.labels, "com.docker.compose.service"),
                health: health_of(&r.status),
                cpu_pct: st.and_then(|s| parse_pct(&s.cpu)),
                mem_pct: st.and_then(|s| parse_pct(&s.mem_perc)),
                mem_bytes,
                mem_limit_bytes: mem_limit,
                state: r.state,
                status: r.status,
                name: r.names,
            }
        })
        .collect();
    containers.sort_by(|a, b| a.name.cmp(&b.name));

    ServerSnapshot {
        server: server.to_string(),
        at: at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        cpu_pct,
        cores,
        load1,
        mem_total_bytes: mem_total,
        mem_used_bytes: mem_used,
        disk_total_bytes: disk_total,
        disk_used_bytes: disk_used,
        uptime_secs,
        docker_ok: ps_rc == Some(0),
        containers,
    }
}

fn samples_of(s: &ServerSnapshot) -> Vec<Sample> {
    let mut out = vec![Sample {
        container: String::new(),
        cpu_pct: s.cpu_pct,
        mem_pct: s.mem_pct(),
        mem_bytes: s.mem_used_bytes,
        disk_pct: s.disk_pct(),
    }];
    out.extend(s.containers.iter().filter(|c| c.state == "running").map(|c| Sample {
        container: c.name.clone(),
        cpu_pct: c.cpu_pct,
        mem_pct: c.mem_pct,
        mem_bytes: c.mem_bytes,
        disk_pct: None,
    }));
    out
}

/// Take one reading of the server behind `env`, and store it if the last
/// stored reading for that server is a minute old.
#[tauri::command]
pub async fn monitor_server(
    db: State<'_, Db>,
    state: State<'_, MonitorState>,
    project_path: String,
    env: String,
) -> Result<ServerSnapshot, String> {
    let proj = load_project(&PathBuf::from(&project_path)).map_err(|e| format!("{:#}", e))?;
    let environment = proj.remotes.into_iter().find(|e| e.name == env)
        .ok_or_else(|| format!("environment '{}' not found", env))?;
    let server = format!("{}@{}", environment.ssh_user, environment.ssh_host);
    let opts = ssh::SshOpts { connect_timeout: Some(6), ..Default::default() };
    let out = ssh::exec_opts(&environment.ssh_user, &environment.ssh_host, &opts, SCRIPT, Duration::from_secs(25))
        .await
        .map_err(|e| format!("{:#}", e))?;
    let now = Utc::now();
    let snap = parse_snapshot(&server, now, &out);

    let due = {
        let mut last = state.last_recorded.lock();
        let due = last.get(&server).map_or(true, |t| now - *t >= RECORD_EVERY);
        if due { last.insert(server.clone(), now); }
        due
    };
    if due {
        if let Err(e) = db.record_samples(now, &server, &samples_of(&snap)) {
            tracing::warn!("couldn't store monitoring samples for {}: {:#}", server, e);
        }
    }
    Ok(snap)
}

/// Stored readings for a server (`container` empty) or one of its containers,
/// for the last `hours` hours (at most 24).
#[tauri::command]
pub fn monitor_history(
    db: State<'_, Db>,
    server: String,
    container: Option<String>,
    hours: Option<u32>,
) -> Result<Vec<SamplePoint>, String> {
    let hours = hours.unwrap_or(24).clamp(1, 24);
    let since = Utc::now() - chrono::Duration::hours(hours as i64);
    db.samples(&server, container.as_deref().unwrap_or(""), since)
        .map_err(|e| format!("{:#}", e))
}

/// Alert the user about a monitoring change. When Bishop is the window in
/// front this does nothing and returns false, so the page shows its own
/// message instead; otherwise it posts a macOS notification and returns true.
///
/// `target` is where the notification leads (opaque to Rust: the page knows
/// what it means). macOS gives no reliable click callback for these
/// notifications, but clicking one brings Bishop to the front, so the next
/// time Bishop becomes active (see [`on_app_activated`]) the page is sent
/// there.
#[tauri::command]
pub fn monitor_alert(app: tauri::AppHandle, title: String, body: String, target: Option<serde_json::Value>) -> bool {
    use tauri::Manager;
    use tauri_plugin_notification::NotificationExt;
    let in_front = app
        .get_webview_window("main")
        .map(|w| matches!((w.is_visible(), w.is_focused()), (Ok(true), Ok(true))))
        .unwrap_or(false);
    if in_front {
        return false;
    }
    // Keep it short: macOS truncates long notification text anyway.
    let clip = |s: &str, n: usize| if s.chars().count() > n { format!("{}…", s.chars().take(n).collect::<String>()) } else { s.to_string() };
    if let Err(e) = app.notification().builder().title(clip(&title, 80)).body(clip(&body, 200)).show() {
        tracing::warn!("monitoring notification failed: {}", e);
        return false;
    }
    if let Some(target) = target {
        *PENDING_OPEN.lock() = Some((std::time::Instant::now(), target));
    }
    true
}

/// The latest notification's target, until Bishop is next brought forward.
static PENDING_OPEN: Mutex<Option<(std::time::Instant, serde_json::Value)>> = Mutex::new(None);

/// Coming back within this long after a notification opens what it was about;
/// later than that, it's probably no longer what the user came for.
const OPEN_WITHIN: Duration = Duration::from_secs(30 * 60);

/// Bishop became the active app. If a notification was posted since it was
/// last in front, show the window and tell the page to open its subject.
pub fn on_app_activated(app: &tauri::AppHandle) {
    use tauri::Emitter;
    let pending = PENDING_OPEN.lock().take();
    tracing::debug!(pending = pending.is_some(), "Bishop became active");
    let Some((at, target)) = pending else { return };
    if at.elapsed() > OPEN_WITHIN {
        return;
    }
    crate::tray::show_window(app);
    if let Err(e) = app.emit("monitor:open-alert", target) {
        tracing::warn!("couldn't open the alert's subject: {}", e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUT: &str = r#"@@cpu
cpu  100 0 100 800 0 0 0 0 0 0
cpu  150 0 150 850 0 0 0 0 0 0
@@nproc
2
@@load
0.52 0.40 0.31 1/123 4567
@@mem
MemTotal:        4000000 kB
MemAvailable:    1000000 kB
@@disk
/dev/vda1 50000000000 40000000000 10000000000 80% /
@@uptime
86400.5 170000.1
@@ps
{"Names":"web-app-1","State":"running","Status":"Up 2 hours (healthy)","Labels":"com.docker.compose.project=web,com.docker.compose.service=app"}
{"Names":"web-worker-1","State":"exited","Status":"Exited (1) 5 minutes ago","Labels":"com.docker.compose.project=web,com.docker.compose.service=worker"}
@@ps_rc 0
@@stats
{"Name":"web-app-1","CPUPerc":"12.50%","MemUsage":"256MiB / 1GiB","MemPerc":"25.00%"}
@@end
"#;

    #[test]
    fn parses_a_full_reading() {
        let s = parse_snapshot("u@h", Utc::now(), OUT);
        assert_eq!(s.cpu_pct.map(|v| v.round()), Some(67.0)); // 100 busy of 150 ticks
        assert_eq!(s.cores, Some(2));
        assert_eq!(s.load1, Some(0.52));
        assert_eq!(s.mem_pct().map(|v| v.round()), Some(75.0));
        assert_eq!(s.disk_pct().map(|v| v.round()), Some(80.0));
        assert_eq!(s.uptime_secs, Some(86400.5));
        assert!(s.docker_ok);
        assert_eq!(s.containers.len(), 2);
        let app = &s.containers[0];
        assert_eq!(app.project.as_deref(), Some("web"));
        assert_eq!(app.service.as_deref(), Some("app"));
        assert_eq!(app.health.as_deref(), Some("healthy"));
        assert_eq!(app.cpu_pct, Some(12.5));
        assert_eq!(app.mem_bytes, Some(256.0 * 1024.0 * 1024.0));
        assert_eq!(s.containers[1].state, "exited");
        assert_eq!(s.containers[1].cpu_pct, None);
        // Only running containers (and the server) are stored.
        assert_eq!(samples_of(&s).len(), 2);
    }

    #[test]
    fn missing_tools_leave_gaps_instead_of_failing() {
        let s = parse_snapshot("u@h", Utc::now(), "@@cpu\n@@nproc\n@@ps\n@@ps_rc 127\n@@stats\n@@end\n");
        assert_eq!(s.cpu_pct, None);
        assert_eq!(s.mem_pct(), None);
        assert!(!s.docker_ok);
        assert!(s.containers.is_empty());
    }

    /// Captured from a Debian 12 container that has no docker.
    const REAL_NO_DOCKER: &str = r#"@@cpu
cpu  1415080 0 327064 58607831 7814 0 63521 0 0 0
cpu  1415080 0 327067 58608624 7814 0 63521 0 0 0
@@nproc
8
@@load
0.00 0.09 0.14 1/261 10
@@mem
MemTotal:        8196280 kB
MemAvailable:    6876136 kB
@@disk
overlay        153545080832 30644051968 122901028864      20% /
@@uptime
76003.19 586086.33
@@ps
@@ps_rc 127
@@stats
@@end
"#;

    #[test]
    fn parses_real_debian_output_without_docker() {
        let s = parse_snapshot("u@h", Utc::now(), REAL_NO_DOCKER);
        assert_eq!(s.cores, Some(8));
        assert!(s.cpu_pct.is_some());
        assert_eq!(s.disk_pct().map(|v| v.round()), Some(20.0));
        assert!(s.mem_pct().is_some());
        assert!(!s.docker_ok, "exit 127 means docker is missing");
        assert!(s.containers.is_empty());
    }

    #[test]
    fn sizes() {
        assert_eq!(parse_size("0B"), Some(0.0));
        assert_eq!(parse_size("1.5GiB"), Some(1.5 * 1024.0 * 1024.0 * 1024.0));
        assert_eq!(parse_size("512kB"), Some(512_000.0));
        assert_eq!(parse_size("junk"), None);
    }
}
