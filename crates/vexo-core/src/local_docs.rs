use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use flate2::read::GzDecoder;
use regex::Regex;
use rusqlite::{Connection, params};
use walkdir::WalkDir;

const MAX_SNIPPET_CHARS: usize = 480;

#[derive(Debug, Clone, Copy)]
pub struct DocPackInfo {
    pub id: &'static str,
    pub title: &'static str,
    pub description: &'static str,
}

pub const CURATED_PACKS: &[DocPackInfo] = &[
    DocPackInfo {
        id: "systemd",
        title: "systemd units & directives",
        description: "Local systemd man pages indexed into SQLite FTS5",
    },
    DocPackInfo {
        id: "linux-man",
        title: "Linux man pages",
        description: "Local /usr/share/man sections 1, 5, 8 indexed into SQLite FTS5",
    },
    DocPackInfo {
        id: "python-stdlib",
        title: "Python stdlib docs",
        description: "Local installed Python 3 stdlib docstrings and signatures",
    },
];

pub fn docs_dir() -> PathBuf {
    dirs::data_local_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("vexo")
        .join("docs")
}

pub fn list_pack_statuses() -> Vec<(DocPackInfo, bool, u64)> {
    let dir = docs_dir();
    CURATED_PACKS
        .iter()
        .map(|&pack| {
            let db = dir.join(format!("{}.db", pack.id));
            match fs::metadata(&db) {
                Ok(m) if m.len() > 0 => (pack, true, m.len()),
                _ => (pack, false, 0),
            }
        })
        .collect()
}

pub fn install_pack(pack_id: &str) -> Result<String> {
    install_pack_into(&docs_dir(), pack_id)
}

pub fn install_pack_into(target_dir: &Path, pack_id: &str) -> Result<String> {
    fs::create_dir_all(target_dir)
        .with_context(|| format!("failed to create {}", target_dir.display()))?;
    let target = pack_id.trim().to_ascii_lowercase();
    if target == "all" {
        let mut msgs = Vec::new();
        for pack in CURATED_PACKS {
            let msg = build_single_pack(target_dir, pack.id)?;
            msgs.push(msg);
        }
        return Ok(msgs.join("\n"));
    }
    build_single_pack(target_dir, &target)
}

fn build_single_pack(target_dir: &Path, pack_id: &str) -> Result<String> {
    let rows: Vec<(String, String, String)> = match pack_id {
        "systemd" => collect_man_docs(true, 800),
        "linux-man" => collect_man_docs(false, 2500),
        "python-stdlib" => collect_python_stdlib_docs(600),
        other => anyhow::bail!(
            "unknown doc pack '{other}' (available: systemd, linux-man, python-stdlib, all)"
        ),
    };
    let db_path = target_dir.join(format!("{pack_id}.db"));
    let tmp_path = target_dir.join(format!("{pack_id}.db.tmp"));
    let _ = fs::remove_file(&tmp_path);
    let mut conn = Connection::open(&tmp_path)?;
    init_pack_schema(&conn)?;
    {
        let tx = conn.transaction()?;
        for (title, section, body) in &rows {
            tx.execute(
                "INSERT INTO docs(title, section, body) VALUES (?1, ?2, ?3)",
                params![title, section, body],
            )?;
            let id = tx.last_insert_rowid();
            tx.execute(
                "INSERT INTO docs_fts(rowid, title, section, body) VALUES (?1, ?2, ?3, ?4)",
                params![id, title, section, body],
            )?;
        }
        tx.commit()?;
    }
    drop(conn);
    fs::rename(&tmp_path, &db_path)?;
    let size = fs::metadata(&db_path)?.len();
    Ok(format!(
        "Installed doc pack '{pack_id}': {} entries ({:.1} KiB) -> {}",
        rows.len(),
        size as f64 / 1024.0,
        db_path.display()
    ))
}

fn init_pack_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE docs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            title TEXT NOT NULL,
            section TEXT NOT NULL,
            body TEXT NOT NULL
        );
        CREATE VIRTUAL TABLE docs_fts USING fts5(
            title,
            section,
            body,
            content='docs',
            content_rowid='id',
            tokenize='porter unicode61'
        );",
    )?;
    Ok(())
}

