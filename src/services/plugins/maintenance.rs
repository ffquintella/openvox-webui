//! Maintenance operations for scheduled plugin jobs (system-tidy contract).
//!
//! `maintenance.purge` deletes database rows; `maintenance.files.list` and
//! `maintenance.files.delete` handle files. Each call needs a background job
//! without a user, the matching capability, and a cutoff outside the floor.
//! Puppet report files are deleted by a helper running as `puppet`.

use std::collections::BTreeSet;
use std::ffi::CString;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use serde_json::{json, Value};
use sqlx::{Row, SqlitePool};

use super::wasm::{HostContext, HostError};
use crate::config::PluginMaintenanceConfig;
use crate::db::AuditRepository;

/// Fixed path of the helper's socket. Compiled in, not configurable.
pub const HELPER_SOCKET: &str = "/run/openvox-webui-prune.sock";
/// Most items (paths plus directories) one delete call may carry.
pub const MAX_ITEMS_PER_CALL: usize = 100;
/// Most entries one listing page may carry.
pub const MAX_LIST_ENTRIES: u64 = 1000;
const MAX_ROWS_HARD: u64 = 10_000;
const HELPER_TIMEOUT: Duration = Duration::from_secs(30);
const HELPER_MAX_ANSWER: usize = 1024 * 1024;

const SKIP_REASONS: &[&str] = &[
    "not_found",
    "not_regular_file",
    "not_a_directory",
    "not_empty",
    "outside_root",
    "pattern_mismatch",
    "too_recent",
    "permission_denied",
    "duplicate",
    "io_error",
];

fn err(code: &str, msg: impl Into<String>) -> HostError {
    HostError {
        code: code.into(),
        message: msg.into(),
    }
}
fn invalid(msg: impl Into<String>) -> HostError {
    err("invalid", msg)
}
fn forbidden(msg: impl Into<String>) -> HostError {
    err("forbidden", msg)
}
fn failed(msg: impl Into<String>) -> HostError {
    err("failed", msg)
}

/// Built-in floor of a target or area, in days.
pub fn default_floor_days(name: &str) -> u32 {
    match name {
        "audit_log" => 30,
        _ => 7,
    }
}

/// Logging settings the `log_files` area needs.
#[derive(Debug, Clone)]
pub struct LogArea {
    pub dir: PathBuf,
    pub prefix: String,
    /// `logging.target` is console: the area has no files
    pub console_only: bool,
}

#[derive(Clone)]
pub struct Maintenance {
    pool: SqlitePool,
    cfg: PluginMaintenanceConfig,
    log: Option<LogArea>,
    socket: PathBuf,
    now: Option<DateTime<Utc>>,
}

impl Maintenance {
    pub fn new(pool: SqlitePool, cfg: PluginMaintenanceConfig, log: Option<LogArea>) -> Self {
        Self {
            pool,
            cfg,
            log,
            socket: PathBuf::from(HELPER_SOCKET),
            now: None,
        }
    }

    /// Tests only: another socket and a fixed clock.
    #[cfg(test)]
    pub fn for_tests(mut self, socket: PathBuf, now: Option<DateTime<Utc>>) -> Self {
        self.socket = socket;
        self.now = now;
        self
    }

    fn now(&self) -> DateTime<Utc> {
        self.now.unwrap_or_else(Utc::now)
    }

    fn start_of_today(&self) -> DateTime<Utc> {
        let d = self.now().date_naive();
        Utc.from_utc_datetime(&d.and_hms_opt(0, 0, 0).expect("midnight"))
    }

    fn floor_days(&self, name: &str) -> u32 {
        let d = default_floor_days(name);
        self.cfg
            .min_retention_days
            .get(name)
            .copied()
            .unwrap_or(d)
            .max(d)
    }

    /// Rules common to every operation: kill switch, background only.
    pub fn gate(&self, ctx: &HostContext) -> Result<(), HostError> {
        if !self.cfg.enabled {
            return Err(forbidden(
                "maintenance operations are disabled on this host",
            ));
        }
        if ctx.kind != super::invoke::HandlerKind::Job || ctx.actor.is_some() {
            return Err(forbidden(
                "maintenance operations run only from a scheduled job",
            ));
        }
        Ok(())
    }

