use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, bail};
use chrono::Utc;
use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

const MAX_SNAPSHOT_FILES: usize = 300;
const MAX_SNAPSHOT_FILE_BYTES: usize = 128 * 1024;
const MAX_SNAPSHOT_TOTAL_BYTES: usize = 12 * 1024 * 1024;
const MAX_SNAPSHOT_DEPTH: usize = 4;
const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".venv",
    "venv",
    "__pycache__",
    "dist",
    "build",
];

static UNDO_SEQ: AtomicU64 = AtomicU64::new(1);

pub struct UndoStore {
    conn: Mutex<Connection>,
    blobs_dir: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UndoTarget {
    LatestSession,
    Session(i64),
    Step(i64),
}

#[derive(Debug, Clone)]
pub struct UndoStepSummary {
    pub id: i64,
    pub step_seq: usize,
    pub tool: String,
    pub intent: String,
    pub status: String,
    pub files: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
pub struct UndoSessionSummary {
    pub id: i64,
    pub created_at: String,
    pub cwd: String,
    pub prompt: String,
    pub status: String,
    pub steps: Vec<UndoStepSummary>,
    pub unique_files: usize,
}

#[derive(Debug, Clone)]
pub struct UndoAction {
    pub path: PathBuf,
    pub kind: String,
    pub detail: String,
}

#[derive(Debug, Clone)]
pub struct UndoPreview {
    pub scope_label: String,
    pub session_id: i64,
    pub prompt: String,
    pub created_at: String,
    pub steps_reverted: usize,
    pub actions: Vec<UndoAction>,
}

impl UndoPreview {
    pub fn format_human(&self) -> String {
        let mut out = format!(
            "Undo scope: {}\nSession #{} ({}) | Prompt: {}\n",
            self.scope_label,
            self.session_id,
            self.created_at,
            clip(&self.prompt, 72)
        );
        if self.actions.is_empty() {
            out.push_str("No remaining file changes to restore.");
            return out;
        }
        out.push_str(&format!(
            "Will affect {} file(s) across {} step(s):\n",
            self.actions.len(),
            self.steps_reverted
        ));
        for act in &self.actions {
            let marker = match act.kind.as_str() {
                "revert" => "revert",
                "delete_created" => "remove",
                "recreate_deleted" => "recreate",
                "chmod" => "chmod",
                _ => "restore",
            };
            out.push_str(&format!(
                "  [{marker}] {} ({})\n",
                act.path.display(),
                act.detail
            ));
        }
        out
    }
}

#[derive(Debug, Clone)]
pub struct UndoRestoreReport {
    pub scope_label: String,
    pub files_restored: usize,
    pub files_deleted: usize,
    pub steps_reverted: usize,
}

#[derive(Debug, Clone)]
struct StoredEntry {
    path: PathBuf,
    before_existed: bool,
    before_blob: Option<String>,
    before_mode: Option<u32>,
    after_existed: bool,
    after_blob: Option<String>,
    after_mode: Option<u32>,
}

impl UndoStore {
    pub fn open_default() -> Result<Self> {
        let dir = dirs::data_local_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("/tmp"))
            .join("vexo")
            .join("undo");
        Self::open_at(&dir)
    }