pub fn search_local_docs(query: &str, max_results: usize) -> Result<String> {
    let q = query.trim();
    if q.is_empty() {
        anyhow::bail!("docs_local query cannot be empty");
    }
    let limit = max_results.clamp(1, 15);
    let mut hits: Vec<String> = Vec::new();

    // 1. Installed FTS5 packs (fast BM25).
    search_installed_packs(&docs_dir(), q, limit, &mut hits);

    let ql = q.to_ascii_lowercase();
    let prefer_py = ql.contains("python") || ql.contains("stdlib");

    // 2 & 3. Live local man pages and Python stdlib introspection (zero setup).
    if prefer_py {
        if hits.len() < limit {
            search_live_python_stdlib(q, limit - hits.len(), &mut hits);
        }
        if hits.len() < limit {
            search_live_man(q, limit - hits.len(), &mut hits);
        }
    } else {
        if hits.len() < limit {
            search_live_man(q, limit - hits.len(), &mut hits);
        }
        if hits.len() < limit {
            search_live_python_stdlib(q, limit - hits.len(), &mut hits);
        }
    }

    // 4. Local command --help fallback for single-token command names.
    if hits.len() < limit
        && !q.contains(char::is_whitespace)
        && let Some(help_hit) = probe_binary_help(q)
    {
        hits.push(help_hit);
    }

    if hits.is_empty() {
        Ok(format!(
            "No local man pages, installed doc packs, or Python stdlib matches for '{q}'. Try web_search(query=\"{q} ArchWiki\") if needed."
        ))
    } else {
        Ok(hits
            .into_iter()
            .take(limit)
            .collect::<Vec<_>>()
            .join("\n\n"))
    }
}

fn search_installed_packs(dir: &Path, query: &str, limit: usize, out: &mut Vec<String>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let fts_query = build_fts_query(query);
    let mut dbs: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("db"))
        .collect();
    dbs.sort();
    for db in dbs {
        if out.len() >= limit {
            break;
        }
        let Ok(conn) = Connection::open(&db) else {
            continue;
        };
        let pack_name = db.file_stem().and_then(|s| s.to_str()).unwrap_or("pack");
        let Ok(mut stmt) = conn.prepare(
            "SELECT d.title, d.section, snippet(docs_fts, 2, '', '', '...', 18)
             FROM docs_fts
             JOIN docs d ON d.id = docs_fts.rowid
             WHERE docs_fts MATCH ?1
             ORDER BY bm25(docs_fts)
             LIMIT ?2",
        ) else {
            continue;
        };
        let remaining = limit.saturating_sub(out.len());
        let Ok(rows) = stmt.query_map(params![fts_query, remaining as i64], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        }) else {
            continue;
        };
        for row in rows.flatten() {
            let (title, section, snip) = row;
            out.push(format!(
                "[pack:{pack_name}] {title} ({section})\n  {}",
                collapse_ws(&snip, MAX_SNIPPET_CHARS)
            ));
            if out.len() >= limit {
                break;
            }
        }
    }
}

fn build_fts_query(query: &str) -> String {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|t| {
            t.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '.')
                .replace('.', " ")
        })
        .flat_map(|s| {
            s.split_whitespace()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        })
        .filter(|t| !t.is_empty())
        .take(8)
        .collect();
    if tokens.is_empty() {
        format!("\"{}\"", query.replace('"', ""))
    } else {
        tokens
            .into_iter()
            .map(|t| format!("\"{t}\"*"))
            .collect::<Vec<_>>()
            .join(" OR ")
    }
}