    /// Parses `before` and applies the floor; the result never reaches the
    /// current UTC day.
    fn cutoff(&self, name: &str, req: &Value) -> Result<DateTime<Utc>, HostError> {
        let s = req
            .get("before")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("'before' is required (RFC 3339 UTC)"))?;
        let before = DateTime::parse_from_rfc3339(s)
            .map_err(|_| invalid("'before' must be an RFC 3339 timestamp"))?
            .with_timezone(&Utc);
        let latest = self.start_of_today() - chrono::Duration::days(self.floor_days(name) as i64);
        if before > latest {
            return Err(invalid(format!(
                "'before' is inside the {}-day retention floor of '{}'",
                self.floor_days(name),
                name
            )));
        }
        Ok(before)
    }

    // ---- maintenance.purge ----------------------------------------------

    /// Target of a purge call; an unknown one answers `invalid`.
    pub fn purge_target<'a>(&self, req: &'a Value) -> Result<&'a str, HostError> {
        req.get("target")
            .and_then(Value::as_str)
            .filter(|t| super::manifest::MAINTENANCE_PURGE_TARGETS.contains(t))
            .ok_or_else(|| invalid("unknown purge target"))
    }

    pub async fn purge(&self, ctx: &HostContext, req: &Value) -> Result<Value, HostError> {
        let target = self.purge_target(req)?;
        let before = self.cutoff(target, req)?;
        let dry = req.get("dry_run").and_then(Value::as_bool).unwrap_or(false);
        let max = (self.cfg.max_rows_per_call as u64).clamp(1, MAX_ROWS_HARD);
        let limit = req
            .get("limit")
            .and_then(Value::as_u64)
            .filter(|l| (1..=MAX_ROWS_HARD).contains(l))
            .ok_or_else(|| invalid("'limit' must be an integer from 1 to 10000"))?
            .min(max);

        let (matched, deleted, remaining) = match target {
            "audit_log" => self.purge_audit(before, limit, dry).await,
            _ => self.purge_executions(before, limit, dry).await,
        }
        .map_err(|e| failed(format!("the purge failed: {}", e)))?;

        if deleted > 0 && !dry {
            self.record(ctx, "maintenance.purged", target, before, deleted, 0)
                .await;
        }
        Ok(json!({ "matched": matched, "deleted": deleted, "remaining": remaining }))
    }

    /// `AND action NOT ...` clauses and their binds for `audit_keep_actions`.
    fn keep_clauses(&self) -> (String, Vec<String>) {
        let mut sql = String::new();
        let mut binds = Vec::new();
        for a in &self.cfg.audit_keep_actions {
            match a.strip_suffix('*') {
                Some(prefix) => {
                    let esc = prefix
                        .replace('\\', "\\\\")
                        .replace('%', "\\%")
                        .replace('_', "\\_");
                    sql.push_str(" AND action NOT LIKE ? ESCAPE '\\'");
                    binds.push(format!("{esc}%"));
                }
                None => {
                    sql.push_str(" AND action <> ?");
                    binds.push(a.clone());
                }
            }
        }
        (sql, binds)
    }

    async fn count_audit(&self, cutoff: &str, keep: &str, binds: &[String]) -> anyhow::Result<u64> {
        let sql = format!("SELECT COUNT(*) FROM audit_log WHERE created_at < ?{keep}");
        let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.as_str())).bind(cutoff.to_string());
        for b in binds {
            q = q.bind(b.clone());
        }
        Ok(q.fetch_one(&self.pool).await?.get::<i64, _>(0) as u64)
    }

    async fn purge_audit(
        &self,
        before: DateTime<Utc>,
        limit: u64,
        dry: bool,
    ) -> anyhow::Result<(u64, u64, u64)> {
        let (keep, binds) = self.keep_clauses();
        let cutoff = before.to_rfc3339();
        let matched = self.count_audit(&cutoff, &keep, &binds).await?;
        if dry {
            return Ok((matched, 0, matched));
        }
        let del_sql = format!(
            "DELETE FROM audit_log WHERE id IN (SELECT id FROM audit_log WHERE created_at < ?{keep} \
             ORDER BY created_at LIMIT ?)"
        );
        let mut tx = self.pool.begin().await?;
        let mut q = sqlx::query(sqlx::AssertSqlSafe(del_sql.as_str())).bind(&cutoff);
        for b in &binds {
            q = q.bind(b);
        }
        let deleted = q
            .bind(limit as i64)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        tx.commit().await?;
        let remaining = self.count_audit(&cutoff, &keep, &binds).await?;
        Ok((matched, deleted, remaining))
    }

    async fn purge_executions(
        &self,
        before: DateTime<Utc>,
        limit: u64,
        dry: bool,
    ) -> anyhow::Result<(u64, u64, u64)> {
        // `datetime()` reads both the SQLite default format and RFC 3339.
        const ELIGIBLE: &str = "status IN ('completed','failed') \
             AND datetime(COALESCE(completed_at, started_at)) < datetime(?)";
        let cutoff = before.to_rfc3339();
        let count_sql = format!("SELECT COUNT(*) FROM report_executions WHERE {ELIGIBLE}");
        let matched = sqlx::query(sqlx::AssertSqlSafe(count_sql.as_str()))
            .bind(&cutoff)
            .fetch_one(&self.pool)
            .await?
            .get::<i64, _>(0) as u64;
        if dry {
            return Ok((matched, 0, matched));
        }
        let del_sql = format!(
            "DELETE FROM report_executions WHERE id IN (SELECT id FROM report_executions \
             WHERE {ELIGIBLE} ORDER BY COALESCE(completed_at, started_at) LIMIT ?)"
        );
        let mut tx = self.pool.begin().await?;
        let deleted = sqlx::query(sqlx::AssertSqlSafe(del_sql.as_str()))
            .bind(&cutoff)
            .bind(limit as i64)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        tx.commit().await?;
        let remaining = sqlx::query(sqlx::AssertSqlSafe(count_sql.as_str()))
            .bind(&cutoff)
            .fetch_one(&self.pool)
            .await?
            .get::<i64, _>(0) as u64;
        Ok((matched, deleted, remaining))
    }

    /// The host's own audit entry, written after the deletion committed and
    /// outside the plugin's control.
    async fn record(
        &self,
        ctx: &HostContext,
        action: &str,
        resource: &str,
        before: DateTime<Utc>,
        deleted: u64,
        skipped: u64,
    ) {
        let details = json!({
            "plugin_id": ctx.plugin_id,
            "version": ctx.version,
            "before": before.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            "deleted": deleted,
            "skipped": skipped,
        });
        if let Err(e) = AuditRepository::new(&self.pool)
            .insert(
                crate::models::default_organization_uuid(),
                None,
                action,
                "maintenance",
                Some(resource),
                Some(&details),
                None,
            )
            .await
        {
            tracing::error!("maintenance audit entry could not be written: {}", e);
        }
    }

    // ---- files -----------------------------------------------------------

    /// Area of a files call; an unknown one answers `invalid`.
    pub fn file_area<'a>(&self, req: &'a Value) -> Result<&'a str, HostError> {
        req.get("area")
            .and_then(Value::as_str)
            .filter(|a| super::manifest::MAINTENANCE_FILE_AREAS.contains(a))
            .ok_or_else(|| invalid("unknown file area"))
    }

    pub async fn files_list(&self, req: &Value) -> Result<Value, HostError> {
        let area = self.file_area(req)?;
        let limit = req
            .get("limit")
            .and_then(Value::as_u64)
            .unwrap_or(MAX_LIST_ENTRIES);
        if !(1..=MAX_LIST_ENTRIES).contains(&limit) {
            return Err(invalid("'limit' must be an integer from 1 to 1000"));
        }
        let cursor = match req.get("cursor") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if s.len() <= 1024 && !s.contains('\0') => Some(s.clone()),
            Some(_) => return Err(invalid("'cursor' must be a string or null")),
        };
        if area == "log_files" {
            let log = self.log.clone();
            return tokio::task::spawn_blocking(move || log_list(log.as_ref(), cursor, limit))
                .await
                .map_err(|_| failed("the listing failed"))?;
        }
        self.helper_check().await?;
        let ans = self
            .helper(json!({"command":"list","cursor":cursor,"limit":limit}))
            .await?;
        validate_listing(&ans)
    }

    pub async fn files_delete(&self, ctx: &HostContext, req: &Value) -> Result<Value, HostError> {
        let area = self.file_area(req)?;
        let before = self.cutoff(area, req)?;
        let dry = req.get("dry_run").and_then(Value::as_bool).unwrap_or(false);
        let paths = string_list(req, "paths")?;
        let dirs = string_list(req, "dirs")?;
        if paths.len() + dirs.len() > MAX_ITEMS_PER_CALL {
            return Err(invalid("at most 100 paths and directories per call"));
        }
        if area == "log_files" && !dirs.is_empty() {
            return Err(invalid("the log_files area has no directories"));
        }
        let answer = if area == "log_files" {
            let (log, today) = (self.log.clone(), self.start_of_today());
            tokio::task::spawn_blocking(move || {
                log_delete(log.as_ref(), &paths, before, today, dry)
            })
            .await
            .map_err(|_| failed("the deletion failed"))??
        } else {
            self.puppet_delete(paths, dirs, before, dry).await?
        };
        let removed = (answer.deleted.len() + answer.dirs_removed.len()) as u64;
        if !dry && removed > 0 {
            self.record(
                ctx,
                "maintenance.files_deleted",
                area,
                before,
                removed,
                answer.skipped.len() as u64,
            )
            .await;
        }
        Ok(answer.to_json(dry))
    }

    // ---- puppet_reports --------------------------------------------------

    async fn puppet_delete(
        &self,
        paths: Vec<String>,
        dirs: Vec<String>,
        before: DateTime<Utc>,
        dry: bool,
    ) -> Result<Answer, HostError> {
        // Shape rules apply here too: what cannot be a report is never sent.
        let mut local = Answer::default();
        let (mut send_paths, mut send_dirs) = (Vec::new(), Vec::new());
        let mut seen = BTreeSet::new();
        for p in paths {
            if !seen.insert(("f", p.clone())) {
                local.skip(p, "duplicate");
            } else if let Err(reason) = puppet_report_shape(&p) {
                local.skip(p, reason);
            } else {
                send_paths.push(p);
            }
        }
        for d in dirs {
            if !seen.insert(("d", d.clone())) {
                local.skip(d, "duplicate");
            } else if let Err(reason) = puppet_dir_shape(&d) {
                local.skip(d, reason);
            } else {
                send_dirs.push(d);
            }
        }
        if send_paths.is_empty() && send_dirs.is_empty() {
            return Ok(local);
        }
        self.helper_check().await?;
        let ans = self
            .helper(json!({
                "command": "delete",
                "paths": send_paths,
                "dirs": send_dirs,
                "before": before.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                "dry_run": dry,
            }))
            .await?;
        let remote = Answer::from_helper(&ans, &send_paths, &send_dirs, dry)?;
        local.merge(remote);
        Ok(local)
    }

    /// The area is usable only while the helper is reachable and reports the
    /// root the administrator configured here.
    pub async fn helper_check(&self) -> Result<(), HostError> {
        let Some(root) = self.cfg.puppet_reports.root.as_ref() else {
            return Err(err(
                "not_configured",
                "plugins.maintenance.puppet_reports.root is not set",
            ));
        };
        let nc = |m: &str| err("not_configured", m.to_string());
        let ans = match self.helper(json!({"command":"check"})).await {
            Ok(a) => a,
            Err(e) if e.code == "not_configured" => return Err(e),
            Err(_) => return Err(nc("the report helper is not reachable")),
        };
        let same = ans.get("version").and_then(Value::as_u64) == Some(1)
            && ans.get("root").and_then(Value::as_str) == root.to_str();
        if !same {
            return Err(nc("the report helper uses another root"));
        }
        Ok(())
    }

    /// Sends one request and reads the answer to end of file.
    async fn helper(&self, request: Value) -> Result<Value, HostError> {
        let socket = self.socket.clone();
        let body = request.to_string().into_bytes();
        let res = tokio::time::timeout(
            HELPER_TIMEOUT,
            tokio::task::spawn_blocking(move || helper_roundtrip(&socket, &body)),
        )
        .await;
        let raw = match res {
            Ok(Ok(Ok(raw))) => raw,
            _ => return Err(failed("the report helper did not answer")),
        };
        let v: Value =
            serde_json::from_slice(&raw).map_err(|_| failed("the helper's answer is not JSON"))?;
        if v.get("ok").and_then(Value::as_bool) == Some(true) {
            return Ok(v);
        }
        Err(match v.get("error").and_then(Value::as_str) {
            Some("not_configured") => err("not_configured", "the report helper is not configured"),
            Some("invalid") => invalid("the report helper refused the request"),
            _ => failed("the report helper failed"),
        })
    }

    /// Startup and reload check: logs once whether the area is usable.
    pub async fn log_puppet_area_status(&self) {
        if self.cfg.puppet_reports.root.is_none() {
            return;
        }
        match self.helper_check().await {
            Ok(()) => {
                tracing::info!("puppet report helper reachable; area puppet_reports is ready")
            }
            Err(e) => tracing::warn!("area puppet_reports stays not_configured: {}", e.message),
        }
    }
}