    pub fn open_at(root: &Path) -> Result<Self> {
        fs::create_dir_all(root).with_context(|| format!("failed to create {}", root.display()))?;
        let blobs_dir = root.join("blobs");
        fs::create_dir_all(&blobs_dir)?;
        let db_path = root.join("undo.db");
        let conn = Connection::open(&db_path)
            .with_context(|| format!("failed to open undo db {}", db_path.display()))?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS undo_sessions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                created_at TEXT NOT NULL,
                cwd TEXT NOT NULL,
                prompt TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'active'
            );
            CREATE TABLE IF NOT EXISTS undo_steps (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id INTEGER NOT NULL,
                step_seq INTEGER NOT NULL,
                tool TEXT NOT NULL,
                intent TEXT NOT NULL,
                created_at TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'active'
            );
            CREATE TABLE IF NOT EXISTS undo_entries (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                step_id INTEGER NOT NULL,
                session_id INTEGER NOT NULL,
                path TEXT NOT NULL,
                change_kind TEXT NOT NULL,
                before_existed INTEGER NOT NULL,
                before_blob TEXT,
                before_mode INTEGER,
                after_existed INTEGER NOT NULL,
                after_blob TEXT,
                after_mode INTEGER,
                status TEXT NOT NULL DEFAULT 'active'
            );",
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
            blobs_dir,
        })
    }

    pub fn begin_session(&self, cwd: &Path, prompt: &str) -> Result<i64> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("undo lock poisoned"))?;
        conn.execute(
            "INSERT INTO undo_sessions (created_at, cwd, prompt, status) VALUES (?1, ?2, ?3, 'active')",
            params![Utc::now().to_rfc3339(), cwd.display().to_string(), prompt],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn cleanup_if_empty(&self, session_id: i64) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("undo lock poisoned"))?;
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM undo_entries WHERE session_id = ?1",
            params![session_id],
            |r| r.get(0),
        )?;
        if count == 0 {
            conn.execute(
                "DELETE FROM undo_steps WHERE session_id = ?1",
                params![session_id],
            )?;
            conn.execute(
                "DELETE FROM undo_sessions WHERE id = ?1",
                params![session_id],
            )?;
        }
        Ok(())
    }

    pub fn begin_step(
        &self,
        session_id: i64,
        step_seq: usize,
        tool: &str,
        intent: &str,
    ) -> Result<i64> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("undo lock poisoned"))?;
        conn.execute(
            "INSERT INTO undo_steps (session_id, step_seq, tool, intent, created_at, status)
             VALUES (?1, ?2, ?3, ?4, ?5, 'active')",
            params![
                session_id,
                step_seq as i64,
                tool,
                clip(intent, 140),
                Utc::now().to_rfc3339()
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn prune_empty_step(&self, step_id: i64) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("undo lock poisoned"))?;
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM undo_entries WHERE step_id = ?1",
            params![step_id],
            |r| r.get(0),
        )?;
        if count == 0 {
            conn.execute("DELETE FROM undo_steps WHERE id = ?1", params![step_id])?;
        }
        Ok(())
    }

    pub fn record_file_change(
        &self,
        session_id: i64,
        step_id: i64,
        path: &Path,
        before: Option<(&[u8], u32)>,
        after: Option<(&[u8], u32)>,
    ) -> Result<bool> {
        let before_blob = match before {
            Some((bytes, _)) => Some(self.write_blob(bytes)?),
            None => None,
        };
        let after_blob = match after {
            Some((bytes, _)) => Some(self.write_blob(bytes)?),
            None => None,
        };
        let before_mode = before.map(|(_, m)| m & 0o777);
        let after_mode = after.map(|(_, m)| m & 0o777);

        if before_blob == after_blob && before_mode == after_mode {
            return Ok(false);
        }

        let change_kind = match (&before_blob, &after_blob) {
            (None, Some(_)) => "created",
            (Some(_), None) => "deleted",
            (Some(b), Some(a)) if b != a => "modified",
            _ => "chmodded",
        };

        let abs = lexical_abs(path);
        let conn = self
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("undo lock poisoned"))?;
        conn.execute(
            "INSERT INTO undo_entries (
                step_id, session_id, path, change_kind,
                before_existed, before_blob, before_mode,
                after_existed, after_blob, after_mode, status
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'active')",
            params![
                step_id,
                session_id,
                abs.display().to_string(),
                change_kind,
                i64::from(before.is_some()),
                before_blob,
                before_mode.map(i64::from),
                i64::from(after.is_some()),
                after_blob,
                after_mode.map(i64::from),
            ],
        )?;
        Ok(true)
    }

    pub fn list_sessions(&self, limit: usize) -> Result<Vec<UndoSessionSummary>> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("undo lock poisoned"))?;
        let lim = limit.clamp(1, 50) as i64;
        let mut stmt = conn.prepare(
            "SELECT s.id, s.created_at, s.cwd, s.prompt, s.status
             FROM undo_sessions s
             WHERE s.status = 'active'
               AND EXISTS (SELECT 1 FROM undo_entries e WHERE e.session_id = s.id AND e.status = 'active')
             ORDER BY s.id DESC LIMIT ?1",
        )?;
        let mut sessions = Vec::new();
        let rows = stmt.query_map(params![lim], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;
        for row in rows {
            let (id, created_at, cwd, prompt, status) = row?;
            let mut s_stmt = conn.prepare(
                "SELECT id, step_seq, tool, intent, status
                 FROM undo_steps
                 WHERE session_id = ?1 AND status = 'active'
                 ORDER BY step_seq ASC, id ASC",
            )?;
            let mut steps = Vec::new();
            let mut unique_paths = BTreeMap::new();
            let s_rows = s_stmt.query_map(params![id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })?;
            for sr in s_rows {
                let (sid, seq, tool, intent, st_status) = sr?;
                let mut e_stmt = conn.prepare(
                    "SELECT path, change_kind FROM undo_entries
                     WHERE step_id = ?1 AND status = 'active' ORDER BY id ASC",
                )?;
                let files: Vec<(String, String)> = e_stmt
                    .query_map(params![sid], |er| Ok((er.get(0)?, er.get(1)?)))?
                    .flatten()
                    .collect();
                for (p, _) in &files {
                    unique_paths.insert(p.clone(), ());
                }
                steps.push(UndoStepSummary {
                    id: sid,
                    step_seq: seq.max(0) as usize,
                    tool,
                    intent,
                    status: st_status,
                    files,
                });
            }
            sessions.push(UndoSessionSummary {
                id,
                created_at,
                cwd,
                prompt,
                status,
                steps,
                unique_files: unique_paths.len(),
            });
        }
        Ok(sessions)
    }

    pub fn preview_restore(&self, target: UndoTarget) -> Result<UndoPreview> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("undo lock poisoned"))?;
        let resolved = resolve_target(&conn, target)?;

        let (created_at, prompt) = conn.query_row(
            "SELECT created_at, prompt FROM undo_sessions WHERE id = ?1",
            params![resolved.session_id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )?;

        let entries = fetch_scope_entries(&conn, resolved.session_id, resolved.min_step_id)?;
        let actions = plan_actions_from_entries(&entries);
        Ok(UndoPreview {
            scope_label: resolved.label,
            session_id: resolved.session_id,
            prompt,
            created_at,
            steps_reverted: resolved.step_ids.len(),
            actions,
        })
    }

    pub fn apply_restore(&self, target: UndoTarget) -> Result<UndoRestoreReport> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("undo lock poisoned"))?;
        let resolved = resolve_target(&conn, target)?;
        let entries = fetch_scope_entries(&conn, resolved.session_id, resolved.min_step_id)?;
        let desired = collapse_per_path(&entries);

        let mut files_restored = 0usize;
        let mut files_deleted = 0usize;
        for (path, (blob, mode)) in &desired {
            match blob {
                None => {
                    if path.exists() {
                        fs::remove_file(path)
                            .with_context(|| format!("failed to remove {}", path.display()))?;
                    }
                    files_deleted += 1;
                }
                Some(hex) => {
                    let bytes = self.read_blob(hex)?;
                    if let Some(parent) = path.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    atomic_write_bytes(path, &bytes, mode.unwrap_or(0o644))?;
                    files_restored += 1;
                }
            }
        }

        for &step_id in &resolved.step_ids {
            conn.execute(
                "UPDATE undo_entries SET status = 'reverted' WHERE step_id = ?1 AND status = 'active'",
                params![step_id],
            )?;
            conn.execute(
                "UPDATE undo_steps SET status = 'reverted' WHERE id = ?1",
                params![step_id],
            )?;
        }
        let remaining: i64 = conn.query_row(
            "SELECT COUNT(*) FROM undo_entries WHERE session_id = ?1 AND status = 'active'",
            params![resolved.session_id],
            |r| r.get(0),
        )?;
        if remaining == 0 {
            conn.execute(
                "UPDATE undo_sessions SET status = 'reverted' WHERE id = ?1",
                params![resolved.session_id],
            )?;
        }

        Ok(UndoRestoreReport {
            scope_label: resolved.label,
            files_restored,
            files_deleted,
            steps_reverted: resolved.step_ids.len(),
        })
    }

    fn write_blob(&self, bytes: &[u8]) -> Result<String> {
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        let digest = hasher.finalize();
        let hex = hex_encode(&digest);
        let path = self.blobs_dir.join(&hex);
        if !path.exists() {
            let tmp = self.blobs_dir.join(format!(
                ".tmp-{}-{}",
                std::process::id(),
                UNDO_SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            {
                let mut f = File::create(&tmp)?;
                f.write_all(bytes)?;
            }
            fs::rename(&tmp, &path)?;
        }
        Ok(hex)
    }

    fn read_blob(&self, hex: &str) -> Result<Vec<u8>> {
        fs::read(self.blobs_dir.join(hex))
            .with_context(|| format!("missing undo blob {hex} in {}", self.blobs_dir.display()))
    }
}

struct ResolvedTarget {
    session_id: i64,
    min_step_id: i64,
    step_ids: Vec<i64>,
    label: String,
}

fn resolve_target(conn: &Connection, target: UndoTarget) -> Result<ResolvedTarget> {
    match target {
        UndoTarget::LatestSession => {
            let sid: i64 = conn
                .query_row(
                    "SELECT s.id FROM undo_sessions s
                     WHERE s.status = 'active'
                       AND EXISTS (SELECT 1 FROM undo_entries e WHERE e.session_id = s.id AND e.status = 'active')
                     ORDER BY s.id DESC LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .context("no active undo sessions with file changes found")?;
            let step_ids = active_step_ids(conn, sid, 0)?;
            Ok(ResolvedTarget {
                session_id: sid,
                min_step_id: 0,
                step_ids,
                label: format!("full latest session #{sid}"),
            })
        }
        UndoTarget::Session(sid) => {
            let exists: i64 = conn.query_row(
                "SELECT COUNT(*) FROM undo_entries WHERE session_id = ?1 AND status = 'active'",
                params![sid],
                |r| r.get(0),
            )?;
            if exists == 0 {
                bail!("session #{sid} has no active changes to undo");
            }
            let step_ids = active_step_ids(conn, sid, 0)?;
            Ok(ResolvedTarget {
                session_id: sid,
                min_step_id: 0,
                step_ids,
                label: format!("full session #{sid}"),
            })
        }
        UndoTarget::Step(step_id) => {
            let (sid, seq): (i64, i64) = conn
                .query_row(
                    "SELECT session_id, step_seq FROM undo_steps WHERE id = ?1",
                    params![step_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .with_context(|| format!("step #{step_id} not found in undo history"))?;
            let entry_count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM undo_entries WHERE session_id = ?1 AND step_id >= ?2 AND status = 'active'",
                params![sid, step_id],
                |r| r.get(0),
            )?;
            if entry_count == 0 {
                bail!(
                    "step #{step_id} (step {seq} in session #{sid}) has no active changes to undo"
                );
            }
            let step_ids = active_step_ids(conn, sid, step_id)?;
            Ok(ResolvedTarget {
                session_id: sid,
                min_step_id: step_id,
                step_ids,
                label: format!("step #{step_id} (seq {seq}) and later steps in session #{sid}"),
            })
        }
    }
}

fn active_step_ids(conn: &Connection, session_id: i64, min_step_id: i64) -> Result<Vec<i64>> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT step_id FROM undo_entries
         WHERE session_id = ?1 AND step_id >= ?2 AND status = 'active'
         ORDER BY step_id ASC",
    )?;
    let ids = stmt
        .query_map(params![session_id, min_step_id], |r| r.get::<_, i64>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(ids)
}

fn fetch_scope_entries(
    conn: &Connection,
    session_id: i64,
    min_step_id: i64,
) -> Result<Vec<StoredEntry>> {
    let mut stmt = conn.prepare(
        "SELECT e.path, e.before_existed, e.before_blob, e.before_mode,
                e.after_existed, e.after_blob, e.after_mode
         FROM undo_entries e
         WHERE e.session_id = ?1 AND e.step_id >= ?2 AND e.status = 'active'
         ORDER BY e.id DESC",
    )?;
    let rows = stmt.query_map(params![session_id, min_step_id], |r| {
        Ok(StoredEntry {
            path: PathBuf::from(r.get::<_, String>(0)?),
            before_existed: r.get::<_, i64>(1)? != 0,
            before_blob: r.get(2)?,
            before_mode: r.get::<_, Option<i64>>(3)?.map(|v| v as u32),
            after_existed: r.get::<_, i64>(4)? != 0,
            after_blob: r.get(5)?,
            after_mode: r.get::<_, Option<i64>>(6)?.map(|v| v as u32),
        })
    })?;
    Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
}

struct PathUndoState {
    after_blob: Option<String>,
    after_mode: Option<u32>,
    before_blob: Option<String>,
    before_mode: Option<u32>,
}

fn collapse_per_path_meta(entries: &[StoredEntry]) -> BTreeMap<PathBuf, PathUndoState> {
    let mut map: BTreeMap<PathBuf, PathUndoState> = BTreeMap::new();
    for e in entries {
        // entries arrive ordered newest -> oldest (id DESC)
        let entry_after = if e.after_existed {
            e.after_blob.clone()
        } else {
            None
        };
        let entry_before = if e.before_existed {
            e.before_blob.clone()
        } else {
            None
        };
        map.entry(e.path.clone())
            .and_modify(|slot| {
                // Overwrite desired target with the earlier `before` state.
                slot.before_blob = entry_before.clone();
                slot.before_mode = e.before_mode;
            })
            .or_insert(PathUndoState {
                after_blob: entry_after,
                after_mode: e.after_mode,
                before_blob: entry_before,
                before_mode: e.before_mode,
            });
    }
    map
}

fn plan_actions_from_entries(entries: &[StoredEntry]) -> Vec<UndoAction> {
    let meta = collapse_per_path_meta(entries);
    let mut actions = Vec::new();
    for (path, st) in meta {
        let (kind, detail) = match (&st.after_blob, &st.before_blob) {
            (Some(_), None) => (
                "delete_created".to_string(),
                "remove file created during session".to_string(),
            ),
            (None, Some(_)) => (
                "recreate_deleted".to_string(),
                "recreate deleted file".to_string(),
            ),
            (Some(a), Some(b)) if a != b => {
                ("revert".to_string(), "restore previous content".to_string())
            }
            _ if st.after_mode != st.before_mode => (
                "chmod".to_string(),
                format!(
                    "restore mode {:o} -> {:o}",
                    st.after_mode.unwrap_or(0),
                    st.before_mode.unwrap_or(0)
                ),
            ),
            _ => continue,
        };
        actions.push(UndoAction { path, kind, detail });
    }
    actions
}

fn collapse_per_path(entries: &[StoredEntry]) -> BTreeMap<PathBuf, (Option<String>, Option<u32>)> {
    let meta = collapse_per_path_meta(entries);
    let mut out = BTreeMap::new();
    for (path, st) in meta {
        let no_op = match (&st.after_blob, &st.before_blob) {
            (Some(a), Some(b)) if a == b && st.after_mode == st.before_mode => true,
            (None, None) => true,
            _ => false,
        };
        if no_op {
            continue;
        }
        out.insert(path, (st.before_blob, st.before_mode));
    }
    out
}

pub struct PreStepSnapshot {
    root: PathBuf,
    files: HashMap<PathBuf, (u32, Vec<u8>)>,
}

impl PreStepSnapshot {
    pub fn capture(root: &Path) -> Self {
        let root_abs = fs::canonicalize(root).unwrap_or_else(|_| lexical_abs(root));
        let mut files = HashMap::new();
        let mut total_bytes = 0usize;
        for entry in WalkDir::new(&root_abs)
            .max_depth(MAX_SNAPSHOT_DEPTH)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| !should_skip_snapshot_dir(e))
            .flatten()
        {
            if files.len() >= MAX_SNAPSHOT_FILES {
                break;
            }
            if !entry.file_type().is_file() {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.len() as usize > MAX_SNAPSHOT_FILE_BYTES {
                continue;
            }
            if total_bytes + meta.len() as usize > MAX_SNAPSHOT_TOTAL_BYTES {
                break;
            }
            let Ok(rel) = entry.path().strip_prefix(&root_abs) else {
                continue;
            };
            let Ok(bytes) = fs::read(entry.path()) else {
                continue;
            };
            total_bytes += bytes.len();
            files.insert(
                rel.to_path_buf(),
                (meta.permissions().mode() & 0o777, bytes),
            );
        }
        Self {
            root: root_abs,
            files,
        }
    }

    pub fn record_diff(&self, store: &UndoStore, session_id: i64, step_id: i64) -> Result<usize> {
        let after = Self::capture(&self.root);
        let mut recorded = 0usize;
        let mut all_paths: Vec<&PathBuf> = self.files.keys().chain(after.files.keys()).collect();
        all_paths.sort();
        all_paths.dedup();

        for rel in all_paths {
            let before_val = self.files.get(rel);
            let after_val = after.files.get(rel);
            if before_val == after_val {
                continue;
            }
            let abs = self.root.join(rel);
            let before_arg = before_val.map(|(m, b)| (b.as_slice(), *m));
            let after_arg = after_val.map(|(m, b)| (b.as_slice(), *m));
            if store.record_file_change(session_id, step_id, &abs, before_arg, after_arg)? {
                recorded += 1;
            }
        }
        Ok(recorded)
    }
}

fn should_skip_snapshot_dir(entry: &walkdir::DirEntry) -> bool {
    if entry.depth() == 0 || !entry.file_type().is_dir() {
        return false;
    }
    let name = entry.file_name().to_string_lossy();
    SKIP_DIRS.iter().any(|s| name == *s) || name.starts_with(".vexo-shadow-")
}

fn atomic_write_bytes(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(
        ".vexo-undo-{}-{}",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("f"),
        UNDO_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    {
        let mut f = File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::set_permissions(&tmp, fs::Permissions::from_mode(mode & 0o777))?;
    fs::rename(&tmp, path)?;
    Ok(())
}

fn lexical_abs(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(3)).collect();
    out.push_str("...");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "vexo-undo-test-{tag}-{}-{}",
            std::process::id(),
            UNDO_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn step_and_session_undo_preview_and_restore_work_end_to_end() {
        let root = tmp_dir("store");
        let ws = tmp_dir("ws");
        let store = UndoStore::open_at(&root).unwrap();
        let sid = store.begin_session(&ws, "Refactor config").unwrap();

        let file_a = ws.join("a.txt");
        let file_b = ws.join("b.txt");
        let file_c = ws.join("c.txt");
        fs::write(&file_b, "v1").unwrap();
        fs::write(&file_c, "c-original").unwrap();

        // Step 1: create a.txt (0644), modify b.txt v1 -> v2.
        let st1 = store
            .begin_step(sid, 1, "file", "Create A and edit B")
            .unwrap();
        fs::write(&file_a, "a-v1").unwrap();
        fs::set_permissions(&file_a, fs::Permissions::from_mode(0o644)).unwrap();
        store
            .record_file_change(sid, st1, &file_a, None, Some((b"a-v1", 0o644)))
            .unwrap();
        fs::write(&file_b, "v2").unwrap();
        store
            .record_file_change(
                sid,
                st1,
                &file_b,
                Some((b"v1", 0o644)),
                Some((b"v2", 0o644)),
            )
            .unwrap();

        // Step 2: modify b.txt v2 -> v3, delete c.txt.
        let st2 = store
            .begin_step(sid, 2, "file", "Edit B and delete C")
            .unwrap();
        fs::write(&file_b, "v3").unwrap();
        store
            .record_file_change(
                sid,
                st2,
                &file_b,
                Some((b"v2", 0o644)),
                Some((b"v3", 0o644)),
            )
            .unwrap();
        fs::remove_file(&file_c).unwrap();
        store
            .record_file_change(sid, st2, &file_c, Some((b"c-original", 0o644)), None)
            .unwrap();

        // Step 3: chmod a.txt 0644 -> 0755.
        let st3 = store
            .begin_step(sid, 3, "bash", "Chmod A executable")
            .unwrap();
        fs::set_permissions(&file_a, fs::Permissions::from_mode(0o755)).unwrap();
        store
            .record_file_change(
                sid,
                st3,
                &file_a,
                Some((b"a-v1", 0o644)),
                Some((b"a-v1", 0o755)),
            )
            .unwrap();

        // Preview undoing from step 2 (reverts step 2 and later step 3, keeps step 1).
        let preview_step2 = store.preview_restore(UndoTarget::Step(st2)).unwrap();
        let human = preview_step2.format_human();
        assert!(human.contains("step #2"), "human: {human}");
        assert!(human.contains("b.txt"), "human: {human}");
        assert!(human.contains("c.txt"), "human: {human}");
        assert!(human.contains("a.txt"), "human: {human}");

        // Apply step 2 restore: b.txt -> v2, c.txt recreated, a.txt mode -> 0644. a.txt still exists.
        let rep2 = store.apply_restore(UndoTarget::Step(st2)).unwrap();
        assert_eq!(rep2.steps_reverted, 2);
        assert_eq!(fs::read_to_string(&file_b).unwrap(), "v2");
        assert_eq!(fs::read_to_string(&file_c).unwrap(), "c-original");
        assert_eq!(
            fs::metadata(&file_a).unwrap().permissions().mode() & 0o777,
            0o644
        );

        // Now undo full session: step 1 remains active, so B -> v1, A (created in step 1) deleted!
        let rep_all = store.apply_restore(UndoTarget::Session(sid)).unwrap();
        assert_eq!(rep_all.steps_reverted, 1);
        assert_eq!(fs::read_to_string(&file_b).unwrap(), "v1");
        assert!(!file_a.exists());
        assert_eq!(fs::read_to_string(&file_c).unwrap(), "c-original");

        // No active sessions remain.
        assert!(store.list_sessions(10).unwrap().is_empty());

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn pre_step_snapshot_tracks_shell_style_mutations() {
        let root = tmp_dir("snapstore");
        let ws = tmp_dir("snapws");
        let store = UndoStore::open_at(&root).unwrap();
        let sid = store.begin_session(&ws, "Shell change").unwrap();

        let f1 = ws.join("cfg.ini");
        let f2 = ws.join("old.log");
        fs::write(&f1, "port=80\n").unwrap();
        fs::write(&f2, "line1\n").unwrap();

        let snap = PreStepSnapshot::capture(&ws);
        let st = store
            .begin_step(sid, 1, "bash", "Edit cfg and remove old log")
            .unwrap();
        fs::write(&f1, "port=8080\n").unwrap();
        fs::remove_file(&f2).unwrap();
        fs::write(ws.join("new.txt"), "created\n").unwrap();

        let n = snap.record_diff(&store, sid, st).unwrap();
        assert_eq!(n, 3);

        let preview = store.preview_restore(UndoTarget::LatestSession).unwrap();
        assert_eq!(preview.actions.len(), 3);
        store.apply_restore(UndoTarget::LatestSession).unwrap();

        assert_eq!(fs::read_to_string(&f1).unwrap(), "port=80\n");
        assert_eq!(fs::read_to_string(&f2).unwrap(), "line1\n");
        assert!(!ws.join("new.txt").exists());

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&ws);
    }
}