fn search_live_man(query: &str, need: usize, out: &mut Vec<String>) {
    let tokens: Vec<String> = query
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '.' && c != '-')
        .filter(|t| t.len() >= 2)
        .map(ToString::to_string)
        .collect();
    if tokens.is_empty() || need == 0 {
        return;
    }

    let query_low = query.trim().to_ascii_lowercase();
    let mut candidates: Vec<(i32, PathBuf)> = Vec::new();
    let sections = ["1", "5", "7", "8"];
    for sec in sections {
        let dir = Path::new("/usr/share/man").join(format!("man{sec}"));
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let fname = entry.file_name().to_string_lossy().to_string();
            let base = fname
                .strip_suffix(".gz")
                .or_else(|| fname.strip_suffix(".zst"))
                .unwrap_or(&fname);
            let base_low = base.to_ascii_lowercase();
            let mut score = 0i32;
            if base_low.starts_with(&format!("{query_low}.")) || base_low == query_low {
                score += 100;
            } else if tokens.iter().any(|t| base_low.starts_with(t)) {
                score += 50;
            } else if tokens.iter().all(|t| base_low.contains(t)) {
                score += 40;
            }
            if score > 0 && fname.ends_with(".gz") {
                candidates.push((score, entry.path()));
            }
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    let mut added = 0usize;
    for (_, path) in candidates.into_iter().take(24) {
        if added >= need {
            break;
        }
        let Some(raw) = read_gz_text(&path) else {
            continue;
        };
        let clean = strip_roff_macros(&raw);
        let snippet = extract_best_snippet(&clean, &tokens, MAX_SNIPPET_CHARS);
        let label = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("man")
            .trim_end_matches(".gz");
        out.push(format!(
            "[man] {label}\n  {}",
            snippet.unwrap_or_else(|| collapse_ws(&clean, MAX_SNIPPET_CHARS))
        ));
        added += 1;
    }
}

fn search_live_python_stdlib(query: &str, need: usize, out: &mut Vec<String>) {
    if need == 0 {
        return;
    }
    let noise = [
        "python",
        "python3",
        "stdlib",
        "standard",
        "library",
        "module",
        "modules",
        "docs",
        "doc",
        "documentation",
        "api",
        "how",
        "use",
        "using",
        "the",
        "for",
        "with",
        "from",
        "import",
        "and",
        "to",
        "in",
        "of",
        "an",
        "or",
        "is",
        "what",
        "where",
        "new",
        "migrate",
    ];
    let mut tokens: Vec<String> = Vec::new();
    for part in query.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.')) {
        let low = part.trim_matches('.').to_ascii_lowercase();
        if low.len() < 2 {
            continue;
        }
        if low.chars().all(|c| c.is_ascii_digit() || c == '.') {
            continue;
        }
        if noise.contains(&low.as_str()) {
            continue;
        }
        if !tokens.contains(&low) {
            tokens.push(low);
        }
    }
    if tokens.is_empty() {
        return;
    }

    let roots = python_stdlib_roots();
    if roots.is_empty() {
        return;
    }
    let start_len = out.len();
    let mut seen: HashSet<PathBuf> = HashSet::new();

    let push_candidate = |label: &str,
                          candidate: &Path,
                          seen: &mut HashSet<PathBuf>,
                          out: &mut Vec<String>|
     -> bool {
        if out.len().saturating_sub(start_len) >= need {
            return true;
        }
        if !candidate.is_file() || !seen.insert(candidate.to_path_buf()) {
            return false;
        }
        let Ok(content) = fs::read_to_string(candidate) else {
            return false;
        };
        let summary = extract_python_summary(&content);
        if summary.trim().is_empty() {
            return false;
        }
        out.push(format!(
            "[python-stdlib] {} ({})\n  {}",
            label,
            candidate.display(),
            collapse_ws(&summary, MAX_SNIPPET_CHARS)
        ));
        false
    };

    for tok in &tokens {
        if out.len().saturating_sub(start_len) >= need {
            break;
        }
        let cleaned = tok
            .strip_prefix("python3.")
            .or_else(|| tok.strip_prefix("python."))
            .unwrap_or(tok.as_str());
        if cleaned.len() < 2 {
            continue;
        }
        let rel = cleaned.replace('.', "/");
        let label = cleaned.replace('/', ".");
        let mut matched = false;
        for root in &roots {
            let mut candidates = vec![
                root.join(format!("{rel}.py")),
                root.join(&rel).join("__init__.py"),
                root.join(format!("{rel}/__init__.py")),
            ];
            if !cleaned.contains('.') {
                candidates.extend([
                    root.join("compression").join(cleaned).join("__init__.py"),
                    root.join("compression").join(format!("{cleaned}.py")),
                    root.join("string").join(format!("{cleaned}.py")),
                    root.join("collections").join(format!("{cleaned}.py")),
                    root.join("importlib").join(format!("{cleaned}.py")),
                    root.join("urllib").join(format!("{cleaned}.py")),
                    root.join("concurrent").join(cleaned).join("__init__.py"),
                    root.join("concurrent/futures")
                        .join(format!("{cleaned}.py")),
                    root.join("email").join(format!("{cleaned}.py")),
                    root.join("http").join(format!("{cleaned}.py")),
                    root.join("xml").join(format!("{cleaned}.py")),
                ]);
            }
            for cand in &candidates {
                if push_candidate(&label, cand, &mut seen, out) {
                    return;
                }
                if cand.is_file() && seen.contains(cand) {
                    matched = true;
                    break;
                }
            }
            if matched || out.len().saturating_sub(start_len) >= need {
                break;
            }
        }
    }

    // Fallback: walk stdlib tree up to depth 2 for substring matches.
    if out.len().saturating_sub(start_len) < need {
        let long_tokens: Vec<&str> = tokens
            .iter()
            .map(String::as_str)
            .filter(|t| t.len() >= 3)
            .collect();
        if !long_tokens.is_empty() {
            let skip_dirs = [
                "test",
                "tests",
                "__pycache__",
                "idlelib",
                "tkinter",
                "ensurepip",
                "site-packages",
                "lib2to3",
                "venv",
            ];
            'root_loop: for root in &roots {
                for entry in WalkDir::new(root)
                    .max_depth(2)
                    .follow_links(false)
                    .into_iter()
                    .flatten()
                {
                    if out.len().saturating_sub(start_len) >= need {
                        break 'root_loop;
                    }
                    let p = entry.path();
                    if !p.is_file() {
                        continue;
                    }
                    if p.components().any(|c| {
                        c.as_os_str()
                            .to_str()
                            .is_some_and(|s| skip_dirs.contains(&s))
                    }) {
                        continue;
                    }
                    let Some(fname) = p.file_name().and_then(|s| s.to_str()) else {
                        continue;
                    };
                    if !fname.ends_with(".py") || fname == "__init__.py" {
                        continue;
                    }
                    let stem = fname.trim_end_matches(".py").to_ascii_lowercase();
                    if long_tokens.iter().any(|t| stem == *t || stem.contains(t)) {
                        let rel_label = p
                            .strip_prefix(root)
                            .map(|r| r.with_extension("").to_string_lossy().replace('/', "."))
                            .unwrap_or_else(|_| stem.clone());
                        let _ = push_candidate(&rel_label, p, &mut seen, out);
                    }
                }
            }
        }
    }
}