fn helper_roundtrip(socket: &Path, body: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut s = std::os::unix::net::UnixStream::connect(socket)?;
    s.set_read_timeout(Some(HELPER_TIMEOUT))?;
    s.set_write_timeout(Some(HELPER_TIMEOUT))?;
    s.write_all(body)?;
    s.shutdown(std::net::Shutdown::Write)?;
    let mut out = Vec::new();
    s.take(HELPER_MAX_ANSWER as u64 + 1).read_to_end(&mut out)?;
    if out.len() > HELPER_MAX_ANSWER {
        return Err(std::io::Error::other("answer too large"));
    }
    Ok(out)
}

fn string_list(req: &Value, name: &str) -> Result<Vec<String>, HostError> {
    match req.get(name) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| match v.as_str() {
                Some(s) if s.len() <= 1024 => Ok(s.to_string()),
                _ => Err(invalid(format!("'{name}' must be a list of short strings"))),
            })
            .collect(),
        Some(_) => Err(invalid(format!("'{name}' must be a list of strings"))),
    }
}

// ---- answers ---------------------------------------------------------------

#[derive(Debug, Default)]
pub struct Answer {
    pub deleted: Vec<String>,
    pub dirs_removed: Vec<String>,
    pub skipped: Vec<(String, String)>,
}

impl Answer {
    fn skip(&mut self, path: String, reason: &str) {
        self.skipped.push((path, reason.to_string()));
    }

    fn merge(&mut self, o: Answer) {
        self.deleted.extend(o.deleted);
        self.dirs_removed.extend(o.dirs_removed);
        self.skipped.extend(o.skipped);
    }

    fn to_json(&self, dry: bool) -> Value {
        json!({
            "dry_run": dry,
            "deleted": self.deleted,
            "dirs_removed": self.dirs_removed,
            "skipped": self.skipped.iter().map(|(p, r)| json!({"path": p, "reason": r})).collect::<Vec<_>>(),
            "counts": {
                "deleted": self.deleted.len(),
                "dirs_removed": self.dirs_removed.len(),
                "skipped": self.skipped.len(),
            },
        })
    }

