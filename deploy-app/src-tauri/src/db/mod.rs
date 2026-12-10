//! SQLite-backed deploy history. Single connection guarded by a Mutex —
//! write throughput is trivial (one row per deploy) so contention is a non-issue.
//!
//! Schema lives in [`migrations`]; this module owns the runtime connection +
//! query helpers.

mod migrations;

use anyhow::Result;
use chrono::{DateTime, Utc};
use std::path::Path;
use std::time::Duration;
use parking_lot::Mutex;
use rusqlite::{params, Connection};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;

/// Sample times are compared as text, so they always use this one fixed,
/// sortable form: `2026-12-10T12:00:00Z`.
fn sample_time(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// One reading to store. `container` is "" for the server itself.
#[derive(Debug, Clone, Default)]
pub struct Sample {
    pub container: String,
    pub cpu_pct: Option<f64>,
    pub mem_pct: Option<f64>,
    pub mem_bytes: Option<f64>,
    pub disk_pct: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SamplePoint {
    pub at: String,
    pub cpu_pct: Option<f64>,
    pub mem_pct: Option<f64>,
    pub mem_bytes: Option<f64>,
    pub disk_pct: Option<f64>,
}

#[derive(Clone)]
pub struct Db {
    conn: Arc<Mutex<Connection>>,
}

fn db_path() -> Result<PathBuf> {
    Ok(crate::paths::config_dir()?.join("history.db"))
}

/// Result of opening the history DB at startup: always a usable `Db`, plus
/// a message for the user when something had to be worked around.
pub struct Opened {
    pub db: Db,
    pub warning: Option<String>,
}

fn open_at(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    migrations::run(&conn)?;
    Ok(conn)
}

/// Errors that say nothing about the file's contents (locked, disk full, no
/// permission…). Moving the DB aside wouldn't help with those.
fn is_environmental(e: &anyhow::Error) -> bool {
    use rusqlite::ErrorCode::*;
    e.chain().any(|c| match c.downcast_ref::<rusqlite::Error>() {
        Some(rusqlite::Error::SqliteFailure(f, _)) => matches!(
            f.code,
            DatabaseBusy | DatabaseLocked | CannotOpen | DiskFull | PermissionDenied
                | ReadOnly | SystemIoFailure | OutOfMemory
        ),
        _ => false,
    })
}

/// Move `path` (and its -wal/-shm files) to `<name>.corrupt-<ts>`.
fn move_aside(path: &Path) -> Result<PathBuf> {
    let ts = Utc::now().format("%Y%m%dT%H%M%S");
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let dest = path.with_file_name(format!("{}.corrupt-{}", name, ts));
    std::fs::rename(path, &dest)?;
    for ext in ["-wal", "-shm"] {
        let side = path.with_file_name(format!("{}{}", name, ext));
        if side.exists() {
            let _ = std::fs::rename(&side, dest.with_file_name(format!("{}.corrupt-{}{}", name, ts, ext)));
        }
    }
    Ok(dest)
}

impl Db {
    fn from_conn(conn: Connection) -> Self {
        Self { conn: Arc::new(Mutex::new(conn)) }
    }

    /// Open the history DB. If it's unreadable it is moved aside as
    /// `history.db.corrupt-<ts>` and a fresh one is created; if even that
    /// fails, history is kept in memory for this session. Never panics.
    pub fn open_or_recover() -> Opened {
        match db_path() {
            Ok(path) => Self::open_or_recover_at(&path),
            Err(e) => Self::in_memory(format!("Bishop couldn't find its data folder ({:#}).", e)),
        }
    }

    fn open_or_recover_at(path: &Path) -> Opened {
        let first = match open_at(path) {
            Ok(conn) => return Opened { db: Self::from_conn(conn), warning: None },
            Err(e) => e,
        };
        tracing::error!("history DB {} failed to open: {:#}", path.display(), first);
        if is_environmental(&first) || !path.exists() {
            return Self::in_memory(format!("The deploy history couldn't be opened ({:#}).", first));
        }
        let moved = match move_aside(path) {
            Ok(m) => m,
            Err(e) => {
                return Self::in_memory(format!(
                    "The deploy history couldn't be opened ({:#}) or moved aside ({}).",
                    first, e
                ))
            }
        };
        match open_at(path) {
            Ok(conn) => Opened {
                db: Self::from_conn(conn),
                warning: Some(format!(
                    "The deploy history couldn't be read ({:#}), so Bishop started a new one. \
                     The old file was kept as {}.",
                    first,
                    moved.display()
                )),
            },
            Err(e) => Self::in_memory(format!(
                "The deploy history couldn't be opened ({:#}); a new one couldn't be created either ({:#}). \
                 The old file was kept as {}.",
                first,
                e,
                moved.display()
            )),
        }
    }

    fn in_memory(reason: String) -> Opened {
        // An in-memory SQLite open only fails if allocation does.
        let conn = Connection::open_in_memory().expect("in-memory SQLite");
        if let Err(e) = migrations::run(&conn) {
            tracing::error!("in-memory history DB migrations failed: {:#}", e);
        }
        Opened {
            db: Self::from_conn(conn),
            warning: Some(format!("{} Deploys won't be saved to history until Bishop restarts.", reason)),
        }
    }

    /// Store one round of monitoring readings and drop anything older than
    /// 24 hours, in one transaction.
    pub fn record_samples(&self, at: DateTime<Utc>, server: &str, samples: &[Sample]) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        {
            let mut ins = tx.prepare_cached(
                "INSERT INTO metric_samples (at, server, container, cpu_pct, mem_pct, mem_bytes, disk_pct) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            let at_s = sample_time(at);
            for s in samples {
                ins.execute(params![at_s, server, s.container, s.cpu_pct, s.mem_pct, s.mem_bytes, s.disk_pct])?;
            }
        }
        let cutoff = sample_time(at - chrono::Duration::hours(24));
        tx.execute("DELETE FROM metric_samples WHERE at < ?1", params![cutoff])?;
        tx.commit()?;
        Ok(())
    }

    /// Readings for one server (container = "") or one container since `since`, oldest first.
    pub fn samples(&self, server: &str, container: &str, since: DateTime<Utc>) -> Result<Vec<SamplePoint>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT at, cpu_pct, mem_pct, mem_bytes, disk_pct FROM metric_samples \
             WHERE server = ?1 AND container = ?2 AND at >= ?3 ORDER BY at ASC",
        )?;
        let rows = stmt.query_map(params![server, container, sample_time(since)], |r| {
            Ok(SamplePoint {
                at: r.get(0)?,
                cpu_pct: r.get(1)?,
                mem_pct: r.get(2)?,
                mem_bytes: r.get(3)?,
                disk_pct: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Deploys still marked "running" at startup were cut off when the app
    /// last quit or crashed: mark them "interrupted".
    pub fn mark_interrupted(&self) -> Result<usize> {
        let conn = self.conn.lock();
        Ok(conn.execute(
            "UPDATE deploys SET status = 'interrupted', finished_at = COALESCE(finished_at, ?1) \
             WHERE status = 'running'",
            params![Utc::now().to_rfc3339()],
        )?)
    }

    pub fn insert_start(
        &self,
        project_path: &str,
        env: &str,
        started_at: DateTime<Utc>,
        actor_id: &str,
    ) -> Result<i64> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO deploys (project_path, env, started_at, status, actor_id) \
             VALUES (?1, ?2, ?3, 'running', ?4)",
            params![project_path, env, started_at.to_rfc3339(), actor_id],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn update_finish(
        &self,
        id: i64,
        finished_at: DateTime<Utc>,
        status: &str,
        exit_code: Option<i32>,
        log: &str,
    ) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE deploys SET finished_at = ?1, status = ?2, exit_code = ?3, log = ?4 WHERE id = ?5",
            params![finished_at.to_rfc3339(), status, exit_code, log, id],
        )?;
        Ok(())
    }

    pub fn list(&self, project_path: &str, env: &str, limit: usize) -> Result<Vec<DeployRow>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, project_path, env, started_at, finished_at, status, exit_code
             FROM deploys WHERE project_path = ?1 AND env = ?2
             ORDER BY started_at DESC LIMIT ?3",
        )?;
        let rows = stmt
            .query_map(params![project_path, env, limit as i64], |r| {
                Ok(DeployRow {
                    id: r.get(0)?,
                    project_path: r.get(1)?,
                    env: r.get(2)?,
                    started_at: r.get(3)?,
                    finished_at: r.get(4)?,
                    status: r.get(5)?,
                    exit_code: r.get(6)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn get_log(&self, id: i64) -> Result<Option<String>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare("SELECT log FROM deploys WHERE id = ?1")?;
        let mut rows = stmt.query(params![id])?;
        if let Some(r) = rows.next()? { Ok(Some(r.get(0)?)) } else { Ok(None) }
    }
}

#[derive(Debug, Serialize, Clone)]
pub struct DeployRow {
    pub id: i64,
    pub project_path: String,
    pub env: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub status: String,
    pub exit_code: Option<i32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("bishop-db-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn corrupt_db_is_moved_aside_and_replaced() {
        let d = tmpdir();
        let p = d.join("history.db");
        std::fs::write(&p, b"this is not a sqlite database, not even close....................").unwrap();
        let opened = Db::open_or_recover_at(&p);
        let w = opened.warning.expect("warning");
        assert!(w.contains("started a new one"), "{}", w);
        let corrupt: Vec<_> = std::fs::read_dir(&d).unwrap().flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("history.db.corrupt-"))
            .collect();
        assert_eq!(corrupt.len(), 1);
        // The new DB works.
        let id = opened.db.insert_start("/p", "staging", Utc::now(), "me").unwrap();
        assert!(id > 0);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn running_rows_become_interrupted() {
        let d = tmpdir();
        let p = d.join("history.db");
        let opened = Db::open_or_recover_at(&p);
        assert!(opened.warning.is_none());
        let db = opened.db;
        let a = db.insert_start("/p", "staging", Utc::now(), "me").unwrap();
        let b = db.insert_start("/p", "staging", Utc::now(), "me").unwrap();
        db.update_finish(b, Utc::now(), "success", Some(0), "log").unwrap();
        assert_eq!(db.mark_interrupted().unwrap(), 1);
        let rows = db.list("/p", "staging", 10).unwrap();
        let ra = rows.iter().find(|r| r.id == a).unwrap();
        assert_eq!(ra.status, "interrupted");
        assert!(ra.finished_at.is_some());
        assert_eq!(rows.iter().find(|r| r.id == b).unwrap().status, "success");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn samples_are_stored_per_series_and_pruned_after_a_day() {
        let db = Db::in_memory("test".into()).db;
        let now = Utc::now();
        let old = now - chrono::Duration::hours(30);
        let server = |cpu: f64| Sample { cpu_pct: Some(cpu), disk_pct: Some(50.0), ..Default::default() };
        let app = Sample { container: "web-app-1".into(), mem_bytes: Some(1e8), ..Default::default() };
        db.record_samples(old, "u@h", &[server(1.0)]).unwrap();
        db.record_samples(now, "u@h", &[server(2.0), app]).unwrap();
        let since = now - chrono::Duration::hours(48);
        let srv = db.samples("u@h", "", since).unwrap();
        assert_eq!(srv.len(), 1, "the 30-hour-old reading is pruned");
        assert_eq!(srv[0].cpu_pct, Some(2.0));
        assert_eq!(db.samples("u@h", "web-app-1", since).unwrap()[0].mem_bytes, Some(1e8));
        assert!(db.samples("other@h", "", since).unwrap().is_empty());
    }
}