fn probe_binary_help(cmd_name: &str) -> Option<String> {
    if !cmd_name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    let path_var = std::env::var_os("PATH")?;
    let found = std::env::split_paths(&path_var)
        .map(|d| d.join(cmd_name))
        .find(|p| p.is_file())?;
    let out = Command::new(&found).arg("--help").output().ok()?;
    let text = if out.stdout.is_empty() {
        String::from_utf8_lossy(&out.stderr)
    } else {
        String::from_utf8_lossy(&out.stdout)
    };
    if text.trim().is_empty() {
        return None;
    }
    let lines: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(12)
        .map(|l| format!("  {}", clip_chars(l, 120)))
        .collect();
    Some(format!("[--help] {cmd_name}\n{}", lines.join("\n")))
}

fn collect_man_docs(systemd_only: bool, max_pages: usize) -> Vec<(String, String, String)> {
    let mut docs = Vec::new();
    for sec in ["1", "5", "7", "8"] {
        let dir = Path::new("/usr/share/man").join(format!("man{sec}"));
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for path in entries {
            if docs.len() >= max_pages {
                return docs;
            }
            let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if !fname.ends_with(".gz") {
                continue;
            }
            if systemd_only && !fname.to_ascii_lowercase().starts_with("systemd") {
                continue;
            }
            let Some(raw) = read_gz_text(&path) else {
                continue;
            };
            let clean = strip_roff_macros(&raw);
            if clean.trim().len() < 40 {
                continue;
            }
            let title = fname.trim_end_matches(".gz").to_string();
            docs.push((title, format!("man{sec}"), clean));
        }
    }
    docs
}