    /// Checks a helper answer: every requested item appears in exactly one of
    /// the three lists, nothing else does, and the reasons are known.
    fn from_helper(
        v: &Value,
        paths: &[String],
        dirs: &[String],
        dry: bool,
    ) -> Result<Answer, HostError> {
        let bad = || failed("the helper's answer is not valid");
        if v.get("dry_run").and_then(Value::as_bool) != Some(dry) {
            return Err(bad());
        }
        let list = |name: &str| -> Result<Vec<String>, HostError> {
            v.get(name)
                .and_then(Value::as_array)
                .ok_or_else(bad)?
                .iter()
                .map(|x| x.as_str().map(str::to_string).ok_or_else(bad))
                .collect()
        };
        let mut a = Answer {
            deleted: list("deleted")?,
            dirs_removed: list("dirs_removed")?,
            skipped: Vec::new(),
        };
        for s in v.get("skipped").and_then(Value::as_array).ok_or_else(bad)? {
            let path = s.get("path").and_then(Value::as_str).ok_or_else(bad)?;
            let reason = s.get("reason").and_then(Value::as_str).ok_or_else(bad)?;
            if !SKIP_REASONS.contains(&reason) {
                return Err(bad());
            }
            a.skipped.push((path.to_string(), reason.to_string()));
        }
        let mut want_f: BTreeSet<&str> = paths.iter().map(String::as_str).collect();
        let mut want_d: BTreeSet<&str> = dirs.iter().map(String::as_str).collect();
        for p in &a.deleted {
            if !want_f.remove(p.as_str()) {
                return Err(bad());
            }
        }
        for d in &a.dirs_removed {
            if !want_d.remove(d.as_str()) {
                return Err(bad());
            }
        }
        for (p, _) in &a.skipped {
            if !want_f.remove(p.as_str()) && !want_d.remove(p.as_str()) {
                return Err(bad());
            }
        }
        if !want_f.is_empty() || !want_d.is_empty() {
            return Err(bad());
        }
        Ok(a)
    }
}

fn validate_listing(v: &Value) -> Result<Value, HostError> {
    let bad = || failed("the helper's listing is not valid");
    let entries = v.get("entries").and_then(Value::as_array).ok_or_else(bad)?;
    if entries.len() as u64 > MAX_LIST_ENTRIES {
        return Err(bad());
    }
    for e in entries {
        let kind = e.get("kind").and_then(Value::as_str).ok_or_else(bad)?;
        if e.get("path").and_then(Value::as_str).is_none()
            || !["file", "dir", "symlink", "other"].contains(&kind)
        {
            return Err(bad());
        }
    }
    Ok(
        json!({ "entries": entries, "next_cursor": v.get("next_cursor").cloned().unwrap_or(Value::Null) }),
    )
}

// ---- Puppet report names ------------------------------------------------------

fn certname_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 255
        && !s.starts_with(['.', '-'])
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'@' | b'-'))
}

/// Paths that can only be an escape attempt.
fn escapes(p: &str) -> bool {
    p.is_empty()
        || p.starts_with('/')
        || p.contains('\\')
        || p.chars().any(|c| c.is_control())
        || p.split('/').any(|s| s.is_empty() || s == "." || s == "..")
}

/// `<certname>/<YYYYMMDDHHMM[SS]>.json` and nothing else.
pub fn puppet_report_shape(p: &str) -> Result<(), &'static str> {
    if escapes(p) {
        return Err("outside_root");
    }
    let parts: Vec<&str> = p.split('/').collect();
    let ok = parts.len() == 2
        && certname_ok(parts[0])
        && parts[1].strip_suffix(".json").is_some_and(|stamp| {
            (stamp.len() == 12 || stamp.len() == 14) && stamp.bytes().all(|c| c.is_ascii_digit())
        });
    if ok {
        Ok(())
    } else {
        Err("pattern_mismatch")
    }
}

/// A node directory: one certname directly under the root.
pub fn puppet_dir_shape(p: &str) -> Result<(), &'static str> {
    if escapes(p) {
        return Err("outside_root");
    }
    if p.contains('/') || !certname_ok(p) {
        return Err("pattern_mismatch");
    }
    Ok(())
}

// ---- log_files ----------------------------------------------------------------

/// `<prefix>.YYYY-MM-DD` or `<prefix>.YYYY-MM-DD.gz`, with a real date.
pub fn log_file_date(name: &str, prefix: &str) -> Option<NaiveDate> {
    let rest = name.strip_prefix(prefix)?.strip_prefix('.')?;
    let date = rest.strip_suffix(".gz").unwrap_or(rest);
    if date.len() != 10 || !date.bytes().all(|c| c.is_ascii_digit() || c == b'-') {
        return None;
    }
    NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()
}

fn cstr(s: &str) -> Option<CString> {
    CString::new(s).ok()
}

fn open_dir(path: &Path) -> std::io::Result<OwnedFd> {
    let c = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    // SAFETY: `c` is a valid NUL-terminated path.
    let fd = unsafe {
        libc::open(
            c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `fd` is a fresh descriptor that nothing else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn stat_at(dir: &OwnedFd, name: &CString) -> std::io::Result<libc::stat> {
    // SAFETY: a zeroed stat is a valid out-parameter; both pointers are valid.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            name.as_ptr(),
            &mut st,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(st)
}

#[allow(clippy::unnecessary_cast)] // st_mtime is i32 on some 32-bit targets
fn mtime_of(st: &libc::stat) -> DateTime<Utc> {
    Utc.timestamp_opt(st.st_mtime as i64, 0)
        .single()
        .unwrap_or_else(|| Utc.timestamp_opt(0, 0).unwrap())
}

fn kind_of(mode: libc::mode_t) -> &'static str {
    match mode & libc::S_IFMT {
        libc::S_IFREG => "file",
        libc::S_IFDIR => "dir",
        libc::S_IFLNK => "symlink",
        _ => "other",
    }
}

fn log_list(log: Option<&LogArea>, cursor: Option<String>, limit: u64) -> Result<Value, HostError> {
    let prefix = log.map(|l| l.prefix.clone()).unwrap_or_default();
    let Some(log) = log.filter(|l| !l.console_only) else {
        return Ok(json!({"entries": [], "next_cursor": null, "name_prefix": prefix}));
    };
    let dir = open_dir(&log.dir).map_err(|_| failed("the log directory cannot be read"))?;
    let mut names: Vec<String> = std::fs::read_dir(&log.dir)
        .map_err(|_| failed("the log directory cannot be read"))?
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| cursor.as_ref().is_none_or(|c| n > c))
        .collect();
    names.sort();
    let mut entries = Vec::new();
    for n in names {
        if entries.len() as u64 == limit {
            break;
        }
        let Some(c) = cstr(&n) else { continue };
        let Ok(st) = stat_at(&dir, &c) else { continue };
        entries.push(json!({
            "path": n,
            "kind": kind_of(st.st_mode),
            "size": st.st_size,
            "modified_at": mtime_of(&st).to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        }));
    }
    // A cursor only when the page is full; a short page is the last one.
    let next = if entries.len() as u64 == limit {
        entries
            .last()
            .and_then(|e| e["path"].as_str())
            .map(str::to_string)
    } else {
        None
    };
    Ok(json!({"entries": entries, "next_cursor": next, "name_prefix": prefix}))
}

fn errno_reason(e: &std::io::Error) -> &'static str {
    match e.kind() {
        std::io::ErrorKind::NotFound => "not_found",
        std::io::ErrorKind::PermissionDenied => "permission_denied",
        _ => "io_error",
    }
}

