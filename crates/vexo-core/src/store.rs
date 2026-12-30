use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use rusqlite::{Connection, params};
use vexo_protocol::{SummaryCard, TraceRecord, TraceStep};

pub struct TraceStore {
    conn: Connection,
}

impl TraceStore {
    pub fn open_default() -> Result<Self> {
        let dir = dirs::data_local_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("/tmp"))
            .join("vexo");
        fs::create_dir_all(&dir).with_context(|| format!("failed to create {}", dir.display()))?;
        let path = dir.join("traces.db");
        let conn = Connection::open(&path)
            .with_context(|| format!("failed to open trace db {}", path.display()))?;
        let store = Self { conn };
        store.init_schema()?;
        Ok(store)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self> {
        let store = Self {
            conn: Connection::open_in_memory()?,
        };
        store.init_schema()?;
        Ok(store)
    }

    fn init_schema(&self) -> Result<()> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS traces (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                created_at TEXT NOT NULL,
                model TEXT NOT NULL,
                prompt TEXT NOT NULL,
                thinking TEXT NOT NULL,
                steps_json TEXT NOT NULL,
                summary_json TEXT NOT NULL,
                prompt_tokens INTEGER,
                completion_tokens INTEGER
            );",
        )?;
        Ok(())
    }

    pub fn insert_record(&self, record: &TraceRecord) -> Result<i64> {
        let steps_json = serde_json::to_string(&record.steps)?;
        let summary_json = serde_json::to_string(&record.summary)?;
        self.conn.execute(
            "INSERT INTO traces (
                created_at, model, prompt, thinking, steps_json, summary_json,
                prompt_tokens, completion_tokens
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                record.created_at,
                record.model,
                record.prompt,
                record.thinking,
                steps_json,
                summary_json,
                record.prompt_tokens,
                record.completion_tokens,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn get_trace(&self, id: i64) -> Result<Option<TraceRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, created_at, model, prompt, thinking, steps_json, summary_json,
                    prompt_tokens, completion_tokens
             FROM traces WHERE id = ?1",
        )?;
        let mut rows = stmt.query(params![id])?;
        if let Some(row) = rows.next()? {
            Ok(Some(row_to_record(row)?))
        } else {
            Ok(None)
        }
    }

    pub fn get_latest(&self) -> Result<Option<TraceRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, created_at, model, prompt, thinking, steps_json, summary_json,
                    prompt_tokens, completion_tokens
             FROM traces ORDER BY id DESC LIMIT 1",
        )?;
        let mut rows = stmt.query([])?;
        if let Some(row) = rows.next()? {
            Ok(Some(row_to_record(row)?))
        } else {
            Ok(None)
        }
    }

    pub fn list_recent(&self, limit: usize) -> Result<Vec<TraceRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, created_at, model, prompt, thinking, steps_json, summary_json,
                    prompt_tokens, completion_tokens
             FROM traces ORDER BY id DESC LIMIT ?1",
        )?;
        let mut rows = stmt.query(params![limit as i64])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(row_to_record(row)?);
        }
        Ok(out)
    }
}

fn row_to_record(row: &rusqlite::Row<'_>) -> Result<TraceRecord> {
    let steps_json: String = row.get(5)?;
    let summary_json: String = row.get(6)?;
    let steps: Vec<TraceStep> = serde_json::from_str(&steps_json)?;
    let summary: SummaryCard = serde_json::from_str(&summary_json)?;
    Ok(TraceRecord {
        id: row.get(0)?,
        created_at: row.get(1)?,
        model: row.get(2)?,
        prompt: row.get(3)?,
        thinking: row.get(4)?,
        steps,
        summary,
        prompt_tokens: row.get(7)?,
        completion_tokens: row.get(8)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inserts_and_reads_trace_records() {
        let store = TraceStore::open_in_memory().unwrap();
        let rec = TraceRecord {
            id: 0,
            created_at: "2026-12-29T01:00:00Z".to_string(),
            model: "test-model".to_string(),
            prompt: "check disk".to_string(),
            thinking: "checking df".to_string(),
            steps: vec![TraceStep {
                tool: "bash".to_string(),
                intent: "Check disk usage".to_string(),
                command: Some("df -h".to_string()),
                exit_code: Some(0),
                output: "/dev/sda1 10G 4G 6G 40% /".to_string(),
                ok: true,
            }],
            summary: SummaryCard {
                summary: "Disk usage is fine.".to_string(),
                details: vec!["Root is 40% full.".to_string()],
                next_step: None,
                steps_count: 1,
                tool_counts: vec![("bash".to_string(), 1)],
                elapsed_ms: 420,
                trace_id: 0,
                ctx_saved_bytes: 0,
                file_changes: Vec::new(),
                undo_session_id: None,
            },
            prompt_tokens: Some(450),
            completion_tokens: Some(32),
        };
        let id = store.insert_record(&rec).unwrap();
        assert_eq!(id, 1);
        let loaded = store.get_trace(id).unwrap().unwrap();
        assert_eq!(loaded.prompt, "check disk");
        assert_eq!(loaded.steps.len(), 1);
        assert_eq!(store.get_latest().unwrap().unwrap().id, 1);
    }
}