fn collect_python_stdlib_docs(max_modules: usize) -> Vec<(String, String, String)> {
    let mut docs = Vec::new();
    for root in python_stdlib_roots() {
        if !root.exists() {
            continue;
        }
        for entry in WalkDir::new(&root)
            .max_depth(3)
            .follow_links(false)
            .into_iter()
            .flatten()
        {
            if docs.len() >= max_modules {
                return docs;
            }
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy();
            if !name.ends_with(".py") {
                continue;
            }
            if matches!(
                name.as_ref(),
                "__main__.py" | "setup.py" | "_pyrepl.py" | "test" | "__init__.py"
            ) {
                continue;
            }
            let Ok(content) = fs::read_to_string(p) else {
                continue;
            };
            let summary = extract_python_summary(&content);
            if summary.len() < 25 {
                continue;
            }
            let rel = p
                .strip_prefix(&root)
                .map(|r| r.with_extension("").to_string_lossy().replace('/', "."))
                .unwrap_or_else(|_| name.trim_end_matches(".py").to_string());
            docs.push((rel, "python-stdlib".to_string(), summary));
        }
        if !docs.is_empty() {
            break;
        }
    }
    docs
}

fn python_stdlib_roots() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for base in ["/usr/lib64", "/usr/lib"] {
        let Ok(rd) = fs::read_dir(base) else {
            continue;
        };
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("python3.") {
                let dir = entry.path();
                if dir.is_dir() {
                    out.push(dir);
                }
            }
        }
    }
    out
}

fn extract_python_summary(source: &str) -> String {
    let mut parts = Vec::new();
    if let Some(doc) = extract_module_docstring(source) {
        parts.push(doc);
    }
    let mut sigs = Vec::new();
    for line in source.lines() {
        let t = line.trim_start();
        if (t.starts_with("def ") || t.starts_with("class ")) && !line.starts_with(' ') {
            let clean = t.trim_end_matches(':');
            if sigs.len() < 18 {
                sigs.push(clean.to_string());
            }
        }
    }
    if !sigs.is_empty() {
        parts.push(format!("API: {}", sigs.join("; ")));
    }
    parts.join(" | ")
}

fn extract_module_docstring(source: &str) -> Option<String> {
    let trimmed = source.trim_start();
    let quote = if trimmed.starts_with("\"\"\"") {
        "\"\"\""
    } else if trimmed.starts_with("'''") {
        "'''"
    } else {
        return None;
    };
    let rest = &trimmed[3..];
    let end = rest.find(quote)?;
    let raw = rest[..end].trim();
    if raw.is_empty() {
        None
    } else {
        Some(raw.replace('\n', " "))
    }
}

pub fn strip_roff_macros(raw: &str) -> String {
    let font_re = Regex::new(r"\\f(\[[^\]]+\]|\(..|.)").ok();
    let esc_re = Regex::new(r"\\([&\|^~e])").ok();
    let mut out_lines = Vec::new();
    let mut in_comment_block = false;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with(".\\\"") || trimmed.starts_with("'\\\"") {
            continue;
        }
        if in_comment_block {
            if trimmed.starts_with(".ec") || trimmed.starts_with("..") {
                in_comment_block = false;
            }
            continue;
        }
        if trimmed.starts_with(".de ") || trimmed.starts_with(".ds ") {
            continue;
        }
        let clean_line = if let Some(rest) = trimmed.strip_prefix(".SH ") {
            format!(
                "\n## {}",
                clean_roff_inline(rest, font_re.as_ref(), esc_re.as_ref())
            )
        } else if let Some(rest) = trimmed.strip_prefix(".SS ") {
            format!(
                "\n### {}",
                clean_roff_inline(rest, font_re.as_ref(), esc_re.as_ref())
            )
        } else if trimmed.starts_with(".TH ") {
            let title = trimmed
                .split_whitespace()
                .nth(1)
                .unwrap_or("MANPAGE")
                .trim_matches('"');
            format!("# {title}")
        } else if trimmed.starts_with('.') || trimmed.starts_with('\'') {
            String::new()
        } else {
            clean_roff_inline(line, font_re.as_ref(), esc_re.as_ref())
        };
        if !clean_line.trim().is_empty() {
            out_lines.push(clean_line.trim_end().to_string());
        }
    }
    // Collapse excess blank lines.
    let mut collapsed = Vec::new();
    let mut prev_blank = false;
    for l in out_lines {
        let blank = l.trim().is_empty();
        if blank && prev_blank {
            continue;
        }
        collapsed.push(l);
        prev_blank = blank;
    }
    collapsed.join("\n")
}