fn log_delete(
    log: Option<&LogArea>,
    paths: &[String],
    before: DateTime<Utc>,
    today: DateTime<Utc>,
    dry: bool,
) -> Result<Answer, HostError> {
    let mut a = Answer::default();
    let usable = log.filter(|l| !l.console_only);
    let dir = match usable {
        Some(l) => {
            Some(open_dir(&l.dir).map_err(|_| failed("the log directory cannot be opened"))?)
        }
        None => None,
    };
    let mut seen = BTreeSet::new();
    for p in paths {
        if !seen.insert(p.clone()) {
            a.skip(p.clone(), "duplicate");
            continue;
        }
        if escapes(p) || p.contains('/') {
            a.skip(p.clone(), "outside_root");
            continue;
        }
        let (Some(l), Some(dirfd)) = (usable, dir.as_ref()) else {
            a.skip(p.clone(), "not_found");
            continue;
        };
        let Some(date) = log_file_date(p, &l.prefix) else {
            a.skip(p.clone(), "pattern_mismatch");
            continue;
        };
        let day = Utc.from_utc_datetime(&date.and_hms_opt(0, 0, 0).expect("midnight"));
        if day >= before || day >= today {
            a.skip(p.clone(), "too_recent");
            continue;
        }
        let Some(c) = cstr(p) else {
            a.skip(p.clone(), "outside_root");
            continue;
        };
        let st = match stat_at(dirfd, &c) {
            Ok(st) => st,
            Err(e) => {
                a.skip(p.clone(), errno_reason(&e));
                continue;
            }
        };
        if st.st_mode & libc::S_IFMT != libc::S_IFREG {
            a.skip(p.clone(), "not_regular_file");
            continue;
        }
        let m = mtime_of(&st);
        if m >= before || m >= today {
            a.skip(p.clone(), "too_recent");
            continue;
        }
        if dry {
            a.deleted.push(p.clone());
            continue;
        }
        // SAFETY: valid descriptor and NUL-terminated relative name; a link
        // swapped in after the check is removed as a link, never followed.
        let rc = unsafe { libc::unlinkat(dirfd.as_raw_fd(), c.as_ptr(), 0) };
        if rc == 0 {
            a.deleted.push(p.clone());
        } else {
            a.skip(p.clone(), errno_reason(&std::io::Error::last_os_error()));
        }
    }
    Ok(a)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::plugins::invoke::{DelegatedActor, HandlerKind};
    use sqlx::sqlite::SqlitePoolOptions;
    use std::os::unix::net::UnixListener;

    fn ctx(kind: HandlerKind) -> HostContext {
        HostContext {
            plugin_id: "system-tidy".into(),
            version: "1.0.0".into(),
            kind,
            handler: "run".into(),
            actor: None,
        }
    }

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 6, 15, 10, 30, 0).unwrap()
    }

    fn ago(days: i64) -> String {
        (now() - chrono::Duration::days(days)).to_rfc3339()
    }

    async fn pool() -> SqlitePool {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        sqlx::query("PRAGMA foreign_keys = OFF")
            .execute(&pool)
            .await
            .unwrap();
        pool
    }

    fn maint(pool: SqlitePool, cfg: PluginMaintenanceConfig, log: Option<LogArea>) -> Maintenance {
        Maintenance::new(pool, cfg, log).for_tests(PathBuf::from("/nonexistent"), Some(now()))
    }

    async fn add_audit(pool: &SqlitePool, action: &str, created: &str) {
        sqlx::query(
            "INSERT INTO audit_log (id, organization_id, action, resource_type, created_at) \
             VALUES (?, ?, ?, 'x', ?)",
        )
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(crate::models::default_organization_uuid().to_string())
        .bind(action)
        .bind(created)
        .execute(pool)
        .await
        .unwrap();
    }

    async fn audit_count(pool: &SqlitePool, action: &str) -> i64 {
        sqlx::query("SELECT COUNT(*) FROM audit_log WHERE action = ?")
            .bind(action)
            .fetch_one(pool)
            .await
            .unwrap()
            .get(0)
    }

    fn req(target: &str, days: i64, limit: u64, dry: bool) -> Value {
        json!({"target": target, "before": ago(days), "limit": limit, "dry_run": dry})
    }

    #[tokio::test]
    async fn gate_refuses_kill_switch_and_foreground_calls() {
        let p = pool().await;
        let on = maint(p.clone(), Default::default(), None);
        assert!(on.gate(&ctx(HandlerKind::Job)).is_ok());
        for kind in [
            HandlerKind::Event,
            HandlerKind::Lifecycle,
            HandlerKind::Fact,
        ] {
            assert_eq!(on.gate(&ctx(kind)).unwrap_err().code, "forbidden");
        }
        let mut c = ctx(HandlerKind::Job);
        c.actor = Some(DelegatedActor {
            user_id: uuid::Uuid::new_v4(),
            organization_id: uuid::Uuid::new_v4(),
            username: "u".into(),
        });
        assert_eq!(on.gate(&c).unwrap_err().code, "forbidden");
        let cfg = PluginMaintenanceConfig {
            enabled: false,
            ..Default::default()
        };
        let off = maint(p, cfg, None);
        assert_eq!(
            off.gate(&ctx(HandlerKind::Job)).unwrap_err().code,
            "forbidden"
        );
    }

    #[tokio::test]
    async fn floor_and_today_are_never_crossed() {
        let p = pool().await;
        add_audit(&p, "a", &ago(40)).await;
        let m = maint(p.clone(), Default::default(), None);
        let c = ctx(HandlerKind::Job);
        // inside the 30-day floor, on today, in the future, garbage
        for before in [ago(10), ago(0), ago(-3), "nonsense".to_string()] {
            let e = m
                .purge(
                    &c,
                    &json!({"target":"audit_log","before":before,"limit":10}),
                )
                .await
                .unwrap_err();
            assert_eq!(e.code, "invalid", "{before}");
        }
        assert_eq!(audit_count(&p, "a").await, 1);
        // a configured value below the built-in floor is raised to it
        let mut cfg = PluginMaintenanceConfig::default();
        cfg.min_retention_days.insert("audit_log".into(), 1);
        let m = maint(p.clone(), cfg, None);
        let e = m
            .purge(&c, &req("audit_log", 10, 10, false))
            .await
            .unwrap_err();
        assert_eq!(e.code, "invalid");
        let e = m.purge(&c, &req("nope", 40, 10, false)).await.unwrap_err();
        assert_eq!(e.code, "invalid");
        let e = m
            .purge(&c, &req("audit_log", 40, 0, false))
            .await
            .unwrap_err();
        assert_eq!(e.code, "invalid");
    }

    #[tokio::test]
    async fn audit_purge_dry_run_limit_order_and_host_entry() {
        let p = pool().await;
        for d in [90, 80, 70, 60, 50] {
            add_audit(&p, &format!("old.{d}"), &ago(d)).await;
        }
        add_audit(&p, "today", &ago(0)).await;
        let m = maint(p.clone(), Default::default(), None);
        let c = ctx(HandlerKind::Job);

        let dry = m.purge(&c, &req("audit_log", 45, 2, true)).await.unwrap();
        assert_eq!(dry, json!({"matched": 5, "deleted": 0, "remaining": 5}));
        assert_eq!(audit_count(&p, "maintenance.purged").await, 0);

        let r = m.purge(&c, &req("audit_log", 45, 2, false)).await.unwrap();
        assert_eq!(r, json!({"matched": 5, "deleted": 2, "remaining": 3}));
        // oldest first
        assert_eq!(audit_count(&p, "old.90").await, 0);
        assert_eq!(audit_count(&p, "old.80").await, 0);
        assert_eq!(audit_count(&p, "old.70").await, 1);
        assert_eq!(audit_count(&p, "maintenance.purged").await, 1);

        let r = m
            .purge(&c, &req("audit_log", 45, 100, false))
            .await
            .unwrap();
        assert_eq!(r["deleted"], 3);
        assert_eq!(r["remaining"], 0);
        // today's row and the host's own entries survive
        assert_eq!(audit_count(&p, "today").await, 1);
        assert_eq!(audit_count(&p, "maintenance.purged").await, 2);
        let d: String = sqlx::query(
            "SELECT details FROM audit_log WHERE action = 'maintenance.purged' LIMIT 1",
        )
        .fetch_one(&p)
        .await
        .unwrap()
        .get(0);
        let d: Value = serde_json::from_str(&d).unwrap();
        assert_eq!(d["plugin_id"], "system-tidy");
        assert!(d["deleted"].is_u64());
    }

    #[tokio::test]
    async fn audit_purge_keeps_listed_actions_and_honors_max_rows() {
        let p = pool().await;
        add_audit(&p, "plugin.trust.add", &ago(60)).await;
        add_audit(&p, "secret.read", &ago(60)).await;
        add_audit(&p, "login", &ago(60)).await;
        add_audit(&p, "login", &ago(61)).await;
        let cfg = PluginMaintenanceConfig {
            audit_keep_actions: vec!["plugin.trust.*".into(), "secret.read".into()],
            max_rows_per_call: 1,
            ..Default::default()
        };
        let m = maint(p.clone(), cfg, None);
        let c = ctx(HandlerKind::Job);
        let r = m
            .purge(&c, &req("audit_log", 45, 100, false))
            .await
            .unwrap();
        assert_eq!(r, json!({"matched": 2, "deleted": 1, "remaining": 1}));
        assert_eq!(audit_count(&p, "plugin.trust.add").await, 1);
        assert_eq!(audit_count(&p, "secret.read").await, 1);
    }

    #[tokio::test]
    async fn report_executions_purge_keeps_running_and_recent() {
        let p = pool().await;
        let add = |status: &'static str, started: String, completed: Option<String>| {
            let p = p.clone();
            async move {
                sqlx::query(
                    "INSERT INTO report_executions (id, report_id, status, started_at, completed_at, output_format) \
                     VALUES (?, 'r', ?, ?, ?, 'json')",
                )
                .bind(uuid::Uuid::new_v4().to_string())
                .bind(status)
                .bind(started)
                .bind(completed)
                .execute(&p)
                .await
                .unwrap();
            }
        };
        add("completed", ago(30), Some(ago(30))).await;
        add("failed", ago(30), None).await;
        add("running", ago(30), None).await;
        add("pending", ago(30), None).await;
        add("completed", "2026-05-01 00:00:00".into(), None).await; // SQLite format
        add("completed", ago(2), Some(ago(2))).await;
        sqlx::query("INSERT INTO saved_reports (id, name, report_type, query_config, created_by) VALUES ('r','n','custom','{}','u')")
            .execute(&p)
            .await
            .unwrap();
        let m = maint(p.clone(), Default::default(), None);
        let c = ctx(HandlerKind::Job);
        let r = m
            .purge(&c, &req("report_executions", 10, 100, false))
            .await
            .unwrap();
        assert_eq!(r["deleted"], 3);
        let left: i64 = sqlx::query("SELECT COUNT(*) FROM report_executions")
            .fetch_one(&p)
            .await
            .unwrap()
            .get(0);
        assert_eq!(left, 3);
        let saved: i64 = sqlx::query("SELECT COUNT(*) FROM saved_reports")
            .fetch_one(&p)
            .await
            .unwrap()
            .get(0);
        assert_eq!(saved, 1);
        assert_eq!(audit_count(&p, "maintenance.purged").await, 1);
    }

    // ---- log_files ----------------------------------------------------------

    fn touch(dir: &Path, name: &str, age_days: i64) {
        let f = dir.join(name);
        std::fs::write(&f, b"x").unwrap();
        let t = std::time::SystemTime::from(now() - chrono::Duration::days(age_days));
        std::fs::File::options()
            .write(true)
            .open(&f)
            .unwrap()
            .set_modified(t)
            .unwrap();
    }

    fn day(days: i64) -> String {
        (now() - chrono::Duration::days(days))
            .format("%Y-%m-%d")
            .to_string()
    }

    fn log_env(p: SqlitePool) -> (tempfile::TempDir, Maintenance) {
        let dir = tempfile::tempdir().unwrap();
        let area = LogArea {
            dir: dir.path().to_path_buf(),
            prefix: "openvox-webui".into(),
            console_only: false,
        };
        (dir, maint(p, Default::default(), Some(area)))
    }

    #[tokio::test]
    async fn log_files_delete_rules() {
        let p = pool().await;
        let (dir, m) = log_env(p.clone());
        let old = format!("openvox-webui.{}", day(30));
        let old_gz = format!("openvox-webui.{}.gz", day(31));
        let today = format!("openvox-webui.{}", day(0));
        let recent_mtime = format!("openvox-webui.{}", day(20));
        touch(dir.path(), &old, 30);
        touch(dir.path(), &old_gz, 31);
        touch(dir.path(), &today, 0);
        touch(dir.path(), "openvox-webui", 40);
        touch(dir.path(), &recent_mtime, 1); // old name, mtime from yesterday: kept? no, before today
        touch(dir.path(), "other.2026-01-01", 100);
        touch(dir.path(), "openvox-webui.2026-01-01.json", 100);
        let target = tempfile::NamedTempFile::new().unwrap();
        std::os::unix::fs::symlink(
            target.path(),
            dir.path().join(format!("openvox-webui.{}", day(40))),
        )
        .unwrap();
        let c = ctx(HandlerKind::Job);

        let l = m
            .files_list(&json!({"area":"log_files","limit":3}))
            .await
            .unwrap();
        assert_eq!(l["name_prefix"], "openvox-webui");
        assert_eq!(l["entries"].as_array().unwrap().len(), 3);
        assert!(l["next_cursor"].is_string());
        let all = m.files_list(&json!({"area":"log_files"})).await.unwrap();
        assert_eq!(all["entries"].as_array().unwrap().len(), 8);
        assert!(all["next_cursor"].is_null());
        assert!(all["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "symlink"));

        let names: Vec<String> = vec![
            old.clone(),
            old_gz.clone(),
            today.clone(),
            "openvox-webui".into(),
            recent_mtime.clone(),
            "other.2026-01-01".into(),
            "openvox-webui.2026-01-01.json".into(),
            format!("openvox-webui.{}", day(40)),
            "../x".into(),
            "sub/openvox-webui.2020-01-01".into(),
            old.clone(),
            "missing".into(),
        ];
        let before = ago(10);
        let dry = m
            .files_delete(
                &c,
                &json!({"area":"log_files","paths":names,"before":before,"dry_run":true}),
            )
            .await
            .unwrap();
        assert_eq!(dry["counts"]["deleted"], 2);
        assert!(dir.path().join(&old).exists());
        assert_eq!(audit_count(&p, "maintenance.files_deleted").await, 0);

        let r = m
            .files_delete(
                &c,
                &json!({"area":"log_files","paths":names,"before":before}),
            )
            .await
            .unwrap();
        let reasons: std::collections::BTreeMap<String, String> = r["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["path"].as_str().unwrap().into(),
                    s["reason"].as_str().unwrap().into(),
                )
            })
            .collect();
        assert_eq!(r["deleted"].as_array().unwrap().len(), 2);
        assert!(!dir.path().join(&old).exists());
        assert!(!dir.path().join(&old_gz).exists());
        assert!(
            dir.path().join(&today).exists(),
            "today's file is never deleted"
        );
        assert!(
            dir.path().join("openvox-webui").exists(),
            "un-dated file is never deleted"
        );
        assert_eq!(reasons["openvox-webui"], "pattern_mismatch");
        assert_eq!(reasons["other.2026-01-01"], "pattern_mismatch");
        assert_eq!(reasons["openvox-webui.2026-01-01.json"], "pattern_mismatch");
        assert_eq!(reasons[&today], "too_recent");
        assert_eq!(reasons[&recent_mtime], "too_recent");
        assert_eq!(
            reasons[&format!("openvox-webui.{}", day(40))],
            "not_regular_file"
        );
        assert_eq!(reasons["../x"], "outside_root");
        assert_eq!(reasons["missing"], "pattern_mismatch");
        assert!(target.path().exists());
        assert_eq!(audit_count(&p, "maintenance.files_deleted").await, 1);

        // floor, limit and directories
        let e = m
            .files_delete(&c, &json!({"area":"log_files","paths":[],"before":ago(3)}))
            .await
            .unwrap_err();
        assert_eq!(e.code, "invalid");
        let many: Vec<String> = (0..101)
            .map(|i| format!("openvox-webui.2020-01-{:02}", i % 28 + 1))
            .collect();
        let e = m
            .files_delete(
                &c,
                &json!({"area":"log_files","paths":many,"before":before}),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, "invalid");
        let e = m
            .files_delete(
                &c,
                &json!({"area":"log_files","dirs":["x"],"before":before}),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, "invalid");
    }

    #[tokio::test]
    async fn console_logging_has_no_files() {
        let m = maint(
            pool().await,
            Default::default(),
            Some(LogArea {
                dir: PathBuf::from("/nonexistent"),
                prefix: "openvox-webui".into(),
                console_only: true,
            }),
        );
        let l = m.files_list(&json!({"area":"log_files"})).await.unwrap();
        assert_eq!(l["entries"], json!([]));
    }

    // ---- puppet_reports -----------------------------------------------------

    /// Short path: Unix socket names are limited to about 100 bytes.
    fn sock_dir() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("ovx")
            .tempdir_in("/tmp")
            .unwrap()
    }

    /// Serves canned answers on a Unix socket, one connection per answer.
    fn fake_helper(
        dir: &Path,
        answers: Vec<Value>,
    ) -> (PathBuf, std::thread::JoinHandle<Vec<Value>>) {
        let sock = dir.join("h.sock");
        let _ = std::fs::remove_file(&sock);
        let l = UnixListener::bind(&sock).unwrap();
        let h = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for a in answers {
                let (mut s, _) = l.accept().unwrap();
                let mut buf = Vec::new();
                s.read_to_end(&mut buf).unwrap();
                seen.push(serde_json::from_slice(&buf).unwrap());
                s.write_all(a.to_string().as_bytes()).unwrap();
            }
            seen
        });
        (sock, h)
    }

    fn puppet(p: SqlitePool, sock: PathBuf, root: Option<&str>) -> Maintenance {
        let mut cfg = PluginMaintenanceConfig::default();
        cfg.puppet_reports.root = root.map(PathBuf::from);
        Maintenance::new(p, cfg, None).for_tests(sock, Some(now()))
    }

    #[test]
    fn puppet_shapes() {
        assert!(puppet_report_shape("node.example.com/202601011200.json").is_ok());
        assert!(puppet_report_shape("n/20260101120000.json").is_ok());
        for bad in [
            "../x.json",
            "/etc/passwd",
            "n/../../x.json",
            "n\\x/202601011200.json",
            "n/202601011200.json\0",
            "n//202601011200.json",
        ] {
            assert_eq!(puppet_report_shape(bad), Err("outside_root"), "{bad:?}");
        }
        for bad in [
            "n/sub/202601011200.json",
            "202601011200.json",
            "n/notes.txt",
            "n/202601011200.yaml",
            ".hidden/202601011200.json",
            "-n/202601011200.json",
            "n/20260101120.json",
        ] {
            assert_eq!(puppet_report_shape(bad), Err("pattern_mismatch"), "{bad:?}");
        }
        assert!(puppet_dir_shape("node1").is_ok());
        assert_eq!(puppet_dir_shape("a/b"), Err("pattern_mismatch"));
        assert_eq!(puppet_dir_shape(".."), Err("outside_root"));
    }

    #[tokio::test]
    async fn puppet_area_not_configured_cases() {
        let p = pool().await;
        let dir = sock_dir();
        let c = ctx(HandlerKind::Job);
        let delete =
            json!({"area":"puppet_reports","paths":["n/202601011200.json"],"before":ago(10)});
        // root unset
        let m = puppet(p.clone(), dir.path().join("none.sock"), None);
        assert_eq!(
            m.files_delete(&c, &delete).await.unwrap_err().code,
            "not_configured"
        );
        assert_eq!(
            m.files_list(&json!({"area":"puppet_reports"}))
                .await
                .unwrap_err()
                .code,
            "not_configured"
        );
        // helper unreachable
        let m = puppet(
            p.clone(),
            dir.path().join("none.sock"),
            Some("/srv/reports"),
        );
        assert_eq!(
            m.files_delete(&c, &delete).await.unwrap_err().code,
            "not_configured"
        );
        // helper has another root
        let (sock, h) = fake_helper(
            dir.path(),
            vec![
                json!({"ok":true,"version":1,"root":"/other","floor_days":7,"min_dir_age_hours":24}),
            ],
        );
        let m = puppet(p.clone(), sock, Some("/srv/reports"));
        assert_eq!(
            m.files_delete(&c, &delete).await.unwrap_err().code,
            "not_configured"
        );
        h.join().unwrap();
        // helper answers not_configured
        let (sock, h) = fake_helper(
            dir.path(),
            vec![json!({"ok":false,"error":"not_configured"})],
        );
        let m = puppet(p, sock, Some("/srv/reports"));
        assert_eq!(
            m.files_delete(&c, &delete).await.unwrap_err().code,
            "not_configured"
        );
        h.join().unwrap();
    }

    fn check_ok() -> Value {
        json!({"ok":true,"version":1,"root":"/srv/reports","floor_days":7,"min_dir_age_hours":24})
    }

    #[tokio::test]
    async fn puppet_delete_forwards_only_valid_items_and_checks_the_answer() {
        let p = pool().await;
        let dir = sock_dir();
        let c = ctx(HandlerKind::Job);
        let good = "n1/202601011200.json";
        let before = ago(10);
        let (sock, h) = fake_helper(
            dir.path(),
            vec![
                check_ok(),
                json!({"ok":true,"dry_run":false,"deleted":[good],"dirs_removed":["n2"],
                       "skipped":[],"counts":{"deleted":1,"dirs_removed":1,"skipped":0}}),
            ],
        );
        let m = puppet(p.clone(), sock, Some("/srv/reports"));
        let r = m
            .files_delete(
                &c,
                &json!({"area":"puppet_reports","before":before,
                        "paths":[good,"../x.json","/etc/passwd",good],"dirs":["n2"]}),
            )
            .await
            .unwrap();
        let seen = h.join().unwrap();
        assert_eq!(seen[1]["command"], "delete");
        assert_eq!(
            seen[1]["paths"],
            json!([good]),
            "escapes never reach the helper"
        );
        assert_eq!(seen[1]["dirs"], json!(["n2"]));
        assert_eq!(
            r["counts"],
            json!({"deleted":1,"dirs_removed":1,"skipped":3})
        );
        assert_eq!(audit_count(&p, "maintenance.files_deleted").await, 1);

        // a helper that leaves an item out, or invents one, is not trusted
        for answer in [
            json!({"ok":true,"dry_run":false,"deleted":[],"dirs_removed":[],"skipped":[]}),
            json!({"ok":true,"dry_run":false,"deleted":[good,"x/202601011200.json"],"dirs_removed":[],"skipped":[]}),
            json!({"ok":true,"dry_run":false,"deleted":[],"dirs_removed":[],"skipped":[{"path":good,"reason":"weird"}]}),
            json!({"ok":true,"dry_run":true,"deleted":[good],"dirs_removed":[],"skipped":[]}),
        ] {
            let (sock, h) = fake_helper(dir.path(), vec![check_ok(), answer]);
            let m = puppet(p.clone(), sock, Some("/srv/reports"));
            let e = m
                .files_delete(
                    &c,
                    &json!({"area":"puppet_reports","before":before,"paths":[good]}),
                )
                .await
                .unwrap_err();
            assert_eq!(e.code, "failed");
            h.join().unwrap();
            std::fs::remove_file(dir.path().join("h.sock")).ok();
        }
    }

    #[tokio::test]
    async fn puppet_list_is_passed_through_and_validated() {
        let p = pool().await;
        let dir = sock_dir();
        let (sock, h) = fake_helper(
            dir.path(),
            vec![
                check_ok(),
                json!({"ok":true,"entries":[{"path":"n1","kind":"dir","size":0,"modified_at":"2026-01-01T00:00:00Z","children":1}],"next_cursor":null}),
            ],
        );
        let m = puppet(p, sock, Some("/srv/reports"));
        let l = m
            .files_list(&json!({"area":"puppet_reports","limit":10}))
            .await
            .unwrap();
        assert_eq!(l["entries"][0]["path"], "n1");
        let seen = h.join().unwrap();
        assert_eq!(seen[1], json!({"command":"list","cursor":null,"limit":10}));
    }
}
