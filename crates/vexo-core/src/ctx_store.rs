use anyhow::{Context, Result};
use rusqlite::{Connection, params};

const INGEST_BYTE_THRESHOLD: usize = 4800;
const INGEST_LINE_THRESHOLD: usize = 110;
const CHUNK_LINES: usize = 35;

pub struct CtxStore {
    conn: Connection,
    next_id: usize,
    total_raw_bytes: usize,
    total_digest_bytes: usize,
    sources: Vec<(String, String, usize)>,
}

impl CtxStore {
    pub fn new() -> Result<Self> {
        let conn = Connection::open_in_memory().context("failed to open in-memory sqlite")?;
        conn.execute_batch(
            "CREATE TABLE chunks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                source_id TEXT NOT NULL,
                label TEXT NOT NULL,
                chunk_idx INTEGER NOT NULL,
                heading TEXT NOT NULL,
                content TEXT NOT NULL
            );
            CREATE VIRTUAL TABLE chunks_fts USING fts5(
                heading,
                content,
                content='chunks',
                content_rowid='id',
                tokenize='porter unicode61'
            );",
        )?;
        Ok(Self {
            conn,
            next_id: 1,
            total_raw_bytes: 0,
            total_digest_bytes: 0,
            sources: Vec::new(),
        })
    }

    pub fn saved_bytes(&self) -> usize {
        self.total_raw_bytes.saturating_sub(self.total_digest_bytes)
    }

    pub fn ingest_if_large(&mut self, label: &str, raw: &str) -> Result<(String, bool)> {
        let line_count = raw.lines().count().max(1);
        if raw.len() <= INGEST_BYTE_THRESHOLD && line_count <= INGEST_LINE_THRESHOLD {
            return Ok((raw.to_string(), false));
        }

        let source_id = format!("ctx_{}", self.next_id);
        self.next_id += 1;
        let lines: Vec<&str> = raw.lines().collect();
        let total_lines = lines.len();
        let kb = raw.len() as f64 / 1024.0;

        self.conn.execute_batch("BEGIN")?;
        for (chunk_idx, chunk) in lines.chunks(CHUNK_LINES).enumerate() {
            let start = chunk_idx * CHUNK_LINES + 1;
            let end = start + chunk.len() - 1;
            let heading = format!("lines {start}-{end}");
            let content = chunk.join("\n");
            self.conn.execute(
                "INSERT INTO chunks (source_id, label, chunk_idx, heading, content)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![source_id, label, chunk_idx as i64, heading, content],
            )?;
            let row_id = self.conn.last_insert_rowid();
            self.conn.execute(
                "INSERT INTO chunks_fts (rowid, heading, content) VALUES (?1, ?2, ?3)",
                params![row_id, heading, content],
            )?;
        }
        self.conn.execute_batch("COMMIT")?;

        self.sources
            .push((source_id.clone(), label.to_string(), total_lines));

        let mut digest = format!(
            "[Context Mode indexed {label} as {source_id}: {total_lines} lines, {kb:.1} KB]\n"
        );

        let error_hits: Vec<(usize, &str)> = lines
            .iter()
            .enumerate()
            .filter(|(_, line)| is_interesting_line(line))
            .take(6)
            .map(|(i, line)| (i + 1, *line))
            .collect();

        if !error_hits.is_empty() {
            digest.push_str("Key error/warning lines:\n");
            for (ln, line) in error_hits {
                digest.push_str(&format!("  L{ln}: {}\n", clip(line.trim(), 110)));
            }
        }

        digest.push_str("Head:\n");
        for (i, line) in lines.iter().take(5).enumerate() {
            digest.push_str(&format!("  L{}: {}\n", i + 1, clip(line.trim(), 100)));
        }

        if total_lines > 10 {
            digest.push_str("Tail:\n");
            for (offset, line) in lines[total_lines - 6..].iter().enumerate() {
                let ln = total_lines - 5 + offset;
                digest.push_str(&format!("  L{ln}: {}\n", clip(line.trim(), 110)));
            }
        }

        digest.push_str(&format!(
            "Use ctx_search(query=\"...\", source=\"{source_id}\") to read matching sections."
        ));

        self.total_raw_bytes += raw.len();
        self.total_digest_bytes += digest.len();
        Ok((digest, true))
    }

    pub fn search(&self, query: &str, source: Option<&str>, limit: usize) -> Result<String> {
        let tokens = sanitize_fts_tokens(query);
        if tokens.is_empty() {
            return Ok("ctx_search: empty query".to_string());
        }

        let n = limit.clamp(1, 8) as i64;
        let all_and = build_fts_query(&tokens, " AND ");
        let mut results = self.query_fts(&all_and, source, n)?;
        if results.is_empty() && tokens.len() > 1 {
            let any_or = build_fts_query(&tokens, " OR ");
            results = self.query_fts(&any_or, source, n)?;
        }

        if results.is_empty() {
            let available: Vec<String> = self
                .sources
                .iter()
                .map(|(id, label, lines)| format!("{id} ({label}, {lines} lines)"))
                .collect();
            return Ok(format!(
                "No matches for '{query}'. Indexed sources: {}",
                if available.is_empty() {
                    "none".to_string()
                } else {
                    available.join(", ")
                }
            ));
        }

        let raw_terms: Vec<String> = query
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|t| t.len() >= 2)
            .map(|t| t.to_ascii_lowercase())
            .collect();
        let mut out = String::new();
        for (source_id, heading, content) in results {
            out.push_str(&format!("--- [{source_id} | {heading}] ---\n"));
            let base_line: usize = heading
                .strip_prefix("lines ")
                .and_then(|rest| rest.split('-').next())
                .and_then(|n| n.parse::<usize>().ok())
                .map(|n| n.saturating_sub(1))
                .unwrap_or(0);
            let lines: Vec<&str> = content.lines().collect();
            let mut matched_any = false;
            let mut emitted = 0usize;
            let mut last_emitted: Option<usize> = None;
            for (idx, line) in lines.iter().enumerate() {
                let lower = line.to_ascii_lowercase();
                let hit = raw_terms.iter().any(|t| lower.contains(t));
                if !hit {
                    continue;
                }
                matched_any = true;
                let lo = idx.saturating_sub(2);
                let hi = (idx + 3).min(lines.len());
                for (j, l) in lines.iter().enumerate().take(hi).skip(lo) {
                    if last_emitted.is_some_and(|k| j <= k) {
                        continue;
                    }
                    out.push_str(&format!("  L{}: {l}\n", base_line + j + 1));
                    last_emitted = Some(j);
                    emitted += 1;
                }
                if emitted >= 28 || out.len() > 3500 {
                    break;
                }
            }
            if !matched_any {
                for (j, l) in lines.iter().take(8).enumerate() {
                    out.push_str(&format!("  L{}: {l}\n", base_line + j + 1));
                }
            } else if out.len() < 500 && emitted > 0 {
                out.push_str("  [ctx_read(source, start_line, end_line) reads any range]\n");
            }
        }
        Ok(out)
    }

    /// Read a 1-based inclusive line range from an indexed source.
    pub fn read_lines(&self, source: &str, start_line: usize, end_line: usize) -> Result<String> {
        if start_line == 0 || end_line < start_line {
            anyhow::bail!("ctx_read error: invalid line range {start_line}-{end_line}");
        }
        let mut stmt = self.conn.prepare(
            "SELECT heading, content FROM chunks WHERE source_id = ?1 ORDER BY chunk_idx",
        )?;
        let rows = stmt.query_map(params![source], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut lines: Vec<String> = Vec::new();
        for row in rows {
            let (_heading, content) = row?;
            for line in content.lines() {
                lines.push(line.to_string());
            }
        }
        if lines.is_empty() {
            anyhow::bail!("ctx_read error: no indexed source named '{source}'");
        }
        let start = start_line.min(lines.len());
        let end = end_line.min(lines.len());
        let mut out = format!("[{source} lines {start}-{end} of {}]\n", lines.len());
        for (i, line) in lines[start - 1..end].iter().enumerate() {
            out.push_str(&format!("{} | {line}\n", start + i));
        }
        Ok(out)
    }

    fn query_fts(
        &self,
        match_expr: &str,
        source: Option<&str>,
        limit: i64,
    ) -> Result<Vec<(String, String, String)>> {
        let mut out = Vec::new();
        if let Some(src) = source {
            let mut stmt = self.conn.prepare(
                "SELECT c.source_id, c.heading, c.content
                 FROM chunks_fts f
                 JOIN chunks c ON c.id = f.rowid
                 WHERE chunks_fts MATCH ?1 AND c.source_id = ?2
                 ORDER BY bm25(chunks_fts)
                 LIMIT ?3",
            )?;
            let rows = stmt.query_map(params![match_expr, src, limit], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            for r in rows {
                out.push(r?);
            }
        } else {
            let mut stmt = self.conn.prepare(
                "SELECT c.source_id, c.heading, c.content
                 FROM chunks_fts f
                 JOIN chunks c ON c.id = f.rowid
                 WHERE chunks_fts MATCH ?1
                 ORDER BY bm25(chunks_fts)
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![match_expr, limit], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            for r in rows {
                out.push(r?);
            }
        }
        Ok(out)
    }
}

pub fn sanitize_fts_tokens(query: &str) -> Vec<String> {
    let raw: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .map(str::trim)
        .filter(|t| t.len() >= 2)
        .map(|t| format!("\"{}\"", t.to_lowercase()))
        .collect();
    let mut seen = Vec::new();
    for tok in raw {
        if !seen.contains(&tok) {
            seen.push(tok);
        }
        if seen.len() >= 8 {
            break;
        }
    }
    seen
}

fn build_fts_query(tokens: &[String], op: &str) -> String {
    tokens.join(op)
}

fn is_interesting_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("error")
        || lower.contains("fatal")
        || lower.contains("failed")
        || lower.contains("denied")
        || lower.contains("panic")
        || lower.contains("exception")
        || lower.contains("err_")
        || lower.contains("critical")
        || lower.contains("traceback")
        || lower.contains("warning")
        || lower.contains("assert")
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_outputs_pass_through_without_indexing() {
        let mut store = CtxStore::new().unwrap();
        let (out, indexed) = store.ingest_if_large("small", "hello\nworld").unwrap();
        assert!(!indexed);
        assert_eq!(out, "hello\nworld");
        assert_eq!(store.saved_bytes(), 0);
    }

    #[test]
    fn indexes_large_log_and_finds_buried_needle_via_fts5() {
        let mut store = CtxStore::new().unwrap();
        let mut log = String::new();
        for i in 1..=2000 {
            if i == 1337 {
                log.push_str("ERR_VAULT_4192: upstream redis-cache-03 TLS cert expired\n");
            } else {
                log.push_str(&format!(
                    "2026-12-29 INFO request {i} handled normally in 12ms\n"
                ));
            }
        }
        let (digest, indexed) = store.ingest_if_large("server.log", &log).unwrap();
        assert!(indexed);
        assert!(digest.contains("ctx_1"));
        assert!(store.saved_bytes() > 40_000);

        // Punctuation in query must not cause an FTS5 syntax error.
        let hit = store
            .search("ERR_VAULT_4192: redis-cache-03 (TLS)", None, 3)
            .unwrap();
        assert!(hit.contains("ctx_1"));
        assert!(hit.contains("ERR_VAULT_4192"));
        assert!(hit.contains("redis-cache-03"));
    }

    #[test]
    fn digest_always_preserves_tail_exposure_and_ctx_footer() {
        let mut store = CtxStore::new().unwrap();
        let mut out = String::new();
        for i in 1..=190 {
            out.push_str(&format!(
                "error line {i} with very long verbose diagnostic description padding text to fill budget {}\n",
                "x".repeat(80)
            ));
        }
        out.push_str("Overall exposure level for worker.service: 1.5 OK\n");
        for i in 1..=8 {
            out.push_str(&format!("tail line {i}\n"));
        }
        out.push_str("Overall exposure level for worker.service: 1.5 OK\n");
        let (digest, indexed) = store.ingest_if_large("security.txt", &out).unwrap();
        assert!(indexed);
        assert!(digest.contains("Tail:"), "missing Tail: in {digest}");
        assert!(
            digest.contains("Overall exposure level for worker.service: 1.5 OK"),
            "missing exposure line in {digest}"
        );
        assert!(
            digest.contains("ctx_search(query=\"...\", source=\"ctx_1\")"),
            "missing ctx footer in {digest}"
        );
    }

    #[test]
    fn search_returns_match_centered_lines_and_ctx_read_reads_ranges() {
        let mut store = CtxStore::new().unwrap();
        let mut raw = String::new();
        for i in 1..=120 {
            if i == 60 {
                raw.push_str("needle_here = 42\n");
            } else {
                raw.push_str(&format!("line {i} filler content\n"));
            }
        }
        let (digest, indexed) = store.ingest_if_large("sample.txt", &raw).unwrap();
        assert!(indexed);
        assert!(digest.contains("ctx_1"));
        let out = store.search("needle_here", Some("ctx_1"), 2).unwrap();
        assert!(out.contains("L60: needle_here = 42"), "out={out}");
        let range = store.read_lines("ctx_1", 58, 62).unwrap();
        assert!(range.contains("60 | needle_here = 42"));
        assert!(store.read_lines("ctx_1", 0, 2).is_err());
    }
}