fn clean_roff_inline(s: &str, font_re: Option<&Regex>, esc_re: Option<&Regex>) -> String {
    let mut out = s.to_string();
    if let Some(re) = font_re {
        out = re.replace_all(&out, "").into_owned();
    }
    if let Some(re) = esc_re {
        out = re.replace_all(&out, "").into_owned();
    }
    out = out
        .replace("\\-", "-")
        .replace("\\(aq", "'")
        .replace("\\(dq", "\"")
        .replace("\\(em", "--")
        .replace("\\(en", "-")
        .replace("\\(co", "(c)")
        .replace("\\(bu", "*")
        .replace("\\ ", " ");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn extract_best_snippet(text: &str, tokens: &[String], max_chars: usize) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let pos = tokens
        .iter()
        .filter_map(|t| lower.find(t.as_str()))
        .next()?;
    let start = pos.saturating_sub(120);
    let end = (pos + max_chars).min(text.len());
    let safe_start = floor_boundary(text, start);
    let safe_end = floor_boundary(text, end);
    Some(collapse_ws(&text[safe_start..safe_end], max_chars))
}

fn floor_boundary(s: &str, mut idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn read_gz_text(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let mut decoder = GzDecoder::new(&bytes[..]);
    let mut out = String::new();
    decoder.read_to_string(&mut out).ok()?;
    Some(out)
}

fn collapse_ws(s: &str, max_chars: usize) -> String {
    let joined = s.split_whitespace().collect::<Vec<_>>().join(" ");
    clip_chars(&joined, max_chars)
}

fn clip_chars(s: &str, max: usize) -> String {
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

    #[test]
    fn strips_roff_macros_cleanly() {
        let raw = r#".\" comment
.TH SYSTEMD.EXEC 5 "systemd 257"
.SH NAME
systemd\-exec \- Execute processes
.PP
\fBProtectSystem=\fR\fIstrict\fR sets root read-only.
"#;
        let clean = strip_roff_macros(raw);
        assert!(clean.contains("# SYSTEMD.EXEC"));
        assert!(clean.contains("## NAME"));
        assert!(clean.contains("systemd-exec - Execute processes"));
        assert!(clean.contains("ProtectSystem=strict"));
        assert!(!clean.contains("\\fB"));
    }

    #[test]
    fn builds_and_searches_fts5_doc_pack_in_temp_dir() {
        let dir = std::env::temp_dir().join(format!("vexo-docs-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let db = dir.join("test-pack.db");
        let conn = Connection::open(&db).unwrap();
        init_pack_schema(&conn).unwrap();
        conn.execute(
            "INSERT INTO docs(title, section, body) VALUES (?1, ?2, ?3)",
            params![
                "btrfs-scrub.8",
                "man8",
                "Run btrfs scrub start /mnt to verify checksums and repair metadata"
            ],
        )
        .unwrap();
        let row_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO docs_fts(rowid, title, section, body) VALUES (?1, ?2, ?3, ?4)",
            params![
                row_id,
                "btrfs-scrub.8",
                "man8",
                "Run btrfs scrub start /mnt to verify checksums and repair metadata"
            ],
        )
        .unwrap();
        drop(conn);

        let mut hits = Vec::new();
        search_installed_packs(&dir, "btrfs scrub", 5, &mut hits);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].contains("btrfs-scrub.8"));
        assert!(hits[0].contains("verify checksums"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_local_search_finds_installed_man_or_python_docs() {
        let out = search_local_docs("systemd.exec", 3);
        assert!(out.is_ok(), "search failed: {out:?}");
        let text = out.unwrap();
        assert!(!text.trim().is_empty());
    }

    #[test]
    fn live_python_stdlib_matches_multiword_queries() {
        let mut hits = Vec::new();
        search_live_python_stdlib("python 3 stdlib json pathlib", 5, &mut hits);
        assert!(!hits.is_empty(), "expected python stdlib hits");
        let joined = hits.join("\n");
        assert!(joined.contains("[python-stdlib]"), "hits={joined}");
        assert!(
            joined.contains("json") || joined.contains("pathlib"),
            "expected json/pathlib hit, got={joined}"
        );
    }
}
