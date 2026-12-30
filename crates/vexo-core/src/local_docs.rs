use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result};
use flate2::read::GzDecoder;
use regex::Regex;
use rusqlite::{Connection, params};
use walkdir::WalkDir;

const MAX_SNIPPET_CHARS: usize = 760;
const MAX_DOCS_OUTPUT_CHARS: usize = 4200;
const MAX_DOCS_OUTPUT_LINES: usize = 60;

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
        let has_runtime = hits.iter().any(|h| h.starts_with("[python-runtime]"));
        if hits.len() < limit && !has_runtime {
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
        let joined = hits
            .into_iter()
            .take(limit)
            .collect::<Vec<_>>()
            .join("\n\n");
        if joined.len() <= MAX_DOCS_OUTPUT_CHARS && joined.lines().count() <= MAX_DOCS_OUTPUT_LINES
        {
            Ok(joined)
        } else {
            let mut kept = Vec::new();
            let mut total_bytes = 0usize;
            let mut total_lines = 0usize;
            for line in joined.lines() {
                let l_bytes = line.len() + 1;
                let add_lines = 1;
                if !kept.is_empty()
                    && (total_bytes + l_bytes > MAX_DOCS_OUTPUT_CHARS
                        || total_lines + add_lines > MAX_DOCS_OUTPUT_LINES)
                {
                    break;
                }
                total_bytes += l_bytes;
                total_lines += add_lines;
                kept.push(line);
            }
            Ok(kept.join("\n"))
        }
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
    let probed_labels = probe_live_python_stdlib_runtime(&tokens, need, out);
    if !probed_labels.is_empty() {
        return;
    }
    let mut seen: HashSet<PathBuf> = HashSet::new();

    let push_candidate = |label: &str,
                          candidate: &Path,
                          seen: &mut HashSet<PathBuf>,
                          out: &mut Vec<String>|
     -> bool {
        if out.len().saturating_sub(start_len) >= need {
            return true;
        }
        if probed_labels.iter().any(|p| p == label) {
            return false;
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
                    let is_init = fname == "__init__.py";
                    if !fname.ends_with(".py") {
                        continue;
                    }
                    let stem = if is_init {
                        p.parent()
                            .and_then(|d| d.file_name())
                            .and_then(|s| s.to_str())
                            .unwrap_or("init")
                            .to_ascii_lowercase()
                    } else {
                        fname.trim_end_matches(".py").to_ascii_lowercase()
                    };
                    let stem_prefix_hit = long_tokens.iter().any(|t| {
                        let pref = if t.len() >= 6 { &t[..6] } else { t };
                        stem == *t || stem.contains(t) || stem.starts_with(pref)
                    });
                    if stem_prefix_hit {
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

fn probe_live_python_stdlib_runtime(
    tokens: &[String],
    need: usize,
    out: &mut Vec<String>,
) -> Vec<String> {
    if need == 0 || tokens.is_empty() {
        return Vec::new();
    }
    let safe_tokens: Vec<&str> = tokens
        .iter()
        .filter(|t| {
            !t.is_empty()
                && t.len() <= 48
                && t.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        })
        .map(String::as_str)
        .collect();
    if safe_tokens.is_empty() {
        return Vec::new();
    }

    const PY_SCRIPT: &str = r#"
import dataclasses, enum, importlib, importlib.util, inspect, pkgutil, sys

need = min(int(sys.argv[1]), 3)
raw_tokens = [t.lower() for t in sys.argv[2:]]
tokens = []
for t in raw_tokens:
    if t and t not in tokens:
        tokens.append(t)
    if "_" in t:
        for part in t.split("_"):
            if len(part) >= 4 and part not in tokens:
                tokens.append(part)

generic_mods = {"typing", "types", "os", "sys", "json", "re", "dataclasses", "inspect", "pathlib", "subprocess", "importlib", "math", "io", "collections", "unittest", "enum", "pkgutil"}
stdlib = {m.lower() for m in getattr(sys, "stdlib_module_names", ())}
bad_root = {"test", "tests", "idlelib", "tkinter", "ensurepip", "lib2to3", "venv", "turtle", "turtledemo"}
ns_parents = ("compression", "string", "collections", "importlib", "urllib", "concurrent", "email", "http", "xml")

def add(cands, name):
    if not name:
        return
    if name.startswith("_"):
        return
    if name.split(".")[0] in bad_root:
        return
    if name not in cands:
        cands.append(name)

def build_candidates(toks, allow_private=False):
    cands = []
    for orig in toks:
        t = orig
        if t.startswith("python3."):
            t = t[8:]
        elif t.startswith("python."):
            t = t[7:]
        if len(t) < 2:
            continue
        if allow_private:
            if t not in stdlib or len(t) < 3:
                continue
            cands.append(t)
            continue
        # Never prefer private leading-underscore modules (e.g. _zstd); try public alias first
        t_pub = t.lstrip("_")
        if len(t_pub) < 2:
            continue
        if "." in t_pub:
            parts = t_pub.split(".")
            add(cands, t_pub)
            add(cands, parts[0])
            if len(parts) >= 3:
                add(cands, f"{parts[0]}.{parts[1]}")
            if len(parts) >= 2 and len(parts[-1]) >= 3:
                # Dotted Class/Type path (e.g. string.templatelib.Template): also try package submodule
                for p in ns_parents:
                    if p in stdlib:
                        add(cands, f"{p}.{parts[-1]}")
        if t_pub in stdlib and len(t_pub) >= 3:
            add(cands, t_pub)
        if "." not in t_pub and len(t_pub) >= 3:
            for p in ns_parents:
                if p in stdlib:
                    add(cands, f"{p}.{t_pub}")
                    # Also match stdlib package submodules by prefix/leaf (e.g. zstandard -> compression.zstd)
                    try:
                        pkg = importlib.import_module(p)
                        if hasattr(pkg, "__path__"):
                            for info in pkgutil.iter_modules(pkg.__path__, p + "."):
                                leaf = info.name.rsplit(".", 1)[-1].lower()
                                if leaf.startswith("_"):
                                    continue
                                if len(leaf) >= 3 and len(t_pub) >= 3 and (
                                    t_pub.startswith(leaf)
                                    or leaf.startswith(t_pub[:4])
                                    or leaf[:3] == t_pub[:3]
                                ):
                                    add(cands, info.name)
                    except Exception:
                        pass
            # Prefix match against top-level stdlib modules (e.g. annotations -> annotationlib)
            if len(t_pub) >= 4:
                pref = t_pub[:6] if len(t_pub) >= 6 else t_pub
                hits = [
                    m for m in sorted(stdlib)
                    if m not in bad_root
                    and not m.startswith("_")
                    and (m == t_pub or m.startswith(t_pub) or (len(t_pub) >= 6 and m.startswith(pref)))
                ]
                for h in hits[:2]:
                    add(cands, h)
    # Prefer specific submodules over parent packages and generic stdlib modules
    return sorted(cands, key=lambda m: (1 if m in generic_mods else 0, -m.count(".")))

def first_sentence(doc, limit=100):
    if not isinstance(doc, str):
        return ""
    for line in doc.splitlines():
        s = " ".join(line.strip().split())
        if s:
            return s[:limit]
    return ""

def safe_sig(obj):
    try:
        return str(inspect.signature(obj))
    except Exception:
        return ""

def is_public_submodule(sub):
    leaf = sub.rsplit(".", 1)[-1]
    return bool(leaf) and not leaf.startswith("_")

def leaf_matches(submod, toks):
    leaf = submod.rsplit(".", 1)[-1].lower()
    for tk in toks:
        t = tk.lstrip("_")
        if t.startswith("python3."):
            t = t[8:]
        elif t.startswith("python."):
            t = t[7:]
        if "." in t:
            t = t.rsplit(".", 1)[-1]
        if not t:
            continue
        if leaf == t:
            return True
        if len(leaf) >= 3 and (t.startswith(leaf) or (len(t) >= 4 and leaf.startswith(t[:4]))):
            return True
        if len(leaf) >= 4 and len(t) >= 4 and leaf[:3] == t[:3]:
            return True
    return False

def tok_hit(name, toks):
    low = name.lower()
    for tk in toks:
        t = tk.lstrip("_")
        if t.startswith("python3."):
            t = t[8:]
        elif t.startswith("python."):
            t = t[7:]
        if "." in t:
            t = t.rsplit(".", 1)[-1]
        if len(t) >= 3 and (low == t or low in t or t in low):
            return True
    return False

py_ver = ".".join(str(x) for x in sys.version_info[:3])
results = []
seen_mods = set()
total_chars = 0

def inspect_module(modname, mod):
    global total_chars
    lines = [f"[python-runtime] {modname} (Python {py_ver})"]
    if not modname.startswith("_"):
        lines.append(f"  usage: import {modname}  (public stdlib module; prefer over private '_*' internals)")
    mdoc = first_sentence(getattr(mod, "__doc__", ""), 100)
    if mdoc:
        lines.append(f"  {mdoc}")

    if hasattr(mod, "__path__"):
        subs = [m.name for m in pkgutil.iter_modules(mod.__path__, modname + ".") if is_public_submodule(m.name)]
        if subs:
            lines.append("  submodules: " + ", ".join(subs[:10]))

    enums = []
    classes = []
    funcs = []
    for name in dir(mod):
        if name.startswith("_"):
            continue
        try:
            obj = getattr(mod, name)
        except Exception:
            continue
        hit = 0 if tok_hit(name, tokens) else 1
        own = getattr(obj, "__module__", modname)
        if isinstance(obj, type):
            if issubclass(obj, enum.Enum):
                if own == modname or hit == 0:
                    enums.append((hit, name, obj))
            elif issubclass(obj, BaseException):
                continue
            elif own == modname or hit == 0:
                classes.append((hit, name, obj))
        elif inspect.isfunction(obj) or inspect.isbuiltin(obj):
            if own == modname or hit == 0:
                funcs.append((hit, name, obj))

    enums.sort(key=lambda x: (x[0], x[1]))
    funcs.sort(key=lambda x: (x[0], x[1]))
    classes.sort(key=lambda x: (x[0], x[1]))

    for _, fname, fobj in funcs[:7]:
        sig = safe_sig(fobj)
        fdoc = first_sentence(getattr(fobj, "__doc__", ""), 48)
        entry = f"  def {fname}{sig}"
        if fdoc:
            entry += f" - {fdoc}"
        lines.append(entry)

    for _, ename, eobj in enums[:4]:
        members = [m.name for m in eobj]
        if len(members) > 16:
            hit_m = [m for m in members if tok_hit(m, tokens)]
            rest = [m for m in members if m not in hit_m]
            members = (hit_m + rest)[:16]
        lines.append(f"  Enum {ename}: " + ", ".join(members))

    for _, cname, cobj in classes[:5]:
        sig = safe_sig(cobj)
        header = f"  class {cname}{sig}" if sig else f"  class {cname}"
        if dataclasses.is_dataclass(cobj):
            try:
                fields = [f.name for f in dataclasses.fields(cobj)]
                header += f" [fields: {', '.join(fields[:10])}]"
            except Exception:
                pass
        cdoc = first_sentence(getattr(cobj, "__doc__", ""), 48)
        if cdoc:
            header += f" - {cdoc}"
        lines.append(header)
        if not dataclasses.is_dataclass(cobj):
            attrs = []
            methods = []
            for m in dir(cobj):
                if m.startswith("_") or m in ("mro",):
                    continue
                try:
                    attr = getattr(cobj, m)
                except Exception:
                    continue
                if callable(attr):
                    mhit = 0 if tok_hit(m, tokens) else 1
                    methods.append((mhit, m, attr))
                elif inspect.isdatadescriptor(attr) or type(attr).__name__ in ("getset_descriptor", "member_descriptor", "property"):
                    attrs.append(m)
                elif isinstance(attr, (int, str)) and not isinstance(attr, bool) and m.isupper():
                    attrs.append(f"{m}={attr!r}")
            attrs.sort()
            if attrs:
                lines.append("    attrs: " + ", ".join(attrs[:12]))
            methods.sort(key=lambda x: (x[0], x[1]))
            mlist = [f"{m}{safe_sig(a)}" for _, m, a in methods[:6]]
            if mlist:
                lines.append("    methods: " + "; ".join(mlist))

    block = "\n".join(lines)
    max_block = 2250
    if len(block) > max_block:
        block = block[: max_block - 3].rstrip() + "..."
    if total_chars + len(block) > 4250 and results:
        return False
    results.append(block)
    total_chars += len(block) + 2
    return True

def expand_package_submodules(modname, mod):
    # If module is a package with no own public symbols, probe matching submodules first
    own_any = False
    for name in dir(mod):
        if name.startswith("_"):
            continue
        try:
            obj = getattr(mod, name)
        except Exception:
            continue
        if isinstance(obj, type) or inspect.isfunction(obj) or inspect.isbuiltin(obj):
            own_any = True
            break
    if own_any or not hasattr(mod, "__path__"):
        return [modname]
    subs = [m.name for m in pkgutil.iter_modules(mod.__path__, modname + ".") if is_public_submodule(m.name)]
    matched = [s for s in subs if leaf_matches(s, tokens)]
    if matched:
        return matched[:3]
    return [modname]

def run_candidates(cands):
    for modname in cands:
        if len(results) >= need:
            return True
        if modname in seen_mods:
            continue
        try:
            spec = importlib.util.find_spec(modname)
            if spec is None:
                continue
            origin = str(spec.origin or "")
            if "site-packages" in origin or "dist-packages" in origin:
                continue
            mod = importlib.import_module(modname)
        except Exception:
            continue
        seen_mods.add(modname)
        for sub_name in expand_package_submodules(modname, mod):
            if len(results) >= need:
                return True
            if sub_name in seen_mods and sub_name != modname:
                continue
            try:
                sub_mod = importlib.import_module(sub_name) if sub_name != modname else mod
                spec2 = importlib.util.find_spec(sub_name) if sub_name != modname else None
                origin2 = str(getattr(spec2, "origin", "") or "")
                if "site-packages" in origin2 or "dist-packages" in origin2:
                    continue
            except Exception:
                continue
            seen_mods.add(sub_name)
            try:
                inspect_module(sub_name, sub_mod)
            except Exception:
                pass
    return False

pub_cands = build_candidates(tokens, allow_private=False)
run_candidates(pub_cands)
if not results:
    priv_cands = build_candidates(raw_tokens, allow_private=True)
    run_candidates(priv_cands)

print("\x1e".join(results))
"#;

    let Ok(child) = Command::new("python3")
        .args(["-I", "-S", "-c", PY_SCRIPT, &need.min(3).to_string()])
        .args(&safe_tokens)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
    else {
        return Vec::new();
    };
    let started = std::time::Instant::now();
    let mut probed = Vec::new();
    let mut waited_child = child;
    loop {
        match waited_child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < std::time::Duration::from_secs(3) => {
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            _ => {
                let _ = waited_child.kill();
                return Vec::new();
            }
        }
    }
    let Ok(output) = waited_child.wait_with_output() else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    for raw in stdout.split('\x1e') {
        let block = raw.trim();
        if block.is_empty() {
            continue;
        }
        if let Some(first) = block.lines().next()
            && let Some(rest) = first.strip_prefix("[python-runtime] ")
            && let Some(mod_name) = rest.split_whitespace().next()
        {
            probed.push(mod_name.to_string());
            out.push(block.to_string());
        }
        if out.len() >= need {
            break;
        }
    }
    probed
}

pub fn auto_docs_for_error(output: &str) -> Option<(String, String)> {
    let query = extract_doc_query_from_error(output)?;
    let docs = search_local_docs(&query, 2).ok()?;
    let trimmed = docs.trim();
    if trimmed.is_empty() || trimmed.starts_with("No local man pages") {
        return None;
    }
    let first_line = trimmed.lines().next().unwrap_or("").trim();
    let mod_key = if let Some(rest) = first_line.strip_prefix("[python-runtime] ") {
        rest.split_whitespace()
            .next()
            .unwrap_or("python")
            .to_string()
    } else if let Some(rest) = first_line.strip_prefix("[python-stdlib] ") {
        rest.split_whitespace()
            .next()
            .unwrap_or("python")
            .to_string()
    } else if let Some(rest) = first_line.strip_prefix("[man] ") {
        rest.trim()
            .trim_end_matches(".gz")
            .trim_end_matches(".zst")
            .to_string()
    } else {
        first_line.to_string()
    };

    // Keep appended runtime docs focused and verbatim (< 2250 bytes).
    let mut capped = String::new();
    for line in trimmed.lines() {
        if !capped.is_empty() && capped.len() + line.len() + 1 > 2250 {
            break;
        }
        if !capped.is_empty() {
            capped.push('\n');
        }
        capped.push_str(line);
    }
    if capped.is_empty() {
        return None;
    }
    Some((mod_key, capped))
}

/// Detects when a traceback references a private `_<leaf>` C-extension module whose
/// public stdlib module was already loaded into the session, returning a concise reminder.
pub fn private_stdlib_hint_for_error(
    output: &str,
    seen_mods: &HashSet<String>,
) -> Option<(String, String)> {
    let has_signal = [
        "Traceback (most recent call last):",
        "ModuleNotFoundError",
        "ImportError",
        "AttributeError",
        "NameError",
        "TypeError",
    ]
    .iter()
    .any(|sig| output.contains(sig));
    if !has_signal || seen_mods.is_empty() {
        return None;
    }
    let re = Regex::new(r#"(?:import\s+|No module named\s+['"]|module\s+['"]|['"])(_([a-zA-Z][a-zA-Z0-9_]*))(?:\b|\.|['"])"#).ok()?;
    let mut seen_sorted: Vec<&String> = seen_mods.iter().collect();
    seen_sorted.sort();
    for caps in re.captures_iter(output) {
        let full = caps.get(1)?.as_str();
        let leaf = caps.get(2)?.as_str();
        for mod_key in &seen_sorted {
            let mod_leaf = mod_key.rsplit('.').next().unwrap_or(mod_key.as_str());
            if mod_leaf == leaf || mod_key.as_str() == leaf {
                let hint = format!(
                    "[Note: use the public stdlib module 'import {mod_key}' documented above instead of private C extension '{full}'.]"
                );
                return Some(((*mod_key).clone(), hint));
            }
        }
    }
    None
}

pub fn extract_doc_query_from_error(output: &str) -> Option<String> {
    let has_signal = [
        "Traceback (most recent call last):",
        "ModuleNotFoundError",
        "ImportError",
        "AttributeError",
        "NameError",
        "TypeError",
        "Unknown lvalue",
        "Unknown key",
    ]
    .iter()
    .any(|sig| output.contains(sig));
    if !has_signal {
        return None;
    }

    if output.contains("Unknown lvalue") || output.contains("Unknown key") {
        return Some("systemd.exec".to_string());
    }

    if let Some(re) = Regex::new(r"No module named '([^']+)'").ok()
        && let Some(caps) = re.captures(output)
    {
        let m = caps.get(1)?.as_str().trim();
        if !m.is_empty() {
            return Some(format!("python stdlib {m}"));
        }
    }

    if output.contains("in __annotate__")
        || (output.contains("__annotations__") && output.contains("NameError"))
    {
        return Some("python annotationlib get_annotations".to_string());
    }

    if let Some(re) = Regex::new(r"module '([^']+)' has no attribute '([^']+)'").ok()
        && let Some(caps) = re.captures(output)
    {
        let module = caps.get(1)?.as_str().trim();
        let attr = caps.get(2)?.as_str().trim();
        if !module.is_empty() && !attr.is_empty() {
            return Some(format!("python {module} {attr}"));
        }
    }

    let dotted_re = Regex::new(r"([a-z_][a-z0-9_]*\.[A-Za-z0-9_.]+)").ok()?;
    for caps in dotted_re.captures_iter(output) {
        let cand = caps
            .get(1)
            .map(|m| m.as_str().trim_end_matches('.'))
            .unwrap_or("");
        let low = cand.to_ascii_lowercase();
        if low.is_empty()
            || low.ends_with(".py")
            || low.ends_with(".so")
            || low.ends_with(".txt")
            || low.ends_with(".conf")
            || low.ends_with(".json")
            || low.ends_with(".log")
            || low.starts_with("e.g.")
            || low.starts_with("self.")
            || low.starts_with("cls.")
            || low.starts_with("test_")
            || low.starts_with("tests.")
            || low.starts_with("unittest.")
            || low.starts_with("traceback.")
        {
            continue;
        }
        return Some(format!("python {cand}"));
    }

    None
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
    if let Some(exported) = extract_python_all_exports(source)
        && sigs.len() < 24
    {
        sigs.push(format!("exports: {exported}"));
    }
    if !sigs.is_empty() {
        parts.push(format!("API: {}", sigs.join("; ")));
    }
    parts.join(" | ")
}

fn extract_python_all_exports(source: &str) -> Option<String> {
    let trimmed = source.trim_start();
    let mut names: Vec<String> = Vec::new();
    if let Some(idx) = source.find("__all__") {
        let after = &source[idx + 7..];
        if let Some(start) = after.find(['[', '(']) {
            let close = if after[start..].starts_with('[') {
                ']'
            } else {
                ')'
            };
            if let Some(end) = after[start + 1..].find(close) {
                let body = &after[start + 1..start + 1 + end];
                for raw in body.split(',') {
                    let name = raw
                        .trim()
                        .trim_start_matches('_')
                        .trim_matches(|c| c == '"' || c == '\'');
                    if !name.is_empty() && !names.iter().any(|n| n == name) {
                        names.push(name.to_string());
                        if names.len() >= 24 {
                            break;
                        }
                    }
                }
            }
        }
    }
    for line in trimmed.lines().take(40) {
        let t = line.trim();
        if t.starts_with("from _")
            && t.contains(" import ")
            && let Some((_, rhs)) = t.split_once(" import ")
        {
            let cleaned = rhs
                .trim()
                .trim_matches(|c| c == '(' || c == ')' || c == '\\');
            for raw in cleaned.split(',') {
                let item = raw.trim();
                if item.is_empty() || item == "*" {
                    continue;
                }
                let name = item.split_whitespace().last().unwrap_or(item);
                if !name.is_empty() && !names.iter().any(|n| n == name) {
                    names.push(name.to_string());
                    if names.len() >= 24 {
                        break;
                    }
                }
            }
        }
    }
    if names.is_empty() {
        None
    } else {
        Some(names.join(", "))
    }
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
        assert!(
            joined.contains("[python-stdlib]") || joined.contains("[python-runtime]"),
            "hits={joined}"
        );
        assert!(
            joined.contains("json") || joined.contains("pathlib"),
            "expected json/pathlib hit, got={joined}"
        );
    }

    #[test]
    fn live_python_stdlib_finds_annotationlib_on_python315() {
        let mut hits = Vec::new();
        search_live_python_stdlib("python 3.15 annotations forwardref", 5, &mut hits);
        let joined = hits.join("\n");
        assert!(
            joined.contains("annotationlib"),
            "expected annotationlib hit on Python 3.15, got={joined}"
        );
    }

    #[test]
    fn live_python_stdlib_finds_python315_templatelib_and_zstd() {
        let mut hits = Vec::new();
        search_live_python_stdlib("python 3.15 templatelib zstd", 6, &mut hits);
        let joined = hits.join("\n");
        assert!(
            joined.contains("templatelib") || joined.contains("Template"),
            "expected templatelib hit, got={joined}"
        );
        assert!(
            joined.contains("compression.zstd") || joined.contains("ZstdCompressor"),
            "expected compression.zstd hit, got={joined}"
        );
    }

    #[test]
    fn live_python_runtime_introspects_zstd_c_extension_and_enums() {
        let out = search_local_docs("compression.zstd ZstdCompressor", 5)
            .expect("search_local_docs compression.zstd");
        assert!(
            out.contains("compression.zstd") && out.contains("ZstdCompressor"),
            "missing ZstdCompressor runtime info:\n{out}"
        );
        assert!(
            out.contains("checksum_flag") && out.contains("compression_level"),
            "missing C-extension enum members:\n{out}"
        );
        assert!(
            out.contains("set_pledged_input_size"),
            "missing ZstdCompressor C-extension method:\n{out}"
        );
    }

    #[test]
    fn live_python_runtime_introspects_templatelib_and_annotationlib() {
        let out = search_local_docs("string.templatelib annotationlib", 5)
            .expect("search_local_docs templatelib annotationlib");
        assert!(
            out.contains("Template") && out.contains("Interpolation"),
            "missing templatelib classes:\n{out}"
        );
        assert!(
            out.contains("FORWARDREF") && out.contains("STRING"),
            "missing annotationlib Format members:\n{out}"
        );

        // Bare submodule & prefix queries must resolve too (e.g. zstd / templatelib / annotations).
        let bare = search_local_docs("python 3.15 zstd templatelib annotations", 6)
            .expect("search_local_docs bare tokens");
        assert!(
            bare.contains("[python-runtime]")
                && bare.contains("checksum_flag")
                && bare.contains("Template")
                && bare.contains("FORWARDREF"),
            "bare query missed live Python 3.15 runtime metadata:\n{bare}"
        );
    }

    #[test]
    fn live_python_runtime_resolves_zstandard_package_and_annotationlib_compactly() {
        let zstd = search_local_docs("Python 3.15 zstandard stdlib compression module", 15)
            .expect("search_local_docs zstandard");
        assert!(
            zstd.contains("[python-runtime] compression.zstd"),
            "expected compression.zstd module:\n{zstd}"
        );
        assert!(
            !zstd.contains("[python-runtime] _zstd"),
            "private _zstd should not be preferred over public compression.zstd:\n{zstd}"
        );
        for needle in [
            "def compress(",
            "def train_dict(",
            "def get_frame_info(",
            "dict_content",
            "decompressed_size",
            "checksum_flag",
            "set_pledged_input_size",
            "FLUSH_FRAME=2",
        ] {
            assert!(
                zstd.contains(needle),
                "missing {needle:?} in compression.zstd docs:\n{zstd}"
            );
        }
        assert!(
            zstd.len() < 4600 && zstd.lines().count() < 100,
            "compression.zstd docs bloated ({} bytes, {} lines):\n{zstd}",
            zstd.len(),
            zstd.lines().count()
        );

        let ann = search_local_docs("Python 3.15 typing get_annotations", 10)
            .expect("search_local_docs get_annotations");
        for needle in [
            "[python-runtime] annotationlib",
            "def get_annotations(",
            "FORWARDREF",
            "STRING",
        ] {
            assert!(
                ann.contains(needle),
                "missing {needle:?} in annotationlib docs:\n{ann}"
            );
        }
        assert!(
            ann.len() < 4600 && ann.lines().count() < 100,
            "annotationlib docs bloated ({} bytes, {} lines):\n{ann}",
            ann.len(),
            ann.lines().count()
        );

        let lazy = search_local_docs(
            "python 3.15 lazy annotations PEP 649 __annotate__ get_type_hints",
            5,
        )
        .expect("search_local_docs lazy annotations");
        assert!(
            lazy.contains("[python-runtime] annotationlib")
                && lazy.contains("def get_annotations("),
            "missing annotationlib runtime docs on PEP 649 query:\n{lazy}"
        );
    }

    #[test]
    fn auto_docs_for_error_enriches_tracebacks_generically() {
        let z = auto_docs_for_error(
            "Traceback (most recent call last):\n  File \"compressor.py\", line 1, in <module>\nModuleNotFoundError: No module named 'zstandard'",
        )
        .expect("zstd auto-docs");
        assert_eq!(z.0, "compression.zstd");
        for needle in [
            "usage: import compression.zstd",
            "def compress(",
            "def train_dict(",
            "def get_frame_info(",
            "checksum_flag",
            "decompressed_size",
            "dict_content",
            "dict_id",
        ] {
            assert!(
                z.1.contains(needle),
                "missing {needle} in auto-docs:\n{}",
                z.1
            );
        }

        let mut seen = HashSet::new();
        seen.insert("compression.zstd".to_string());
        assert!(private_stdlib_hint_for_error("ran ok", &seen).is_none());
        let (mk, hint) = private_stdlib_hint_for_error(
            "Traceback (most recent call last):\n  File \"c.py\", line 1\nModuleNotFoundError: No module named '_zstd'",
            &seen,
        )
        .expect("private _zstd hint");
        assert_eq!(mk, "compression.zstd");
        assert!(hint.contains("import compression.zstd") && hint.contains("_zstd"));
        assert!(
            private_stdlib_hint_for_error(
                "Traceback (most recent call last):\n  File \"s.py\", line 1, in __annotate__\nNameError: name 'Path' is not defined",
                &seen,
            )
            .is_none()
        );

        let ann = auto_docs_for_error(
            "Traceback (most recent call last):\n  File \"schema.py\", line 9, in __annotate__\nNameError: name 'Path' is not defined",
        )
        .expect("annotate auto-docs");
        assert_eq!(ann.0, "annotationlib");
        assert!(ann.1.contains("def get_annotations(") && ann.1.contains("FORWARDREF"));

        let attr = auto_docs_for_error(
            "AttributeError: module 'typing' has no attribute 'get_annotations'",
        )
        .expect("typing attr auto-docs");
        assert_eq!(attr.0, "annotationlib");

        let tmpl = auto_docs_for_error(
            "AttributeError: 'string.templatelib.Template' object has no attribute 'parts'",
        )
        .expect("templatelib auto-docs");
        assert_eq!(tmpl.0, "string.templatelib");
        assert!(tmpl.1.contains("interpolations") && tmpl.1.contains("format_spec"));

        assert!(auto_docs_for_error("Ran 5 tests in 0.01s\n\nOK").is_none());
    }
}
